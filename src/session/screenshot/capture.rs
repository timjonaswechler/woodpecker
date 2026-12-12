use super::{Diagnostic, Message, destination};
use crate::{command::screenshot::Output, session::protocol};
use bevy::{
    ecs::schedule::ScheduleCleanupPolicy,
    prelude::*,
    render::{
        RenderApp,
        renderer::RenderDevice,
        view::screenshot::{
            Captured, CapturedScreenshots, Screenshot, ScreenshotCaptured, trigger_screenshots,
        },
    },
    window::RawHandleWrapper,
};
use cap_std::fs::Dir;
use std::{
    collections::VecDeque,
    io::Cursor,
    path::Path,
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

mod surface;
#[cfg(feature = "offscreen")]
use super::observation::{CaptureObservation, CapturePhase, Observer};

#[cfg(test)]
#[path = "capture/tests/test_readback_lifecycle.rs"]
mod test_readback_lifecycle;

const READBACK_TIMEOUT: Duration = Duration::from_secs(30);
const COMMAND: &str = "screenshot.capture";

type WriteTask = Box<dyn FnOnce() + Send>;

// One lazy encoder per Service: Control only submits serial work. Teardown
// closes intake and joins the actual worker, including its thread-local tail.
// A completion receipt is deliberately not used as that lifetime barrier.
struct Writer {
    intake: Option<mpsc::Sender<WriteTask>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Writer {
    fn new() -> Self {
        let (sender, receiver) = mpsc::channel::<WriteTask>();
        let worker = std::thread::spawn(move || {
            while let Ok(task) = receiver.recv() {
                task();
            }
        });
        Self {
            intake: Some(sender),
            worker: Some(worker),
        }
    }

    fn submit(&self, task: impl FnOnce() + Send + 'static) -> Result<(), Diagnostic> {
        self.intake
            .as_ref()
            .unwrap()
            .send(Box::new(task))
            .map_err(|_| Diagnostic::new("screenshot_failed", "PNG writer is no longer available"))
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        drop(self.intake.take());
        if let Some(worker) = self.worker.take() {
            // Even Err establishes physical termination; each encoding task
            // independently converts its unwind into a typed command failure.
            let _ = worker.join();
        }
    }
}

struct Job {
    id: u64,
    path: String,
    window: Entity,
    #[cfg(feature = "offscreen")]
    image: Option<Handle<Image>>,
}

struct Active {
    job: Job,
    entity: Entity,
    since: Instant,
    writing: bool,
    surface: Arc<OnceLock<bool>>,
}

#[derive(Resource)]
pub(super) struct Service {
    root: Arc<Dir>,
    queue: VecDeque<Job>,
    active: Option<Active>,
    sender: mpsc::Sender<(Entity, Result<Output, Diagnostic>)>,
    receiver: Mutex<mpsc::Receiver<(Entity, Result<Output, Diagnostic>)>>,
    writer: Option<Writer>,
}

impl Service {
    pub(super) fn pending_any(&self) -> bool {
        self.active.is_some() || !self.queue.is_empty()
    }

    pub(super) fn pending(&self, id: u64) -> bool {
        self.active.as_ref().is_some_and(|a| a.job.id == id)
            || self.queue.iter().any(|job| job.id == id)
    }

    fn completions(&mut self) -> Vec<Message> {
        let completed: Vec<_> = self.receiver.lock().unwrap().try_iter().collect();
        completed
            .into_iter()
            .filter_map(|(entity, result)| {
                if !self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.entity == entity && a.writing)
                {
                    return None;
                }
                let active = self.active.take().unwrap();
                // The worker crossed the final publication guard. A delayed Control
                // receipt cannot retroactively invalidate its already-published frame.
                Some(response(active.job.id, result))
            })
            .collect()
    }
}

pub(super) fn install(app: &mut App, root: &Path) {
    if app.get_sub_app(RenderApp).is_none()
        || !app.world().contains_resource::<RenderDevice>()
        || !app.world().contains_resource::<CapturedScreenshots>()
    {
        return;
    }
    let root = match Dir::open_ambient_dir(root, cap_std::ambient_authority()) {
        Ok(root) => root,
        Err(error) => {
            eprintln!("woodpecker screenshot unavailable: {error}");
            return;
        }
    };
    // Readback delivery must progress without running Update or any simulation system.
    app.world_mut().schedule_scope(Update, |world, schedule| {
        schedule
            .remove_systems_in_set(
                trigger_screenshots,
                world,
                ScheduleCleanupPolicy::RemoveSystemsOnly,
            )
            .expect("remove tick-bound screenshot delivery");
    });
    let (sender, receiver) = mpsc::channel();
    app.insert_resource(Service {
        root: Arc::new(root),
        queue: VecDeque::new(),
        active: None,
        sender,
        receiver: Mutex::new(receiver),
        writer: None,
    });
    surface::install(app);
}

#[cfg(feature = "offscreen")]
pub(super) fn finish(world: &mut World) -> Vec<Message> {
    if let Some(service) = world.get_resource::<Service>()
        && let Some(active) = &service.active
        && let Some(observer) = world.get_resource::<Observer>()
    {
        observer.notify(
            observation(observer, &active.job, active.entity),
            CapturePhase::Terminating,
        );
    }
    let writer = world
        .get_resource_mut::<Service>()
        .and_then(|mut service| service.writer.take());
    // A host may kill immediately after RenderFailed. The known fatal guard
    // must remove staged bytes and the actual encoder/TLS tail must join first.
    drop(writer);
    world
        .get_resource_mut::<Service>()
        .map_or_else(Vec::new, |mut service| service.completions())
}

fn window(world: &World) -> Result<Entity, Diagnostic> {
    super::super::window::primary(world)
        .filter(|(id, window)| {
            world.get::<RawHandleWrapper>(*id).is_some()
                && window.physical_width() > 0
                && window.physical_height() > 0
        })
        .map(|(id, _)| id)
        .ok_or_else(|| {
            Diagnostic::new(
                "screenshot_window_unavailable",
                "expected one primary rendered window",
            )
        })
}

pub(super) fn start(world: &mut World, id: u64, path: String) -> Result<(), Diagnostic> {
    let service = world.get_resource::<Service>().ok_or_else(|| {
        Diagnostic::new(
            "screenshot_unavailable",
            "renderer and screenshot service are not installed",
        )
    })?;
    #[cfg(feature = "offscreen")]
    let image = if world.contains_resource::<super::super::offscreen::OffscreenTarget>() {
        Some(super::super::offscreen::target(world)?)
    } else {
        None
    };
    #[cfg(feature = "offscreen")]
    let window = if image.is_some() {
        Entity::PLACEHOLDER
    } else {
        window(world)?
    };
    #[cfg(not(feature = "offscreen"))]
    let window = window(world)?;
    destination::prepare(&service.root, &path)?;
    world.resource_mut::<Service>().queue.push_back(Job {
        id,
        path,
        window,
        #[cfg(feature = "offscreen")]
        image,
    });
    Ok(())
}

fn response(id: u64, result: Result<Output, Diagnostic>) -> Message {
    match result {
        Ok(output) => protocol::completed(id, COMMAND, output),
        Err(error) => Message::Rejected {
            request_id: id,
            command: COMMAND.into(),
            error,
        },
    }
}

#[cfg(feature = "offscreen")]
fn observation(observer: &Observer, job: &Job, entity: Entity) -> CaptureObservation {
    CaptureObservation {
        phase: CapturePhase::ReadbackQueued,
        request_id: job.id,
        entity_bits: entity.to_bits(),
        world: observer.world.clone(),
        path: job.path.clone(),
        target: job.image.as_ref().map_or_else(
            || format!("window:{:?}", job.window),
            |image| format!("image:{:?}", image.id()),
        ),
    }
}

fn encode(
    root: &Dir,
    path: String,
    image: Image,
    #[cfg(feature = "offscreen")] guard: Option<super::super::offscreen::Guard>,
    #[cfg(feature = "offscreen")] observed: Option<(Observer, CaptureObservation)>,
) -> Result<Output, Diagnostic> {
    #[cfg(feature = "offscreen")]
    if let Some((observer, event)) = &observed {
        observer.notify(event.clone(), CapturePhase::Encoding);
    }
    let image = image
        .try_into_dynamic()
        .map_err(destination::failed)?
        .to_rgb8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err(destination::failed("empty screenshot image"));
    }
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(destination::failed)?;
    #[cfg(feature = "offscreen")]
    let overwritten = if guard.is_none() && observed.is_none() {
        destination::write(root, &path, bytes.get_ref())?
    } else {
        destination::write_checked(root, &path, bytes.get_ref(), || {
            if let Some((observer, event)) = &observed {
                observer.notify(event.clone(), CapturePhase::Staged);
            }
            if let Some(guard) = guard {
                guard.check()
            } else {
                Ok(())
            }
        })?
    };
    #[cfg(not(feature = "offscreen"))]
    let overwritten = destination::write(root, &path, bytes.get_ref())?;
    Ok(Output {
        path,
        width,
        height,
        overwritten,
    })
}

pub(super) fn poll(world: &mut World) -> Vec<Message> {
    if !world.contains_resource::<Service>() {
        return Vec::new();
    }
    let images: Vec<_> = world
        .resource::<CapturedScreenshots>()
        .0
        .lock()
        .unwrap()
        .try_iter()
        .map(|(entity, image)| (entity, Ok(image)))
        .collect();
    #[cfg(feature = "offscreen")]
    let images = {
        let mut images = images;
        images.extend(super::super::offscreen::deliveries(world));
        images
    };
    world.resource_scope(|world, mut service: Mut<Service>| {
        let mut responses = Vec::new();
        if service
            .active
            .as_ref()
            .is_some_and(|active| !active.writing && active.surface.get() == Some(&false))
        {
            let active = service.active.take().unwrap();
            world.despawn(active.entity);
            responses.push(response(
                active.job.id,
                Err(Diagnostic::new(
                    "screenshot_window_unavailable",
                    "primary window has no render surface for this capture frame",
                )),
            ));
        }
        // The deadline gates readback consumption, not just an empty poll.
        // A queued image must not start encoding after the request expired.
        if service
            .active
            .as_ref()
            .is_some_and(|a| !a.writing && a.since.elapsed() >= READBACK_TIMEOUT)
        {
            let active = service.active.take().unwrap();
            world.despawn(active.entity);
            responses.push(response(
                active.job.id,
                Err(destination::failed("GPU readback timed out")),
            ));
        }
        for (entity, image) in images {
            if let Some(active) = service
                .active
                .as_mut()
                .filter(|a| a.entity == entity && !a.writing)
            {
                let image = match image {
                    Ok(image) => image,
                    Err(error) => {
                        responses.push(response(active.job.id, Err(error)));
                        world.despawn(entity);
                        service.active = None;
                        continue;
                    }
                };
                if active.surface.get() != Some(&true) {
                    responses.push(response(
                        active.job.id,
                        Err(Diagnostic::new(
                            "screenshot_failed",
                            "capture frame render surface was not verified",
                        )),
                    ));
                    world.despawn(entity);
                    service.active = None;
                    continue;
                }
                active.writing = true;
                #[cfg(feature = "offscreen")]
                let guard = active
                    .job
                    .image
                    .as_ref()
                    .and_then(|_| world.get_resource::<super::super::offscreen::Status>())
                    .map(|s| s.guard(active.since));
                #[cfg(feature = "offscreen")]
                let observed = world.get_resource::<Observer>().cloned().map(|observer| {
                    let event = observation(&observer, &active.job, entity);
                    (observer, event)
                });
                let path = active.job.path.clone();
                let root = service.root.clone();
                let sender = service.sender.clone();
                world.despawn(entity);
                // Encoding and disk IO must not block Control, command intake, or rendering.
                #[cfg(all(test, feature = "offscreen"))]
                let writer_probe = test_readback_lifecycle::writer_ownership_draft::claim(&root);
                let task = move || {
                    #[cfg(all(test, feature = "offscreen"))]
                    if let Some(probe) = writer_probe {
                        probe.enter(root.clone());
                    }
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        encode(
                            &root,
                            path,
                            image,
                            #[cfg(feature = "offscreen")]
                            guard,
                            #[cfg(feature = "offscreen")]
                            observed,
                        )
                    }))
                    .unwrap_or_else(|_| {
                        Err(Diagnostic::new("screenshot_failed", "PNG writer panicked"))
                    });
                    let _ = sender.send((entity, result));
                    #[cfg(all(test, feature = "offscreen"))]
                    test_readback_lifecycle::writer_ownership_draft::encoded();
                };
                if let Err(error) = service.writer.get_or_insert_with(Writer::new).submit(task) {
                    let active = service.active.take().unwrap();
                    responses.push(response(active.job.id, Err(error)));
                }
            } else if let Ok(image) = image
                && let Ok(mut entity_mut) = world.get_entity_mut(entity)
            {
                entity_mut.insert(Captured);
                world.trigger(ScreenshotCaptured { entity, image });
            }
        }
        responses.extend(service.completions());
        if service.active.is_none() {
            while let Some(job) = service.queue.pop_front() {
                #[cfg(feature = "offscreen")]
                let offscreen = job.image.is_some();
                #[cfg(not(feature = "offscreen"))]
                let offscreen = false;
                if !offscreen && window(world).ok() != Some(job.window) {
                    responses.push(response(
                        job.id,
                        Err(Diagnostic::new(
                            "screenshot_window_unavailable",
                            "primary window changed before capture",
                        )),
                    ));
                    continue;
                }
                // Bevy drops concurrent screenshots for the same render target. Serialize them.
                #[cfg(feature = "offscreen")]
                let entity = if offscreen {
                    world.spawn_empty().id()
                } else {
                    world.spawn(Screenshot::window(job.window)).id()
                };
                #[cfg(not(feature = "offscreen"))]
                let entity = world.spawn(Screenshot::window(job.window)).id();
                let surface = Arc::default();
                #[cfg(feature = "offscreen")]
                if let Some(image) = &job.image {
                    super::super::offscreen::request(
                        world,
                        entity,
                        image.clone(),
                        Arc::clone(&surface),
                    );
                }
                service.active = Some(Active {
                    job,
                    entity,
                    since: Instant::now(),
                    writing: false,
                    surface,
                });
                #[cfg(feature = "offscreen")]
                if let Some(observer) = world.get_resource::<Observer>() {
                    observer.notify(
                        observation(observer, &service.active.as_ref().unwrap().job, entity),
                        CapturePhase::ReadbackQueued,
                    );
                }
                break;
            }
        }
        responses
    })
}
