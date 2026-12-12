//! One production owner for both explicit export modes; viewer never installs it.
use super::*;
use crate::export::plan::Shot;
use crate::{
    bootstrap::{
        Failure, Mode, Options,
        renderer::{Selection, TargetSpec},
        root::ClaimedRoot,
    },
    export::{
        Deadline, Intake, Token, Updates, clock,
        probe::Plan,
        writer::{Control, Observers, Pixels, Writer},
    },
};
use bevy::{
    render::texture::GpuImage,
    text::{Font, TextLayoutInfo},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
#[path = "driver/frame.rs"]
mod frame;
#[path = "driver/gate.rs"]
mod gate;
#[derive(Resource)]
pub(super) struct RunFlag(bool);
pub(super) fn running(flag: Option<Res<RunFlag>>) -> bool {
    flag.is_none_or(|f| f.0)
}
#[derive(Resource, Default)]
struct MainImages(BTreeMap<bevy::asset::AssetId<Image>, (String, String)>);
#[derive(Resource, Clone)]
struct Controller(Arc<Mutex<Owner>>);
struct Owner {
    control: Control,
    writer: Option<Writer>,
    plan: Plan,
    index: usize,
    updates: Updates,
    active: Arc<frame::Request>,
    intake: Option<Intake>,
    receiver: std::sync::mpsc::Receiver<frame::Delivery>,
    accepted: Vec<Value>,
    proof: Option<Value>,
    result: Option<Value>,
    headless: bool,
    runtime_profile: Value,
    admission: Value,
    root_id: crate::bootstrap::root::Identity,
    tmp_id: crate::bootstrap::root::Identity,
    gate: gate::Gate,
    gate_released: bool,
    shader: Option<(bevy::asset::AssetId<Shader>, Shader)>,
    shader_injected: bool,
    injected: bool,
    backup: Option<(Token, Vec<u8>, Value)>,
    maps: Arc<AtomicUsize>,
    foreign: Entity,
}
fn request(
    world: &mut World,
    run: String,
    image: Handle<Image>,
    generation: u64,
    shot: Shot,
    origin_ns: u64,
    fault: String,
) -> Arc<frame::Request> {
    let entity = world.spawn_empty().id();
    clock::trace(
        "shot_started",
        json!({"index":shot.index,"generation":generation,"deadline_ns":origin_ns+30_000_000_000}),
    );
    Arc::new(frame::Request {
        run,
        world: format!("{:?}", world.id()),
        generation,
        shot,
        entity,
        image,
        origin: Instant::now() - Duration::from_nanos(clock::now().saturating_sub(origin_ns)),
        origin_ns,
        fault,
        bound: OnceLock::new(),
        target: OnceLock::new(),
        copied: AtomicBool::new(false),
        first_prepared: AtomicBool::new(false),
    })
}
pub(super) fn run(
    options: &Options,
    root: ClaimedRoot,
    started_ns: u64,
    plan: Plan,
) -> Result<(u8, Value), Failure> {
    let control = Control::for_process();
    let panic_control = control.clone();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let code = if std::thread::current().name() == Some("zoo-png-writer") {
            "zoo_writer_panicked"
        } else {
            "zoo_render_panicked"
        };
        panic_control.fail(Failure::new(code, info));
        previous(info);
    }));
    let environment = std::env::vars_os()
        .filter(|(k, _)| k.to_string_lossy().starts_with("WGPU_"))
        .map(|(k, v)| {
            Ok((
                k.into_string()
                    .map_err(|_| Failure::new("zoo_render_override", "nonUTF8 WGPU key"))?,
                v.into_string()
                    .map_err(|_| Failure::new("zoo_render_override", "nonUTF8 WGPU value"))?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, Failure>>()?;
    let (renderer, admission) = if options.mode == Mode::HeadlessExport {
        let r = crate::bootstrap::renderer::admit(
            &Selection {
                name: options.adapter.clone(),
                device_type: options.device_type.clone(),
            },
            &TargetSpec::default(),
            &environment,
        )?;
        (Some(r.resources), json!(r.admission))
    } else {
        (None, Value::Null)
    };
    if clock::now() >= started_ns + 30_000_000_000 {
        return Err(Failure::new(
            "zoo_capture_timeout",
            "initial renderer preparation used first-shot budget",
        ));
    }
    let root_id = root.identity;
    let tmp_id = root.tmp_identity;
    let root_path = root.path().to_owned();
    let gate = gate::Gate::new(&plan.fault);
    let mut app = super::application_for(Some(root_path.clone()), renderer, gate.source());
    let image = app.world().resource::<Capture>().image.clone();
    let active = request(
        app.world_mut(),
        format!("{}-{}", root_id.device, root_id.inode),
        image,
        1,
        Shot::at(plan.indices[0])?,
        started_ns,
        plan.fault.clone(),
    );
    let foreign = app.world_mut().spawn_empty().id();
    let device = Arc::new(Mutex::new(None::<wgpu::Device>));
    let staged_device = device.clone();
    let status = control.clone();
    let path = root_path.clone();
    let fault = plan.fault.clone();
    let first_filename = Shot::at(plan.indices[0])?.filename;
    let staged = Arc::new(move |stage: &crate::bootstrap::root::publication::Stage| {
        clock::trace("stage", json!(stage));
        match fault.as_str() {
            "tmp-swap" => {
                std::fs::rename(path.join("tmp"), path.join("tmp-held"))
                    .map_err(|e| Failure::new("zoo_publication_io", e))?;
                std::fs::create_dir(path.join("tmp"))
                    .map_err(|e| Failure::new("zoo_publication_io", e))?;
                std::fs::write(path.join("tmp/sentinel"), b"foreign tmp")
                    .map_err(|e| Failure::new("zoo_publication_io", e))?;
            }
            "root-swap" => {
                std::fs::rename(&path, path.with_file_name("export-held"))
                    .map_err(|e| Failure::new("zoo_publication_io", e))?;
                std::fs::create_dir(&path).map_err(|e| Failure::new("zoo_publication_io", e))?;
                std::fs::create_dir(path.join("tmp"))
                    .map_err(|e| Failure::new("zoo_publication_io", e))?;
                std::fs::write(path.join("tmp/sentinel"), b"foreign root")
                    .map_err(|e| Failure::new("zoo_publication_io", e))?;
            }
            "blocked-stage" => {
                status.fail(Failure::new("zoo_cancelled", "own blocked staging scope"));
                let barrier = std::sync::Barrier::new(2);
                barrier.wait();
            }
            "cancel-staged" => status.fail(Failure::new(
                "zoo_cancelled",
                "own terminal after actual staging",
            )),
            "device-staged" => {
                staged_device
                    .lock()
                    .unwrap()
                    .as_ref()
                    .ok_or_else(|| Failure::new("zoo_device_lost", "owned device absent"))?
                    .destroy();
                status.fail(Failure::new(
                    "zoo_device_lost",
                    "own device destroyed after actual staging",
                ));
            }
            "writer-panic" => panic!("intentional own writer unwind after actual staging"),
            _ => {}
        }
        Ok(())
    });
    let tls_tail = if plan.fault == "blocked-tail" {
        Some(Arc::new(|| {
            clock::trace("tls_blocked", json!({"actual_tls_destructor":true}));
            let barrier = std::sync::Barrier::new(2);
            barrier.wait();
        }) as crate::export::writer::TailObserver)
    } else {
        None
    };
    let commit = if plan.fault == "destination" {
        let path = root_path.clone();
        Some(Arc::new(move || {
            clock::trace("commit_interposition", json!({"after_final_guard":true}));
            std::fs::write(path.join(&first_filename), b"foreign sentinel")
                .map_err(|e| Failure::new("zoo_publication_io", e))
        }) as crate::export::writer::CommitObserver)
    } else {
        None
    };
    let published = if plan.fault == "fatal-after-publish" {
        let status = control.clone();
        Some(
            Arc::new(move |_: &crate::bootstrap::root::publication::FileAck| {
                status.fail(Failure::new(
                    "zoo_cancelled",
                    "own terminal after timely physical publication",
                ))
            }) as crate::export::writer::PublishedObserver,
        )
    } else {
        None
    };
    let writer = Writer::start(
        root,
        control.clone(),
        Observers {
            commit,
            published,
            staged: Some(staged),
            tls_tail,
        },
    )?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let maps = Arc::new(AtomicUsize::new(0));
    let shared = frame::Shared {
        blocked_shader: Arc::default(),
        device,
        control: control.clone(),
        sender,
        maps: maps.clone(),
        shader_pending: Arc::new(AtomicBool::new(false)),
    };
    frame::install(&mut app, shared);
    let owner = Arc::new(Mutex::new(Owner {
        control: control.clone(),
        writer: Some(writer),
        plan,
        index: 0,
        updates: Updates::default(),
        active: active.clone(),
        intake: None,
        receiver,
        accepted: Vec::new(),
        proof: None,
        result: None,
        admission,
        root_id,
        tmp_id,
        gate,
        gate_released: false,
        shader: None,
        shader_injected: false,
        injected: false,
        backup: None,
        maps,
        foreign,
        headless: options.mode == Mode::HeadlessExport,
        runtime_profile: Value::Null,
    }));
    app.init_resource::<MainImages>()
        .insert_resource(Controller(owner.clone()))
        .insert_resource(RunFlag(true))
        .insert_resource(frame::Active {
            request: active,
            snapshot: None,
        })
        .add_systems(First, tick)
        .add_systems(Last, snapshot);
    #[cfg(feature = "native")]
    if options.mode == Mode::NativeExport {
        app.insert_resource(bevy::winit::WinitSettings::continuous());
    }
    if options.mode == Mode::HeadlessExport {
        app.add_plugins(bevy::app::ScheduleRunnerPlugin::run_loop(
            Duration::from_millis(1),
        ));
    }
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.run()));
    drop(app);
    let mut owner = owner.lock().unwrap_or_else(|p| p.into_inner());
    if ran.is_err() {
        control.fail(Failure::new(
            "zoo_render_panicked",
            "own application/render schedule unwound",
        ));
    }
    if owner.result.is_none() {
        if control.failure().is_none() {
            control.fail(Failure::new(
                "zoo_lifecycle_failed",
                "runner ended before export owner",
            ));
        }
        owner.finish();
    }
    let mut report = owner.result.take().expect("terminal owner report");
    let remaining = control.cleanup_remaining();
    report["cleanup"]["app_dropped"] = json!(true);
    if let Some(error) = control.failure() {
        let code = if error.code == "zoo_cancelled" {
            if error.detail.contains("signal 15") {
                143
            } else {
                130
            }
        } else {
            1
        };
        report["error"] = json!(error);
        report["exit_code"] = json!(code);
        report["export_status"] = json!("incomplete");
        report["phase"] = json!("failed");
    }
    if let Err(e) = remaining {
        report["cleanup"]["error"] = json!(e);
        report["exit_code"] = json!(1);
        report["export_status"] = json!("incomplete");
    }
    Ok((report["exit_code"].as_u64().unwrap_or(1) as u8, report))
}
fn tick(world: &mut World) {
    frame::pipeline_update(world);
    let controller = world.resource::<Controller>().clone();
    let mut owner = controller.0.lock().unwrap_or_else(|p| p.into_inner());
    if owner.result.is_some() {
        return;
    }
    if let Err(e) = owner.step(world) {
        owner.control.fail(e);
    }
    if owner.control.failure().is_some() || owner.index >= owner.plan.indices.len() {
        world.resource_mut::<RunFlag>().0 = false;
        for mut c in world.query::<&mut Camera>().iter_mut(world) {
            c.is_active = false;
        }
        owner.control.stop();
        owner.finish();
        world.write_message(AppExit::Success);
    }
}
impl Owner {
    fn step(&mut self, world: &mut World) -> Result<(), Failure> {
        self.updates.before_update()?;
        if self.runtime_profile.is_null() {
            let windows = world.query::<&Window>().iter(world).count();
            let raw_handles = world
                .query::<&bevy::window::RawHandleWrapper>()
                .iter(world)
                .count();
            if self.headless && (windows != 0 || raw_handles != 0) {
                return Err(Failure::new(
                    "zoo_target_mismatch",
                    "headless owner acquired a native Window/RawHandle",
                ));
            }
            self.runtime_profile = json!({"headless":self.headless,"window_owners":windows,"raw_handle_owners":raw_handles,"nonpipelined":true,"camera_msaa":4,"target":[1440,900],"scale":1});
        }
        // Preserve already valid physical publications even if a later terminal is known.
        if let Some(writer) = &mut self.writer {
            match writer.poll() {
                Ok(Some(receipt)) => {
                    let ack = receipt.result?;
                    let intake = self.intake.as_mut().ok_or_else(|| {
                        Failure::new("zoo_capture_correlation", "fileack without active intake")
                    })?;
                    intake.published(
                        &receipt.token,
                        self.active.origin
                            + Duration::from_nanos(
                                receipt.published_ns.saturating_sub(self.active.origin_ns),
                            ),
                    )?;
                    let record = json!({"origin_ns":self.active.origin_ns,"published_ns":receipt.published_ns,"token":receipt.token,"ack":ack,"image":{"width":1440,"height":900,"color":"rgb8"},"frame":self.proof.take()});
                    clock::trace("published", record.clone());
                    self.accepted.push(record);
                    self.index += 1;
                    self.intake = None;
                    if self.index < self.plan.indices.len() && self.control.check_terminal().is_ok()
                    {
                        world.despawn(self.active.entity);
                        self.active = request(
                            world,
                            self.active.run.clone(),
                            self.active.image.clone(),
                            self.active.generation + 1,
                            Shot::at(self.plan.indices[self.index])?,
                            clock::now(),
                            self.plan.fault.clone(),
                        );
                        world.insert_resource(frame::Active {
                            request: self.active.clone(),
                            snapshot: None,
                        });
                        self.injected = false;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    if self.control.failure().is_none() {
                        return Err(e);
                    }
                }
            }
        }
        if self.index >= self.plan.indices.len() {
            return Ok(());
        }
        self.control.check_terminal()?;
        Deadline::at(self.active.origin).check(Instant::now())?;
        let spec = &self.active.shot;
        world.resource_mut::<Zoo>().selected = spec.model;
        *world.resource_mut::<VisualState>() = match spec.state.as_str() {
            "ready" => VisualState::Ready,
            "used" => VisualState::Used,
            _ => VisualState::Locked,
        };
        {
            let mut views = world.resource_mut::<Views>();
            views.yaw = spec.yaw;
            views.pitch = spec.pitch;
        }
        if !self.gate_released
            && self.gate.started.load(Ordering::SeqCst)
            && self.plan.fault.ends_with("delay")
        {
            if self.active.bound.get().is_some() || self.active.copied.load(Ordering::SeqCst) {
                return Err(Failure::new(
                    "zoo_asset_failed",
                    "capture passed blocked required reader",
                ));
            }
            clock::trace(
                "asset_reader_release",
                json!({"pending_observed":true,"within_original_deadline":true}),
            );
            self.gate
                .release
                .try_send(())
                .map_err(|e| Failure::new("zoo_asset_failed", e))?;
            self.gate_released = true;
        }
        if self.plan.fault == "shader-delay"
            && world
                .resource::<frame::Shared>()
                .shader_pending
                .load(Ordering::SeqCst)
            && let Some((id, shader)) = self.shader.take()
        {
            world
                .resource_mut::<Assets<Shader>>()
                .insert(id, shader)
                .map_err(|e| Failure::new("zoo_asset_failed", e))?;
            clock::trace(
                "shader_release",
                json!({"actual_pipeline_pending_observed":true}),
            );
        }
        while let Ok(mut delivery) = self.receiver.try_recv() {
            if self.intake.is_some() {
                return Err(Failure::new(
                    "zoo_capture_correlation",
                    "readback while encoder outstanding",
                ));
            }
            let bound = self
                .active
                .bound
                .get()
                .ok_or_else(|| {
                    Failure::new(
                        "zoo_capture_correlation",
                        "readback has no physical render binding",
                    )
                })?
                .clone();
            if self.plan.fault == "stale" && self.index > 0 {
                let (old, bytes, proof) = self.backup.take().ok_or_else(|| {
                    Failure::new("zoo_capture_correlation", "no original frame retained")
                })?;
                delivery.token = old;
                delivery.pixels.rgba = bytes;
                delivery.proof = proof;
            } else if self.plan.fault == "stale" {
                self.backup = Some((
                    delivery.token.clone(),
                    delivery.pixels.rgba.clone(),
                    delivery.proof.clone(),
                ));
            }
            if self.plan.fault == "foreign" {
                delivery.token.capture_entity = format!("{:?}", self.foreign);
            }
            if self.plan.fault == "path" {
                delivery.token.shot.filename = "../outside-sentinel".into();
            }
            if self.plan.fault == "late" {
                let remaining = Deadline::at(self.active.origin).remaining(Instant::now())?;
                std::thread::park_timeout(remaining + Duration::from_millis(2));
            }
            let mut intake = Intake::new(bound.clone(), self.active.origin)?;
            intake.readback(&delivery.token, Instant::now())?;
            if self.plan.fault == "duplicate" {
                intake.readback(&delivery.token, Instant::now())?;
            }
            self.control.activate(&bound)?;
            if self.plan.fault == "encode" {
                delivery.pixels.rgba.pop();
            }
            if self.plan.fault == "stage-io" {
                self.writer
                    .as_ref()
                    .expect("live writer")
                    .tmp_readonly(true)?;
            }
            self.proof = Some(delivery.proof);
            self.intake = Some(intake);
            self.writer.as_mut().expect("live writer").submit(
                delivery.token,
                self.active.origin,
                delivery.pixels,
            )?;
        }
        Ok(())
    }
    fn finish(&mut self) {
        if self.result.is_some() {
            return;
        }
        self.control.stop();
        self.gate.release.close();
        let mut cleanup_error = None;
        let mut physical = json!({});
        let mut manifest_ack = Value::Null;
        if let Some(writer) = self.writer.take() {
            let mut joined = writer.finish_run();
            if self.plan.fault == "stage-io"
                && let Err(e) = joined.publication.tmp_readonly(false)
            {
                cleanup_error = Some(e);
            }
            // Drain genuine success receipts before final failure metadata, never start a successor.
            for receipt in joined.receipts {
                if let Ok(ack) = receipt.result
                    && let Some(intake) = &mut self.intake
                    && intake
                        .published(
                            &receipt.token,
                            self.active.origin
                                + Duration::from_nanos(
                                    receipt.published_ns.saturating_sub(self.active.origin_ns),
                                ),
                        )
                        .is_ok()
                {
                    self.accepted.push(json!({"origin_ns":self.active.origin_ns,"published_ns":receipt.published_ns,"token":receipt.token,"ack":ack,"frame":self.proof.take()}));
                }
            }
            if let Some(intake) = &mut self.intake {
                intake.terminate();
            }
            if let Some(e) = joined.join_error {
                self.control.fail(e);
            }
            if let Some(e) = joined.publication.cleanup_failure() {
                cleanup_error = Some(e.clone());
            }
            if self.maps.load(Ordering::SeqCst) != 0 {
                cleanup_error = Some(Failure::new(
                    "zoo_cleanup_failed",
                    "owned map scope still active",
                ));
            }
            if let Err(e) = self.control.cleanup_remaining() {
                cleanup_error = Some(e);
            }
            let complete = !self.plan.partial
                && self.accepted.len() == 67
                && self.control.failure().is_none()
                && cleanup_error.is_none();
            let manifest = json!({"schema":1,"run":self.active.run,"world":self.active.world,"expected_outputs":67,"planned_outputs":self.plan.indices.len(),"export_status":if complete{"complete"}else if self.control.failure().is_none(){"partial"}else{"incomplete"},"accepted":self.accepted,"physical_files":joined.publication.files(),"error":self.control.failure(),"cleanup":{"writer_joined":true,"readback_scopes_ended":self.maps.load(Ordering::SeqCst)==0,"error":cleanup_error,"process_join":"external"},"runtime_profile":self.runtime_profile,"admission":self.admission,"updates":self.updates.count(),"root_identity":self.root_id,"tmp_identity":self.tmp_id});
            let bytes = serde_json::to_vec_pretty(&manifest).expect("serializable run metadata");
            match joined.publication.publish(
                "export.json",
                &bytes,
                || self.control.cleanup_remaining().map(|_| ()),
                |_| Ok(()),
            ) {
                Ok(ack) => manifest_ack = json!(ack),
                Err(e) => {
                    cleanup_error.get_or_insert(e);
                }
            }
            physical = json!(joined.publication.files());
        }
        let error = self.control.failure();
        let complete = !self.plan.partial
            && self.accepted.len() == 67
            && error.is_none()
            && cleanup_error.is_none();
        let code = if cleanup_error.is_some() {
            1
        } else if let Some(e) = &error {
            if e.code == "zoo_cancelled" {
                if e.detail.contains("signal 15") {
                    143
                } else {
                    130
                }
            } else {
                1
            }
        } else if complete {
            0
        } else {
            2
        };
        self.result = Some(
            json!({"phase":if complete{"complete"}else if error.is_some(){"failed"}else{"partial"},"export_status":if complete{"complete"}else if error.is_none(){"partial"}else{"incomplete"},"expected_outputs":67,"planned_outputs":self.plan.indices.len(),"published_outputs":self.accepted.len(),"accepted":self.accepted,"physical_files":physical,"manifest_ack":manifest_ack,"runtime_profile":self.runtime_profile,"admission":self.admission,"root_identity":self.root_id,"tmp_identity":self.tmp_id,"error":error,"exit_code":code,"updates":self.updates.count(),"cleanup":{"writer_joined":true,"readback_scopes_ended":self.maps.load(Ordering::SeqCst)==0,"error":cleanup_error,"process_join":"external","deadline_ns":self.control.cleanup_deadline()}}),
        );
    }
}
fn snapshot(world: &mut World) {
    if !world.resource::<RunFlag>().0 {
        return;
    }
    let controller = world.resource::<Controller>().clone();
    let mut owner = controller.0.lock().unwrap_or_else(|p| p.into_inner());
    if owner.control.check_terminal().is_err() {
        return;
    }
    // Preserve the actual source payload before Bevy's public take_gpu_data consumes
    // RENDER_WORLD-only bytes. This runs even while another required asset is pending.
    let images = world
        .resource::<Assets<Image>>()
        .iter()
        .map(|(id, v)| {
            (
                id,
                frame::image_meta(v),
                frame::image_hash(v),
                v.data.is_some(),
                v.asset_usage == bevy::asset::RenderAssetUsages::RENDER_WORLD,
            )
        })
        .collect::<Vec<_>>();
    {
        let mut cache = world.resource_mut::<MainImages>();
        for (id, meta, full, has_data, render_only) in images {
            if has_data || !render_only || cache.0.get(&id).is_none_or(|(old, _)| old != &meta) {
                cache.0.insert(id, (meta, full));
            }
        }
    }
    if !owner.shader_injected
        && ["shader-delay", "shader-error"].contains(&owner.plan.fault.as_str())
    {
        let handles = world.resource::<LevelAssets>().handles().to_vec();
        let shader = handles
            .iter()
            .find(|h| h.type_id() == std::any::TypeId::of::<Shader>())
            .map(|h| h.clone().typed::<Shader>());
        if let Some(h) = shader
            && let Some(original) = world.resource_mut::<Assets<Shader>>().remove(h.id())
        {
            if owner.plan.fault == "shader-delay" {
                *world
                    .resource::<frame::Shared>()
                    .blocked_shader
                    .lock()
                    .unwrap() = Some(h.id());
                world
                    .resource::<frame::Shared>()
                    .shader_pending
                    .store(false, Ordering::SeqCst);
                owner.shader = Some((h.id(), original));
            } else {
                world
                    .resource_mut::<Assets<Shader>>()
                    .insert(
                        h.id(),
                        Shader::from_wesl("invalid shader syntax !!!", "zoo-negative-ground.wesl"),
                    )
                    .expect("live shader identity");
            }
            owner.shader_injected = true;
        }
    }
    if !owner.injected && owner.active.first_prepared.load(Ordering::SeqCst) {
        match owner.plan.fault.as_str() {
            "state" => *world.resource_mut::<VisualState>() = VisualState::Locked,
            "viewport" => {
                for mut c in world.query::<&mut Camera>().iter_mut(world) {
                    if c.order == 3 {
                        c.viewport
                            .as_mut()
                            .expect("active orbit")
                            .physical_position
                            .x = 1;
                    }
                }
            }
            "target" => {
                let other = world
                    .resource_mut::<Assets<Image>>()
                    .add(Image::new_target_texture(
                        1440,
                        900,
                        TextureFormat::Rgba8UnormSrgb,
                        None,
                    ));
                for (mut t, c) in world
                    .query::<(&mut RenderTarget, &Camera)>()
                    .iter_mut(world)
                {
                    if c.order == 3 {
                        *t = RenderTarget::Image(other.clone().into());
                    }
                }
            }
            "signal-int" => unsafe {
                libc::raise(libc::SIGINT);
            },
            "signal-term" => unsafe {
                libc::raise(libc::SIGTERM);
            },
            "allocation" => {
                let mut image =
                    Image::new_target_texture(1440, 900, TextureFormat::Rgba8UnormSrgb, None);
                image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
                world
                    .resource_mut::<Assets<Image>>()
                    .insert(owner.active.image.id(), image)
                    .expect("live image identity");
            }
            _ => {}
        }
        owner.injected = true;
    }
    let result = take_snapshot(world, &owner.active);
    match result {
        Ok(s) => world.resource_mut::<frame::Active>().snapshot = s,
        Err(e) => {
            owner.control.fail(e);
            world.resource_mut::<RunFlag>().0 = false;
            for mut camera in world.query::<&mut Camera>().iter_mut(world) {
                camera.is_active = false;
            }
        }
    }
}
fn displayed(world: &World, mut entity: Entity) -> bool {
    loop {
        if world
            .get::<Node>(entity)
            .is_some_and(|n| n.display == Display::None)
        {
            return false;
        }
        let Some(parent) = world.get::<ChildOf>(entity) else {
            return true;
        };
        entity = parent.parent();
    }
}
fn take_snapshot(
    world: &mut World,
    req: &frame::Request,
) -> Result<Option<frame::Snapshot>, Failure> {
    let spec = &req.shot;
    let state = *world.resource::<VisualState>();
    let expected_state = match spec.state.as_str() {
        "ready" => VisualState::Ready,
        "used" => VisualState::Used,
        _ => VisualState::Locked,
    };
    if world.resource::<Zoo>().selected != spec.model || state != expected_state {
        return Err(Failure::new(
            "zoo_state_mismatch",
            "actual model/preview state differs from immutable recipe",
        ));
    }
    let server = world.resource::<AssetServer>();
    for h in world.resource::<LevelAssets>().handles() {
        if let Some(bevy::asset::LoadState::Failed(e)) = server.get_load_state(h.id()) {
            return Err(Failure::new("zoo_asset_failed", e));
        }
        if !server.is_loaded_with_dependencies(h.id()) {
            return Ok(None);
        }
    }
    let caption_font = world
        .query_filtered::<&TextFont, With<Caption>>()
        .single(world)
        .map_err(|e| Failure::new("zoo_font_mismatch", e))?;
    let bevy::text::FontSource::Handle(font) = &caption_font.font else {
        return Err(Failure::new(
            "zoo_font_mismatch",
            "caption has no original font handle",
        ));
    };
    let font = font.clone();
    let server = world.resource::<AssetServer>();
    if server
        .get_path(font.id())
        .is_none_or(|p| p.path() != std::path::Path::new("fonts/Barlow-Regular.ttf"))
    {
        return Err(Failure::new(
            "zoo_font_mismatch",
            "caption font path changed",
        ));
    }
    if let Some(bevy::asset::LoadState::Failed(e)) = server.get_load_state(font.id()) {
        return Err(Failure::new("zoo_asset_failed", e));
    }
    if !server.is_loaded_with_dependencies(font.id())
        || world.resource::<Assets<Font>>().get(font.id()).is_none()
    {
        return Ok(None);
    }
    let mut cameras = Vec::new();
    for (entity, camera, target, transform, msaa, view) in world
        .query::<(
            Entity,
            &Camera,
            &RenderTarget,
            &GlobalTransform,
            &Msaa,
            Option<&View>,
        )>()
        .iter(world)
    {
        if msaa.samples() != 4 {
            return Err(Failure::new(
                "zoo_camera_mismatch",
                "original MSAA4 changed",
            ));
        }
        if !matches!(target,RenderTarget::Image(t) if t.handle==req.image&&t.scale_factor==1.) {
            return Err(Failure::new(
                "zoo_target_mismatch",
                "camera target or scale changed",
            ));
        }
        if !camera.is_active {
            continue;
        }
        let rect = camera
            .viewport
            .as_ref()
            .map(|v| {
                [
                    v.physical_position.x,
                    v.physical_position.y,
                    v.physical_size.x,
                    v.physical_size.y,
                ]
            })
            .unwrap_or([0, 0, 1440, 900]);
        if ![3, 4].contains(&camera.order) || rect != [0, 0, 1440, 900] {
            return Err(Failure::new(
                "zoo_camera_mismatch",
                "active order/viewport differs from orbit+UI recipe",
            ));
        }
        if view == Some(&View::Orbit) {
            let projection = world.get::<Projection>(entity).expect("camera projection");
            let height = spec.model.map_or(16., |i| if i == 10 { 3.7 } else { 3.2 });
            if !matches!(projection,Projection::Orthographic(p) if matches!(p.scaling_mode,bevy::camera::ScalingMode::FixedVertical{viewport_height} if viewport_height==height))
            {
                return Err(Failure::new(
                    "zoo_camera_mismatch",
                    "canonical orthographic height changed",
                ));
            }
            let mut recipe = Views::default();
            recipe.yaw = spec.yaw;
            recipe.pitch = spec.pitch;
            let focus = spec
                .model
                .map_or(Vec3::ZERO, |i| position(i) + Vec3::Y * 0.90);
            if transform.to_matrix()
                != recipe
                    .transform(View::Orbit, focus, spec.model.is_none())
                    .to_matrix()
            {
                return Err(Failure::new(
                    "zoo_camera_mismatch",
                    "actual orbit matrix differs from canonical recipe",
                ));
            }
        }
        cameras.push((entity,json!({"msaa":msaa.samples(),"entity":format!("{:?}",entity),"order":camera.order,"viewport":rect,"projection":camera.clip_from_view().to_cols_array(),"transform":transform.to_matrix().to_cols_array()})));
    }
    if cameras.len() != 2 {
        return Ok(None);
    }
    let mut expected = BTreeMap::new();
    let mut images = Vec::new();
    for (id, image) in world.resource::<Assets<Image>>().iter() {
        if id != req.image.id() {
            expected.insert(
                format!("image:{id:?}"),
                world
                    .resource::<MainImages>()
                    .0
                    .get(&id)
                    .map(|(_, hash)| hash.clone())
                    .unwrap_or_else(|| frame::image_hash(image)),
            );
            images.push(id);
        }
    }
    let mut meshes = Vec::new();
    for (id, m) in world.resource::<Assets<Mesh>>().iter() {
        expected.insert(format!("mesh:{id:?}"), frame::hash(m));
        meshes.push(id);
    }
    let mut materials = Vec::new();
    for (id, m) in world.resource::<Assets<StandardMaterial>>().iter() {
        expected.insert(format!("material:{id:?}"), frame::hash(m));
        materials.push(id);
    }
    let mut grounds = Vec::new();
    for (id, m) in world
        .resource::<Assets<crate::ground::ShadowCatcher>>()
        .iter()
    {
        expected.insert(format!("ground:{id:?}"), frame::hash(m));
        grounds.push(id);
    }
    let caption_name = spec.model.map_or("Alle 13 Modelle".to_owned(), |i| {
        format!("{:02} / 13    {}", i + 1, MODELS[i].1)
    });
    let phase = match expected_state {
        VisualState::Ready => "Bereit",
        VisualState::Used => "Benutzt / abgeholt",
        VisualState::Locked => "Gesperrt",
    };
    let caption = world
        .query_filtered::<&Text, With<Caption>>()
        .single(world)
        .map_err(|e| Failure::new("zoo_scene_mismatch", e))?;
    if caption.0 != format!("MODELL-ZOO\n{caption_name}    ·    {phase}") {
        return Err(Failure::new(
            "zoo_state_mismatch",
            "actual caption differs from canonical model/state",
        ));
    }
    let mut glyphs = BTreeMap::new();
    let mut texts = Vec::new();
    for (entity, text, node, computed, transform, layout, text_font) in world
        .query::<(
            Entity,
            &Text,
            &Node,
            &ComputedNode,
            &bevy::ui::UiGlobalTransform,
            &TextLayoutInfo,
            &TextFont,
        )>()
        .iter(world)
    {
        if !displayed(world, entity) {
            continue;
        }
        if !matches!(&text_font.font,bevy::text::FontSource::Handle(actual) if actual==&font) {
            return Err(Failure::new(
                "zoo_font_mismatch",
                "visible text is not bound to original Barlow font",
            ));
        }
        if !text.0.is_empty() && layout.glyphs.is_empty() {
            return Ok(None);
        }
        if computed.size().min_element() <= 0. {
            return Ok(None);
        }
        let center = transform.affine().translation;
        let size = computed.size();
        if let Val::Px(left) = node.left
            && (center.x - left.round() - size.x / 2.).abs() > 0.001
        {
            return Ok(None);
        }
        if let Val::Px(top) = node.top
            && (center.y - top.round() - size.y / 2.).abs() > 0.001
        {
            return Ok(None);
        }
        for g in &layout.glyphs {
            *glyphs
                .entry(format!("{:?}", g.atlas_info.texture))
                .or_insert(0) += 1;
        }
        texts.push(json!({"entity":format!("{:?}",entity),"text":text.0,"layout":format!("{:?}",layout),"center":[center.x,center.y],"size":[size.x,size.y]}));
    }
    if glyphs.is_empty() {
        return Ok(None);
    }
    let mut objects = Vec::new();
    let mut instances = Vec::new();
    for (entity, mesh, material, ground, transform, visibility, visible) in world
        .query::<(
            Entity,
            &Mesh3d,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&MeshMaterial3d<crate::ground::ShadowCatcher>>,
            &GlobalTransform,
            &InheritedVisibility,
            &ViewVisibility,
        )>()
        .iter(world)
    {
        if visible.get() {
            let t = transform.to_matrix().transpose();
            instances.push((
                entity,
                mesh.0.id(),
                material
                    .map(|m| m.0.id().untyped())
                    .or_else(|| ground.map(|g| g.0.id().untyped())),
                [t.x_axis, t.y_axis, t.z_axis],
            ));
        }
        objects.push(json!({"entity":format!("{:?}",entity),"mesh":format!("{:?}",mesh.0.id()),"material":material.map(|m|format!("{:?}",m.0.id())),"transform":transform.to_matrix().to_cols_array(),"visible":visibility.get()}));
    }
    objects.sort_by_key(|v| v["entity"].as_str().unwrap_or("").to_owned());
    texts.sort_by_key(|v| v["entity"].as_str().unwrap_or("").to_owned());
    let ground_entity = world
        .query_filtered::<Entity, With<crate::ground::ShadowGround>>()
        .single(world)
        .map_err(|e| Failure::new("zoo_scene_mismatch", e))?;
    Ok(Some(frame::Snapshot {
        expected,
        images,
        meshes,
        materials,
        grounds,
        instances,
        scene: json!({"model":spec.model,"state":spec.state,"objects":objects,"texts":texts,"font":format!("{:?}",font.id())}),
        cameras,
        glyphs,
        ground_entity,
    }))
}
