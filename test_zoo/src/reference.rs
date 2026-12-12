//! Native reference preparation. Window/Surface target, never the Image-export driver.
use super::*;
use crate::{
    bootstrap::{Failure, Options, root::ClaimedRoot},
    export::{clock, probe::Plan, writer::Control},
};
use bevy::{
    render::{
        RenderApp,
        renderer::{RenderGraph, RenderGraphSystems},
        view::window::{ExtractedWindow, SurfaceData},
    },
    window::RawHandleWrapper,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Resource, Clone)]
struct Probe {
    telemetry: Arc<Mutex<Value>>,
    result: Arc<Mutex<Option<(u8, Value)>>>,
    control: Control,
    start: u64,
    updates: Arc<Mutex<crate::export::Updates>>,
}
#[derive(Resource)]
struct NativeTelemetry(Arc<Mutex<Value>>);

pub(crate) fn run() -> std::process::ExitCode {
    let started = clock::now();
    let result = (|| {
        let args = std::env::args().skip(1).collect::<Vec<_>>();
        let split = args
            .iter()
            .position(|v| v == "--reference")
            .ok_or_else(|| Failure::new("zoo_invalid_arguments", "--reference required"))?;
        let options = Options::parse(&args[..split])?;
        if options.mode != crate::bootstrap::Mode::NativeExport
            || args.get(split + 1).map(String::as_str) != Some("probe")
            || args.len() != split + 2
        {
            return Err(Failure::new(
                "zoo_invalid_arguments",
                "currently requires --zoo-capture ROOT --reference probe",
            ));
        }
        let plan = Plan::small(vec![20], "none".into())?;
        if !crate::export::process::is_worker() {
            return crate::export::process::supervise(&options, &plan, started);
        }
        let start = crate::export::process::worker_start(&plan)?;
        let root = ClaimedRoot::claim(options.root.as_deref().unwrap())?;
        root.probe_tmp()?;
        clock::trace(
            "root_claimed",
            json!({"root_identity":root.identity,"tmp_identity":root.tmp_identity}),
        );
        probe(start, root)
    })();
    let (code, mut report) = match result {
        Ok(r) => r,
        Err(e) => (
            1,
            json!({"error":e,"phase":"native_reference_failed","export_status":"incomplete","published_outputs":0,"expected_outputs":67}),
        ),
    };
    report["zoo_result"] = json!(true);
    report["exit_code"] = json!(code);
    println!("{report}");
    std::process::ExitCode::from(code)
}
fn probe(start: u64, root: ClaimedRoot) -> Result<(u8, Value), Failure> {
    let control = Control::for_process();
    let guard = control.clone();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        guard.fail(Failure::new("zoo_native_reference_panicked", info));
        hook(info);
    }));
    let result = Arc::new(Mutex::new(None));
    let telemetry = Arc::new(Mutex::new(Value::Null));
    let probe = Probe {
        telemetry: telemetry.clone(),
        result: result.clone(),
        control: control.clone(),
        start,
        updates: Arc::default(),
    };
    let mut app = application_config(None, None, None, true);
    app.insert_resource(probe).add_systems(Last, check_probe);
    app.sub_app_mut(RenderApp)
        .insert_resource(NativeTelemetry(telemetry))
        .add_systems(
            RenderGraph,
            native_surface
                .after(RenderGraphSystems::Submit)
                .before(RenderGraphSystems::Finish),
        );
    let status = app.run();
    drop(app);
    control.begin_cleanup();
    let item=result.lock().unwrap().take().unwrap_or((1,json!({"error":{"code":"zoo_native_reference_failed","detail":format!("runner ended {status:?}")}})));
    root.verify()?;
    control.cleanup_remaining()?;
    Ok(item)
}
fn native_surface(world: &mut World) {
    let mut q = world.query::<(
        &bevy::render::sync_world::MainEntity,
        &ExtractedWindow,
        Option<&SurfaceData>,
    )>();
    let windows=q.iter(world).map(|(id,w,s)|json!({"window":format!("{id:?}"),"width":w.physical_width,"height":w.physical_height,"surface":s.is_some(),"surface_texture":w.swap_chain_texture.is_some(),"view":w.swap_chain_texture_view.as_ref().map(|v|format!("{:?}",v.id())),"format":format!("{:?}",w.swap_chain_texture_view_format)})).collect::<Vec<_>>();
    let a = world.resource::<bevy::render::renderer::RenderAdapterInfo>();
    *world.resource::<NativeTelemetry>().0.lock().unwrap() = json!({"windows":windows,"vendor":a.vendor,"device":a.device,"driver":a.driver,"driver_info":a.driver_info,"name":a.name,"backend":format!("{:?}",a.backend),"device_type":format!("{:?}",a.device_type)});
}
fn check_probe(world: &mut World) {
    let p = world.resource::<Probe>().clone();
    let attempt = (|| {
        p.updates.lock().unwrap().before_update()?;
        p.control.check_terminal()?;
        if clock::now() >= p.start + 30_000_000_000 {
            return Err(Failure::new(
                "zoo_capture_timeout",
                "native surface probe original30s",
            ));
        }
        let telemetry = p.telemetry.lock().unwrap().clone();
        if telemetry["windows"].as_array().is_none_or(|v| {
            v.is_empty()
                || !v
                    .iter()
                    .all(|w| w["surface"] == true && w["surface_texture"] == true)
        }) {
            return Ok(None);
        }
        if telemetry["name"] != "Apple M1 Pro"
            || telemetry["backend"] != "Metal"
            || telemetry["device_type"] != "IntegratedGpu"
        {
            return Err(Failure::new("zoo_native_profile_mismatch", &telemetry));
        }
        let (window, raw) = world
            .query::<(&Window, &RawHandleWrapper)>()
            .single(world)
            .map_err(|e| Failure::new("zoo_native_visibility", e))?;
        let visibility = visibility(raw)?;
        clock::trace("native_visibility", visibility.clone());
        if !visibility["partly_visible"].as_bool().unwrap_or(false) {
            return Err(Failure::new(
                "zoo_native_visibility",
                "own NSWindow not known partly visible; STOP, no focus/unlock action",
            ));
        }
        if window.physical_size() != UVec2::new(1440, 900) || window.scale_factor() != 1. {
            return Err(Failure::new(
                "zoo_native_geometry",
                "native physical size/scale differs",
            ));
        }
        Ok(Some(
            json!({"phase":"native_visibility_probe","export_status":"incomplete","expected_outputs":67,"published_outputs":0,"native_surface":telemetry,"visibility":visibility,"updates":p.updates.lock().unwrap().count(),"cleanup":{"writer_created":false,"process_join":"external"}}),
        ))
    })();
    match attempt {
        Ok(Some(report)) => {
            p.control.begin_cleanup();
            *p.result.lock().unwrap() = Some((2, report));
            world.write_message(AppExit::Success);
        }
        Err(e) => {
            p.control.fail(e.clone());
            *p.result.lock().unwrap() = Some((
                1,
                json!({"phase":"native_visibility_blocked","error":e,"export_status":"incomplete","published_outputs":0,"expected_outputs":67}),
            ));
            world.write_message(AppExit::Success);
        }
        _ => {}
    }
}
fn visibility(raw: &RawHandleWrapper) -> Result<Value, Failure> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_void};
        #[link(name = "objc")]
        unsafe extern "C" {
            fn sel_registerName(name: *const c_char) -> *const c_void;
            fn objc_msgSend();
        }
        unsafe extern "C" {
            fn pthread_main_np() -> i32;
        }
        if unsafe { pthread_main_np() } != 1 {
            return Err(Failure::new(
                "zoo_native_visibility",
                "AppKit observation requires own main thread",
            ));
        }
        let raw_window_handle::RawWindowHandle::AppKit(handle) = raw.get_window_handle() else {
            return Err(Failure::new(
                "zoo_native_visibility",
                "not an AppKit native handle",
            ));
        };
        // SAFETY: own live Bevy NSView on AppKit's main thread; only documented
        // read-only NSView.window / NSWindow visibility selectors, correct arm64 ABI.
        unsafe {
            let pointer: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let boolean: unsafe extern "C" fn(*mut c_void, *const c_void) -> bool =
                std::mem::transmute(objc_msgSend as *const ());
            let integer: unsafe extern "C" fn(*mut c_void, *const c_void) -> usize =
                std::mem::transmute(objc_msgSend as *const ());
            let win = pointer(
                handle.ns_view.as_ptr(),
                sel_registerName(c"window".as_ptr()),
            );
            if win.is_null() {
                return Err(Failure::new(
                    "zoo_native_visibility",
                    "own NSView has no Window",
                ));
            }
            let shown = boolean(win, sel_registerName(c"isVisible".as_ptr()));
            let mini = boolean(win, sel_registerName(c"isMiniaturized".as_ptr()));
            let occ = integer(win, sel_registerName(c"occlusionState".as_ptr()));
            Ok(
                json!({"nswindow_visible":shown,"miniaturized":mini,"occlusion_state":occ,"partly_visible":shown&&!mini&&(occ&2)!=0,"observation":"own NSWindow read-only, not durable unlock/focus guarantee","ns":clock::now()}),
            )
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = raw;
        Err(Failure::new(
            "zoo_native_visibility",
            "only qualified AppKit profile",
        ))
    }
}
