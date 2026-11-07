use super::*;
use bevy::{
    asset::RenderAssetUsages,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
#[derive(Resource, Default)]
struct Ticks(u64);

#[test]
fn failed_or_expired_readbacks_never_write_or_complete_a_new_request() {
    let path = crate::test_support::artifacts("readback");
    let root = Arc::new(Dir::open_ambient_dir(&path, cap_std::ambient_authority()).unwrap());
    let mut world = World::new();
    #[cfg(feature = "offscreen")]
    let observations = Arc::new(Mutex::new(Vec::<crate::session::CaptureObservation>::new()));
    #[cfg(feature = "offscreen")]
    {
        let observed = observations.clone();
        world.insert_resource(super::super::observation::Observer::new(
            &world,
            move |event| observed.lock().unwrap().push(event),
        ));
    }
    world.init_resource::<Ticks>();
    let mut update = Schedule::new(Update);
    update.add_systems(|mut ticks: ResMut<Ticks>| ticks.0 += 1);
    world.add_schedule(update);
    let (images, readbacks) = mpsc::channel();
    world.insert_resource(CapturedScreenshots(Arc::new(Mutex::new(readbacks))));
    let (sender, receiver) = mpsc::channel();
    world.insert_resource(Service {
        root: root.clone(),
        queue: VecDeque::new(),
        active: None,
        sender,
        receiver: Mutex::new(receiver),
        writer: None,
    });
    assert!(!crate::session::Plugin::capture_pending(&world));
    for (id, surface, expired, code) in [
        (10, Some(false), false, "screenshot_window_unavailable"),
        (11, None, false, "screenshot_failed"),
        (12, Some(true), true, "screenshot_failed"),
    ] {
        let filename = format!("failed-{id}.png");
        std::fs::write(path.join(&filename), b"owned old bytes").unwrap();
        let entity = world.spawn_empty().id();
        let flag = Arc::new(OnceLock::new());
        if let Some(value) = surface {
            flag.set(value).unwrap();
        }
        world.resource_mut::<Service>().active = Some(Active {
            job: Job {
                id,
                path: filename.clone(),
                window: Entity::PLACEHOLDER,
                #[cfg(feature = "offscreen")]
                image: None,
            },
            entity,
            since: if expired {
                Instant::now() - Duration::from_secs(31)
            } else {
                Instant::now()
            },
            writing: false,
            surface: flag,
        });
        assert!(crate::session::Plugin::capture_pending(&world));
        // A readback is already queued: the deadline/surface check must win.
        images.send((entity, Image::default())).unwrap();
        let responses = poll(&mut world);
        assert_eq!(responses.len(), 1);
        match &responses[0] {
            Message::Rejected {
                request_id,
                command,
                error,
            } => {
                assert_eq!(*request_id, id);
                assert_eq!(command, "screenshot.capture");
                assert_eq!(error.code, code);
            }
            other => panic!("{other:?}"),
        }
        assert!(!world.resource::<Service>().pending(id));
        assert!(!crate::session::Plugin::capture_pending(&world));
        assert_eq!(
            std::fs::read(path.join(&filename)).unwrap(),
            b"owned old bytes"
        );
        // The old entity is gone; its delayed second delivery must not settle B.
        let b = world.spawn_empty().id();
        let flag = Arc::new(OnceLock::new());
        flag.set(true).unwrap();
        let b_id = id + 100;
        let b_path = format!("fresh-{b_id}.png");
        world.resource_mut::<Service>().active = Some(Active {
            job: Job {
                id: b_id,
                path: b_path.clone(),
                window: Entity::PLACEHOLDER,
                #[cfg(feature = "offscreen")]
                image: None,
            },
            entity: b,
            since: Instant::now(),
            writing: false,
            surface: flag,
        });
        images.send((entity, Image::default())).unwrap();
        assert!(poll(&mut world).is_empty());
        assert!(world.resource::<Service>().pending(b_id));
        assert!(!path.join(&b_path).exists());
        // Actual CPU PNG encoding/writing of B is the positive control, not a fake completion.
        let image = Image::new_fill(
            Extent3d {
                width: 3,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[17, 34, 51, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD,
        );
        images.send((b, image)).unwrap();
        let mut result = poll(&mut world);
        let end = Instant::now() + Duration::from_secs(10);
        while result.is_empty() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(2));
            result = poll(&mut world);
        }
        assert_eq!(result.len(), 1);
        let value = serde_json::to_value(&result[0]).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"status":"completed","request_id":b_id,"command":"screenshot.capture",
            "output":{"path":b_path,"width":3,"height":2,"overwritten":false}})
        );
        let image = image::load_from_memory_with_format(
            &std::fs::read(path.join(&b_path)).unwrap(),
            image::ImageFormat::Png,
        )
        .unwrap()
        .to_rgb8();
        assert_eq!(image.dimensions(), (3, 2));
        assert_eq!(image.get_pixel(0, 0).0, [17, 34, 51]);
        assert!(poll(&mut world).is_empty());
        assert!(!world.resource::<Service>().pending(b_id));
        assert_eq!(
            std::fs::read(path.join(&filename)).unwrap(),
            b"owned old bytes"
        );
    }
    #[cfg(feature = "offscreen")]
    {
        use crate::session::CapturePhase;
        let observed = observations.lock().unwrap();
        assert_eq!(
            observed.len(),
            6,
            "Actual encoders must expose Encoding and staged pre-rename observations"
        );
        for (events, id) in observed.as_chunks::<2>().0.iter().zip([110, 111, 112]) {
            assert_eq!(events[0].phase, CapturePhase::Encoding);
            assert_eq!(events[1].phase, CapturePhase::Staged);
            assert_eq!(events[0].request_id, id);
            assert_eq!(events[1].request_id, id);
            assert_eq!(events[0].entity_bits, events[1].entity_bits);
            assert_eq!(events[0].path, format!("fresh-{id}.png"));
            assert_eq!(events[0].path, events[1].path);
            assert_eq!(events[0].world, format!("{:?}", world.id()));
            assert_eq!(events[0].target, events[1].target);
        }
    }
    #[cfg(feature = "offscreen")]
    {
        use crate::session::offscreen::Status;
        world.init_resource::<Status>();
        let filename = "committed-before-deadline.png";
        let image = Image::new_fill(
            Extent3d {
                width: 3,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[17, 34, 51, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD,
        );
        // Real encoding/rename completes while its final guard is healthy.
        let output = encode(
            &root,
            filename.into(),
            image,
            Some(world.resource::<Status>().guard(Instant::now())),
            None,
        )
        .unwrap();
        let entity = world.spawn_empty().id();
        world.despawn(entity);
        let flag = Arc::new(OnceLock::new());
        flag.set(true).unwrap();
        world.resource_mut::<Service>().active = Some(Active {
            job: Job {
                id: 800,
                path: filename.into(),
                window: Entity::PLACEHOLDER,
                image: Some(Handle::default()),
            },
            entity,
            // Model delayed Control consumption AFTER the successful publication,
            // not a write that exceeded its final pre-rename deadline.
            since: Instant::now() - Duration::from_secs(31),
            writing: true,
            surface: flag,
        });
        world
            .resource::<Service>()
            .sender
            .send((entity, Ok(output)))
            .unwrap();
        let responses = poll(&mut world);
        assert!(
            matches!(
                responses.as_slice(),
                [Message::Completed {
                    request_id: 800,
                    ..
                }]
            ),
            "{responses:?}"
        );
        assert_eq!(
            image::open(path.join(filename))
                .unwrap()
                .to_rgb8()
                .get_pixel(0, 0)
                .0,
            [17, 34, 51]
        );
    }
    assert_eq!(
        world.resource::<Ticks>().0,
        0,
        "Capture poll must not run Update"
    );
    #[cfg(feature = "offscreen")]
    {
        published_success_precedes_fatal(&path, root.clone());
        writer_ownership_draft::run();
    }
}

#[cfg(feature = "offscreen")]
fn published_success_precedes_fatal(path: &Path, root: Arc<Dir>) {
    use crate::session::{
        offscreen::{self, Status},
        plugin,
    };
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<Status>();
    let (_input, input) = mpsc::channel();
    let (output, messages) = mpsc::channel();
    plugin::install(&mut app, input, output, Default::default());
    let entity = app.world_mut().spawn_empty().id();
    let flag = Arc::new(OnceLock::new());
    flag.set(true).unwrap();
    let (sender, receiver) = mpsc::channel();
    let writer = Writer::new();
    let guard = app.world().resource::<Status>().guard(Instant::now());
    let encoded = sender.clone();
    let directory = root.clone();
    let (published, receipt) = mpsc::channel();
    writer
        .submit(move || {
            let image = Image::new_fill(
                Extent3d {
                    width: 3,
                    height: 2,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                &[17, 34, 51, 255],
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::MAIN_WORLD,
            );
            let result = encode(
                &directory,
                "published-before-fatal.png".into(),
                image,
                Some(guard),
                None,
            );
            assert!(
                result.is_ok(),
                "The actual rename must precede the fatal cut"
            );
            encoded.send((entity, result)).unwrap();
            published.send(()).unwrap();
        })
        .unwrap();
    app.insert_resource(Service {
        root,
        queue: VecDeque::from([Job {
            id: 802,
            path: "never-start-after-fatal.png".into(),
            window: Entity::PLACEHOLDER,
            image: Some(Handle::default()),
        }]),
        active: Some(Active {
            job: Job {
                id: 801,
                path: "published-before-fatal.png".into(),
                window: Entity::PLACEHOLDER,
                image: Some(Handle::default()),
            },
            entity,
            since: Instant::now(),
            writing: true,
            surface: flag,
        }),
        sender,
        receiver: Mutex::new(receiver),
        writer: Some(writer),
    });
    receipt.recv_timeout(Duration::from_secs(10)).unwrap();
    let bytes = std::fs::read(path.join("published-before-fatal.png")).unwrap();
    offscreen::protect(Some(app.world().resource::<Status>().clone()), || {
        panic!("deliberate fatal after real publication and before Control receipt");
    });
    let wire = std::thread::spawn(move || {
        let mut wire = Vec::new();
        for (message, flushed) in messages {
            let fatal = matches!(message, Message::RenderFailed { .. });
            wire.push(message);
            if let Some(flushed) = flushed {
                flushed.send(()).unwrap();
            }
            if fatal {
                break;
            }
        }
        wire
    });
    // Actual Control output, no Update, replacement request or synthetic success.
    app.world_mut().run_schedule(bevy::app::Main);
    drop(app);
    let wire = wire.join().unwrap();
    assert!(
        matches!(wire.as_slice(), [Message::Completed { request_id: 801, .. },
        Message::RenderFailed { error }] if error.code == "render_panicked"),
        "Already published success must precede the primary Fatal: {wire:?}"
    );
    assert_eq!(
        std::fs::read(path.join("published-before-fatal.png")).unwrap(),
        bytes
    );
    assert!(!path.join("never-start-after-fatal.png").exists());
}

// Actual encoder/TLS-tail lifetime subcase of the original owner above, not
// an additional registry test. The historical draft name ties its retained
// behavioral RED to the wired cfg(test) probes in the real owned writer.
#[cfg(feature = "offscreen")]
#[allow(dead_code)]
pub(super) mod writer_ownership_draft {
    use super::*;
    use std::{
        cell::RefCell,
        sync::{
            Weak,
            atomic::{AtomicBool, Ordering},
        },
    };

    struct Gate {
        deadline: Instant,
        entered: mpsc::Sender<()>,
        encode: Mutex<mpsc::Receiver<()>>,
        encoded: mpsc::Sender<()>,
        tail_entered: mpsc::Sender<()>,
        leave: Mutex<mpsc::Receiver<()>>,
        tail_left: mpsc::Sender<()>,
        expired: AtomicBool,
    }

    // Match the exact fresh directory capability, never a numeric request ID,
    // global environment flag, or another concurrently running test's writer.
    static REGISTRATION: Mutex<Option<(Weak<Dir>, Arc<Gate>)>> = Mutex::new(None);
    thread_local! {
        static TAIL: RefCell<Option<Tail>> = const { RefCell::new(None) };
    }

    pub(crate) struct Probe(Arc<Gate>);

    pub(crate) fn claim(root: &Arc<Dir>) -> Option<Probe> {
        let mut registration = REGISTRATION.lock().unwrap();
        if registration
            .as_ref()
            .is_some_and(|(owner, _)| Weak::ptr_eq(owner, &Arc::downgrade(root)))
        {
            registration.take().map(|(_, gate)| Probe(gate))
        } else {
            None
        }
    }

    impl Probe {
        pub(crate) fn enter(self, root: Arc<Dir>) {
            let gate = self.0;
            TAIL.with(|tail| {
                assert!(tail.borrow().is_none());
                *tail.borrow_mut() = Some(Tail {
                    root: Some(root),
                    gate: gate.clone(),
                });
            });
            let _ = gate.entered.send(());
            // Keep encode/result delivery out of the initial poll. This also
            // permits a later implementation to join at completion consumption.
            if gate
                .encode
                .lock()
                .unwrap()
                .recv_timeout(remaining(gate.deadline))
                .is_err()
            {
                gate.expired.store(true, Ordering::SeqCst);
            }
        }
    }

    pub(crate) fn encoded() {
        TAIL.with(|tail| {
            if let Some(tail) = tail.borrow().as_ref() {
                let _ = tail.gate.encoded.send(());
            }
        });
    }

    struct Tail {
        root: Option<Arc<Dir>>,
        gate: Arc<Gate>,
    }

    impl Drop for Tail {
        fn drop(&mut self) {
            // This runs in the ACTUAL spawned PNG writer's TLS destruction,
            // after encode and sender.send, not in a replacement file worker.
            let _ = self.gate.tail_entered.send(());
            if self
                .gate
                .leave
                .lock()
                .unwrap()
                .recv_timeout(remaining(self.gate.deadline))
                .is_err()
            {
                self.gate.expired.store(true, Ordering::SeqCst);
            }
            drop(self.root.take());
            // Cleanup acknowledgement only; deliberately NOT called a join.
            let _ = self.gate.tail_left.send(());
        }
    }

    struct Release {
        encode: mpsc::Sender<()>,
        leave: mpsc::Sender<()>,
        terminal: mpsc::Sender<()>,
    }

    impl Drop for Release {
        fn drop(&mut self) {
            REGISTRATION.lock().unwrap().take();
            // Unblock every test-owned wait even if a fixture assertion panics.
            let _ = self.encode.send(());
            let _ = self.terminal.send(());
            let _ = self.leave.send(());
        }
    }

    fn remaining(deadline: Instant) -> Duration {
        deadline.saturating_duration_since(Instant::now())
    }

    pub(super) fn run() {
        use crate::session::offscreen::Status;

        let path = crate::test_support::artifacts("writer-drop-draft");
        let root = Arc::new(Dir::open_ambient_dir(&path, cap_std::ambient_authority()).unwrap());
        let lifetime = Arc::downgrade(&root);
        let observe_until = Instant::now() + Duration::from_secs(10);
        let (entered, writer_entered) = mpsc::channel();
        let (encode, begin_encoding) = mpsc::channel();
        let (encoded, writer_encoded) = mpsc::channel();
        let (tail_entered, writer_tail) = mpsc::channel();
        let (leave, leave_tail) = mpsc::channel();
        let (tail_left, tail_released) = mpsc::channel();
        let (terminal, terminate) = mpsc::channel();
        let (dropped, drop_returned) = mpsc::channel();
        let (polled, first_poll) = mpsc::channel();
        let gate = Arc::new(Gate {
            // One absolute, test-only safety bound for BOTH gates. Expiry is a
            // fixture failure, never a successful join or a product deadline.
            deadline: observe_until + Duration::from_secs(10),
            entered,
            encode: Mutex::new(begin_encoding),
            encoded,
            tail_entered,
            leave: Mutex::new(leave_tail),
            tail_left,
            expired: AtomicBool::new(false),
        });
        let release = Release {
            encode,
            leave,
            terminal,
        };
        {
            let mut registration = REGISTRATION.lock().unwrap();
            assert!(registration.is_none());
            *registration = Some((lifetime.clone(), gate.clone()));
        }

        let mut world = World::new();
        world.init_resource::<Status>();
        let (images, readbacks) = mpsc::channel();
        world.insert_resource(CapturedScreenshots(Arc::new(Mutex::new(readbacks))));
        let (sender, receiver) = mpsc::channel();
        let entity = world.spawn_empty().id();
        let surface = Arc::new(OnceLock::new());
        surface.set(true).unwrap();
        world.insert_resource(Service {
            root,
            queue: VecDeque::new(),
            active: Some(Active {
                job: Job {
                    id: 900,
                    path: "writer-drop.png".into(),
                    window: Entity::PLACEHOLDER,
                    image: Some(Handle::default()),
                },
                entity,
                since: Instant::now(),
                writing: false,
                surface,
            }),
            sender,
            receiver: Mutex::new(receiver),
            writer: None,
        });
        images
            .send((
                entity,
                Image::new_fill(
                    Extent3d {
                        width: 3,
                        height: 2,
                        depth_or_array_layers: 1,
                    },
                    TextureDimension::D2,
                    &[17, 34, 51, 255],
                    TextureFormat::Rgba8UnormSrgb,
                    RenderAssetUsages::MAIN_WORLD,
                ),
            ))
            .unwrap();
        drop(images);

        std::thread::scope(|scope| {
            let safety_deadline = gate.deadline;
            let owner = scope.spawn(move || {
                assert!(poll(&mut world).is_empty());
                assert!(world.resource::<Service>().pending(900));
                let _ = polled.send(());
                terminate.recv_timeout(remaining(safety_deadline)).unwrap();
                world.resource::<Status>().stop();
                drop(world); // The actual Service/World lifetime barrier under test.
                let live_writer_roots = lifetime.strong_count();
                let _ = dropped.send(live_writer_roots);
                live_writer_roots
            });
            // Move the guard INSIDE the scope so unwind releases gates before
            // scope joins the World owner. It never supplies a writer join.
            let release = release;
            writer_entered
                .recv_timeout(remaining(observe_until))
                .expect("parent must wire the draft's actual writer probe before RED");
            first_poll.recv_timeout(remaining(observe_until)).unwrap();
            release.encode.send(()).unwrap();
            writer_encoded
                .recv_timeout(remaining(observe_until))
                .unwrap();
            let before = std::fs::read(path.join("writer-drop.png")).unwrap();
            let image = image::load_from_memory_with_format(&before, image::ImageFormat::Png)
                .unwrap()
                .to_rgb8();
            assert_eq!(image.dimensions(), (3, 2));
            assert!(image.pixels().all(|pixel| pixel.0 == [17, 34, 51]));
            release.terminal.send(()).unwrap();
            // A reusable encoder may enter TLS destruction only after the
            // owner closes its work channel. A per-request writer may already
            // be in that tail. Neither may outlive the completed owner drop.
            writer_tail.recv_timeout(remaining(observe_until)).unwrap();
            let early_drop = match drop_returned.recv_timeout(remaining(observe_until)) {
                Ok(live_roots) => Some(live_roots),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(error) => panic!("World owner disappeared: {error}"),
            };
            drop(release);
            let live_writer_roots = owner.join().unwrap();
            // This observes only hook cleanup, not physical writer termination.
            tail_released
                .recv_timeout(remaining(observe_until + Duration::from_secs(10)))
                .unwrap();
            assert!(
                !gate.expired.load(Ordering::SeqCst),
                "test gate safety deadline expired; not a behavioral RED/PASS"
            );
            assert_eq!(
                early_drop, None,
                "World drop returned while the actual PNG writer was gated in TLS destruction"
            );
            assert_eq!(live_writer_roots, 0);
            assert_eq!(std::fs::read(path.join("writer-drop.png")).unwrap(), before);
            assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
        });
    }
}
