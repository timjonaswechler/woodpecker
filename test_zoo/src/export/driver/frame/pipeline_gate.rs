//! Diagnostic-only actual specialization/compile hold. No original shader is removed.
use super::*;
use bevy::pbr::SpecializedMaterialPipelineCache;
#[derive(Resource, Clone)]
pub(super) struct Gate(Arc<Mutex<State>>);
struct State {
    shader: Handle<Shader>,
    source: Option<Handle<Shader>>,
    original: Option<CachedRenderPipelineId>,
    held: Option<CachedRenderPipelineId>,
    pending_frames: usize,
    released: bool,
    prepared: bool,
}
pub(super) fn install(app: &mut App) {
    let shader = app
        .world_mut()
        .resource_mut::<Assets<Shader>>()
        .reserve_handle();
    let gate = Gate(Arc::new(Mutex::new(State {
        shader,
        source: None,
        original: None,
        held: None,
        pending_frames: 0,
        released: false,
        prepared: false,
    })));
    app.insert_resource(gate.clone());
    app.sub_app_mut(RenderApp)
        .insert_resource(gate)
        .add_systems(
            Render,
            inject
                .after(RenderSystems::Specialize)
                .before(RenderSystems::QueueMeshes),
        )
        .add_systems(
            RenderGraph,
            observe.after(RenderGraphSystems::Submit).before(copy),
        );
}
pub(super) fn configured(world: &World, fault: &str) -> bool {
    !fault.starts_with("pbr-") || world.resource::<Gate>().0.lock().unwrap().held.is_some()
}
fn inject(world: &mut World) {
    let Some(active) = world.resource::<Current>().active.clone() else {
        return;
    };
    if !active.request.fault.starts_with("pbr-")
        || world.resource::<Shared>().control.check_terminal().is_err()
    {
        return;
    }
    let gate = world.resource::<Gate>().clone();
    let mut g = gate.0.lock().unwrap();
    if g.original.is_none() {
        let mut ids = world
            .resource::<SpecializedMaterialPipelineCache>()
            .values()
            .flat_map(|v| v.values().copied())
            .collect::<Vec<_>>();
        ids.sort_by_key(|id| format!("{id:?}"));
        ids.dedup();
        let cache = world.resource::<PipelineCache>();
        for id in ids {
            // Newly specialized IDs may still be in Bevy's not-yet-flushed queue.
            if id.id() >= cache.pipelines().count() {
                continue;
            }
            let d = cache.get_render_pipeline_descriptor(id);
            let Some(f) = &d.fragment else {
                continue;
            };
            let defs = format!("{:?}", f.shader_defs);
            if defs.contains("BINDLESS")
                && defs.contains("TONEMAP_IN_SHADER")
                && !defs.contains("VERTEX_UVS")
            {
                let mut held = d.clone();
                g.source = Some(f.shader.clone());
                held.fragment.as_mut().unwrap().shader = g.shader.clone();
                g.original = Some(id);
                g.held = Some(cache.queue_render_pipeline(held));
                clock::trace(
                    "pbr_armed",
                    json!({"original":format!("{id:?}"),"held":format!("{:?}",g.held.unwrap()),"shader_defs":defs,"original_shader":format!("{:?}",f.shader.id()),"held_shader":format!("{:?}",g.shader.id()),"original_descriptor_except_fragment_handle":hash(d)}),
                );
                break;
            }
        }
    }
    if let (Some(original), Some(held)) = (g.original, g.held) {
        for view in world
            .resource_mut::<SpecializedMaterialPipelineCache>()
            .values_mut()
        {
            for id in view.values_mut() {
                if *id == original {
                    *id = held;
                }
            }
        }
    }
}
fn observe(world: &mut World) {
    if world.resource::<Shared>().control.check_terminal().is_err() {
        return;
    }
    let Some(active) = world.resource::<Current>().active.clone() else {
        return;
    };
    if !active.request.fault.starts_with("pbr-") {
        return;
    }
    let gate = world.resource::<Gate>().clone();
    let mut g = gate.0.lock().unwrap();
    let Some(held) = g.held else {
        return;
    };
    let cache = world.resource::<PipelineCache>();
    let state = cache.get_render_pipeline_state(held);
    let marks = world.resource::<Marks>().0.lock().unwrap().clone();
    if cache.get_render_pipeline(held).is_some() {
        if !g.prepared {
            clock::trace(
                "pbr_prepared",
                json!({"pipeline":format!("{held:?}"),"iteration":world.resource::<Current>().iteration,"ns":clock::now()}),
            );
            g.prepared = true;
        }
        return;
    }
    let family = |suffix: &str| {
        marks
            .iter()
            .any(|v| v["phase"].as_str().is_some_and(|p| p.ends_with(suffix)))
    };
    if family("::Opaque3d") && family("::Shadow") && family("::Transparent3d") && family("ui") {
        g.pending_frames += 1;
        if g.pending_frames <= 5 || g.pending_frames.is_power_of_two() {
            clock::trace(
                "pbr_pending",
                json!({"iteration":world.resource::<Current>().iteration,"pipeline":format!("{held:?}"),"state":format!("{state:?}"),"other_original_draws":marks,"pending_frames":g.pending_frames,"bound":active.request.bound.get().is_some(),"copied":active.request.copied.load(Ordering::SeqCst),"ns":clock::now()}),
            );
        }
    }
}
pub(super) fn main_update(world: &mut World) {
    if world.resource::<Shared>().control.check_terminal().is_err() {
        return;
    }
    let gate = world.resource::<Gate>().clone();
    let mut g = gate.0.lock().unwrap();
    if g.released || g.pending_frames < 4 {
        return;
    }
    let fault = world.resource::<Active>().request.fault.clone();
    if !["pbr-delay", "pbr-error"].contains(&fault.as_str()) {
        return;
    }
    let Some(source) = g.source.clone() else {
        return;
    };
    let Some(mut original) = world.resource::<Assets<Shader>>().get(source.id()).cloned() else {
        return;
    };
    let source_hash = hash(&original.source);
    if fault == "pbr-error" {
        original = Shader::from_wgsl("not a valid WGSL shader !!!", "zoo-c2-invalid-pbr.wgsl");
    }
    // Delayed alias preserves original source AND import namespace/dependencies.
    world
        .resource_mut::<Assets<Shader>>()
        .insert(g.shader.id(), original)
        .expect("reserved own shader");
    g.released = true;
    clock::trace(
        "pbr_released",
        json!({"pipeline":format!("{:?}",g.held.unwrap()),"original_source_hash":source_hash,"pending_frames":g.pending_frames,"fault":fault,"ns":clock::now()}),
    );
}
