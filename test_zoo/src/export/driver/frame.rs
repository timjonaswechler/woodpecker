//! Physical extraction, successful original draw-command tails and owned readback.
#[path = "frame/graphics.rs"]
mod graphics;
#[path = "frame/pipeline_gate.rs"]
mod pipeline_gate;
pub(super) fn pipeline_update(world: &mut World) {
    pipeline_gate::main_update(world);
}
use super::*;
use bevy::math::Affine3Ext;
use bevy::{
    asset::AssetId,
    core_pipeline::{
        Core3d,
        blit::{BlitPipeline, BlitPipelineKey},
        core_3d::{AlphaMask3d, Opaque3d, Transparent3d},
        tonemapping::tonemapping,
    },
    ecs::system::{
        SystemParamItem,
        lifetimeless::{Read, SRes},
    },
    pbr::{DrawDepthOnlyPrepass, DrawMaterial, DrawPrepass, PreparedMaterial, Shadow},
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        camera::ExtractedCamera,
        erased_render_asset::{self, ErasedRenderAssets},
        mesh::RenderMesh,
        render_asset::{self, RenderAssets},
        render_phase::*,
        render_resource::*,
        renderer::{RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue, ViewQuery},
        view::{ExtractedView, ResolvedCompositingSpace, ViewTarget},
    },
    shader::ShaderCacheError,
    ui_render::{DrawUi, TransparentUi, UiBatch},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(super) fn hash(v: impl std::fmt::Debug) -> String {
    format!("{:x}", Sha256::digest(format!("{v:?}").as_bytes()))
}
pub(super) fn image_meta(v: &Image) -> String {
    hash((
        &v.texture_descriptor,
        &v.sampler,
        &v.texture_view_descriptor,
        &v.asset_usage,
        &v.data_order,
        v.copy_on_resize,
    ))
}
pub(super) fn image_hash(v: &Image) -> String {
    let mut h = Sha256::new();
    h.update(image_meta(v).as_bytes());
    if let Some(bytes) = &v.data {
        h.update(bytes);
    }
    format!("{:x}", h.finalize())
}
type InstanceStamp = (
    Entity,
    AssetId<Mesh>,
    Option<bevy::asset::UntypedAssetId>,
    [Vec4; 3],
);
#[derive(Clone)]
pub(super) struct Snapshot {
    pub expected: BTreeMap<String, String>,
    pub images: Vec<AssetId<Image>>,
    pub meshes: Vec<AssetId<Mesh>>,
    pub materials: Vec<AssetId<StandardMaterial>>,
    pub grounds: Vec<AssetId<crate::ground::ShadowCatcher>>,
    pub instances: Vec<InstanceStamp>,
    pub scene: Value,
    pub cameras: Vec<(Entity, Value)>,
    pub glyphs: BTreeMap<String, usize>,
    pub ground_entity: Entity,
}
pub(super) struct Request {
    pub run: String,
    pub world: String,
    pub generation: u64,
    pub shot: Shot,
    pub entity: Entity,
    pub image: Handle<Image>,
    pub origin: Instant,
    pub origin_ns: u64,
    pub fault: String,
    pub bound: OnceLock<Token>,
    pub target: OnceLock<String>,
    pub copied: AtomicBool,
    pub first_prepared: AtomicBool,
}
#[derive(Resource, Clone)]
pub(super) struct Active {
    pub request: Arc<Request>,
    pub snapshot: Option<Snapshot>,
}
#[derive(Resource, Clone)]
pub(super) struct Shared {
    pub blocked_shader: Arc<Mutex<Option<AssetId<Shader>>>>,
    pub device: Arc<Mutex<Option<wgpu::Device>>>,
    pub control: Control,
    pub sender: std::sync::mpsc::Sender<Delivery>,
    pub maps: Arc<AtomicUsize>,
    pub shader_pending: Arc<AtomicBool>,
}
pub(super) struct Delivery {
    pub token: Token,
    pub pixels: Pixels,
    pub proof: Value,
}
#[derive(Resource, Default)]
struct Current {
    active: Option<Active>,
    iteration: u64,
    stable: u8,
    last: Option<Token>,
    candidate: Option<Token>,
    last_frame: u64,
    last_graphics: Option<Value>,
}
#[derive(Resource, Default)]
struct Receipts(BTreeMap<String, String>);
#[derive(Resource, Default)]
struct Marks(Mutex<Vec<Value>>);
#[derive(Resource, Default)]
struct Tone(Mutex<BTreeMap<String, String>>);
#[derive(Resource, Default)]
struct Attempts(Mutex<Vec<Value>>);
struct Attempt;
impl<P: graphics::Item> RenderCommand<P> for Attempt {
    type Param = SRes<Attempts>;
    type ViewQuery = Read<ExtractedView>;
    type ItemQuery = ();
    fn render<'w>(
        item: &P,
        view: &'w ExtractedView,
        _: Option<()>,
        attempts: SystemParamItem<'w, '_, Self::Param>,
        _: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        attempts
            .into_inner()
            .0
            .lock()
            .unwrap()
            .push(graphics::item(item, view.retained_view_entity));
        RenderCommandResult::Success
    }
}
#[derive(Resource)]
struct Installed;
fn key<T: std::fmt::Debug>(prefix: &str, id: T) -> String {
    format!("{prefix}:{id:?}")
}
fn extract(active: Extract<Res<Active>>, mut current: ResMut<Current>) {
    current.active = Some(active.clone());
}
fn collect(world: &mut World) {
    if world.resource::<Shared>().control.check_terminal().is_err() {
        return;
    }
    if let Some(active) = world.resource::<Current>().active.clone()
        && active.request.fault == "allocation"
        && active.request.first_prepared.load(Ordering::SeqCst)
        && !active.request.copied.load(Ordering::SeqCst)
    {
        world
            .resource_mut::<RenderAssets<GpuImage>>()
            .remove(active.request.image.id());
    }
    let mut updates = Vec::new();
    if let Some(a) = world.get_resource::<render_asset::ExtractedAssets<GpuImage>>() {
        for (id, v) in &a.extracted {
            updates.push((key("image", id), image_hash(v)));
        }
    }
    if let Some(a) = world.get_resource::<render_asset::ExtractedAssets<RenderMesh>>() {
        for (id, v) in &a.extracted {
            updates.push((key("mesh", id), hash(v)));
        }
    }
    if let Some(a) = world
        .get_resource::<erased_render_asset::ExtractedAssets<MeshMaterial3d<StandardMaterial>>>()
    {
        for (id, v) in &a.extracted {
            updates.push((key("material", id), hash(v)));
        }
    }
    if let Some(a)=world.get_resource::<erased_render_asset::ExtractedAssets<MeshMaterial3d<crate::ground::ShadowCatcher>>>(){for(id,v)in &a.extracted{updates.push((key("ground",id),hash(v)));}}
    world.resource_mut::<Receipts>().0.extend(updates);
}
struct Mark;
impl<P: graphics::Item> RenderCommand<P> for Mark {
    type Param = (SRes<Marks>, SRes<PipelineCache>);
    type ViewQuery = Read<ExtractedView>;
    type ItemQuery = ();
    fn render<'w>(
        item: &P,
        view: &'w ExtractedView,
        _: Option<()>,
        marks: SystemParamItem<'w, '_, Self::Param>,
        _: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let (marks, cache) = marks;
        let descriptor = cache
            .into_inner()
            .get_render_pipeline_descriptor(item.cached_pipeline());
        let mut record = graphics::item(item, view.retained_view_entity);
        record["shader_defs"] = json!(format!(
            "{:?}",
            descriptor.fragment.as_ref().map(|f| &f.shader_defs)
        ));
        record["view"] = json!(format!("{:?}", view.retained_view_entity.main_entity));
        marks.into_inner().0.lock().unwrap().push(record);
        RenderCommandResult::Success
    }
}
struct UiMark;
impl RenderCommand<TransparentUi> for UiMark {
    type Param = SRes<Marks>;
    type ViewQuery = Read<ExtractedView>;
    type ItemQuery = Read<UiBatch>;
    fn render<'w>(
        item: &TransparentUi,
        view: &'w ExtractedView,
        batch: Option<&'w UiBatch>,
        marks: SystemParamItem<'w, '_, Self::Param>,
        _: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        if let Some(batch) = batch {
            let mut record = graphics::item(item, view.retained_view_entity);
            record["phase"] = json!("ui");
            record["view"] = json!(format!("{:?}", view.retained_view_entity.main_entity));
            record["image"] = json!(format!("{:?}", batch.image));
            record["indices"] = json!(batch.range.len());
            marks.into_inner().0.lock().unwrap().push(record);
        }
        RenderCommandResult::Success
    }
}
fn replace<P, C, T>(world: &mut World)
where
    P: PhaseItem,
    C: RenderCommand<P> + Send + Sync + 'static,
    T: RenderCommand<P> + Send + Sync + 'static,
    P: graphics::Item,
    <(Attempt, C, T) as RenderCommand<P>>::Param: bevy::ecs::system::ReadOnlySystemParam,
{
    let state = RenderCommandState::<P, (Attempt, C, T)>::new(world);
    let functions = world.resource::<DrawFunctions<P>>();
    let mut functions = functions.write();
    let id = functions.id::<C>();
    functions.draw_functions[id.0 as usize] = Box::new(state);
}
fn install_draws(world: &mut World) {
    if world.contains_resource::<Installed>() {
        return;
    }
    replace::<Opaque3d, DrawMaterial, Mark>(world);
    replace::<AlphaMask3d, DrawMaterial, Mark>(world);
    replace::<Transparent3d, DrawMaterial, Mark>(world);
    replace::<Shadow, DrawPrepass, Mark>(world);
    replace::<Shadow, DrawDepthOnlyPrepass, Mark>(world);
    replace::<TransparentUi, DrawUi, UiMark>(world);
    world.insert_resource(Installed);
}
fn tone_before(view: ViewQuery<&ViewTarget>, tone: Res<Tone>) {
    tone.0.lock().unwrap().insert(
        "before".into(),
        format!("{:?}", view.into_inner().main_texture_view().id()),
    );
}
fn tone_after(view: ViewQuery<&ViewTarget>, tone: Res<Tone>) {
    tone.0.lock().unwrap().insert(
        "after".into(),
        format!("{:?}", view.into_inner().main_texture_view().id()),
    );
}
fn begin(world: &mut World) {
    world.resource::<Marks>().0.lock().unwrap().clear();
    world.resource::<Attempts>().0.lock().unwrap().clear();
    world.resource::<Tone>().0.lock().unwrap().clear();
    {
        let mut c = world.resource_mut::<Current>();
        c.iteration += 1;
        c.candidate = None;
    }
    let Some(active) = world.resource::<Current>().active.clone() else {
        return;
    };
    let req = &active.request;
    let status = world.resource::<Shared>().control.clone();
    if status.check_terminal().is_err() {
        return;
    }
    let device = world.resource::<RenderDevice>().wgpu_device().clone();
    *world.resource::<Shared>().device.lock().unwrap() = Some(device.clone());
    let _ = device.poll(wgpu::PollType::Poll);
    for p in world.resource::<PipelineCache>().pipelines() {
        if let CachedPipelineState::Err(e) = &p.state {
            match e {
                ShaderCacheError::ShaderNotLoaded(id) => {
                    if world
                        .resource::<Shared>()
                        .blocked_shader
                        .lock()
                        .unwrap()
                        .as_ref()
                        == Some(id)
                    {
                        world
                            .resource::<Shared>()
                            .shader_pending
                            .store(true, Ordering::SeqCst);
                    }
                }
                ShaderCacheError::ShaderImportNotYetAvailable => {}
                _ => {
                    status.fail(Failure::new("zoo_pipeline_failed", e));
                    return;
                }
            }
        }
    }
    let Some(gpu) = world
        .resource::<RenderAssets<GpuImage>>()
        .get(req.image.id())
    else {
        return;
    };
    let gpu_id = format!("{:?}", gpu.texture.id());
    let pinned = req.target.get_or_init(|| gpu_id.clone());
    if pinned != &gpu_id {
        status.fail(Failure::new(
            "zoo_target_mismatch",
            "same image handle received a new GPU allocation",
        ));
        return;
    }
    if gpu.texture.width() != 1440
        || gpu.texture.height() != 900
        || gpu.texture.format() != TextureFormat::Rgba8UnormSrgb
        || gpu.texture.sample_count() != 1
        || gpu.texture.dimension() != wgpu::TextureDimension::D2
        || gpu.texture.depth_or_array_layers() != 1
        || !gpu
            .texture
            .usage()
            .contains(TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC)
    {
        status.fail(Failure::new(
            "zoo_target_mismatch",
            "actual GPU descriptor changed",
        ));
        return;
    }
    if req.copied.load(Ordering::SeqCst) {
        return;
    }
    // Diagnostic setup is not a counted prepared capture; the real shader hold
    // must first be installed into Bevy's specialization/queue path.
    if !pipeline_gate::configured(world, &req.fault) {
        return;
    }
    let gpu_view = gpu.texture_view.id();
    let gpu_usages = gpu.texture.usage().bits();
    let Some(snapshot) = active.snapshot else {
        return;
    };
    let receipts = &world.resource::<Receipts>().0;
    if snapshot
        .expected
        .iter()
        .any(|(id, h)| receipts.get(id) != Some(h))
    {
        return;
    }
    let images = world.resource::<RenderAssets<GpuImage>>();
    let meshes = world.resource::<RenderAssets<RenderMesh>>();
    let materials = world.resource::<ErasedRenderAssets<PreparedMaterial>>();
    let mut assets = serde_json::Map::new();
    for id in &snapshot.images {
        let Some(image) = images.get(*id) else {
            return;
        };
        assets.insert(key("image",id),json!({"source":snapshot.expected.get(&key("image",id)),"gpu":format!("{:?}",image.texture.id())}));
    }
    for id in &snapshot.meshes {
        if meshes.get(*id).is_none() {
            return;
        }
        assets.insert(
            key("mesh", id),
            json!({"source":snapshot.expected.get(&key("mesh",id))}),
        );
    }
    for id in &snapshot.materials {
        let Some(m) = materials.get(*id) else {
            return;
        };
        assets.insert(key("material",id),json!({"source":snapshot.expected.get(&key("material",id)),"binding":format!("{:?}",m.binding)}));
    }
    for id in &snapshot.grounds {
        let Some(m) = materials.get(*id) else {
            return;
        };
        assets.insert(key("ground",id),json!({"source":snapshot.expected.get(&key("ground",id)),"binding":format!("{:?}",m.binding)}));
    }
    let render_instances = world.resource::<bevy::pbr::RenderMeshInstances>();
    let render_materials = world.resource::<bevy::pbr::RenderMaterialInstances>();
    for (entity, mesh, material, rows) in &snapshot.instances {
        let entity = bevy::render::sync_world::MainEntity::from(*entity);
        if render_instances.mesh_asset_id(entity) != Some(*mesh)
            || material.is_some_and(|m| {
                render_materials
                    .instances
                    .get(&entity)
                    .is_none_or(|r| r.asset_id != m)
            })
        {
            return;
        }
        let actual=match render_instances{
            bevy::pbr::RenderMeshInstances::CpuBuilding(items)=>items.get(&entity).map(|i|i.transforms.world_from_local.to_transpose()),
            bevy::pbr::RenderMeshInstances::GpuBuilding(_)=>render_instances.render_mesh_queue_data(entity).and_then(|q|world.get_resource::<bevy::render::batching::gpu_preprocessing::BatchedInstanceBuffers<bevy::pbr::MeshUniform,bevy::pbr::MeshInputUniform>>().and_then(|b|b.current_input_buffer.get(q.current_uniform_index.0))).map(|u|u.world_from_local),
        };
        if actual.as_ref() != Some(rows) {
            return;
        }
        assets.insert(format!("instance:{entity:?}"),json!({"mesh":format!("{mesh:?}"),"material":format!("{material:?}"),"uploaded_rows":rows.map(|v|v.to_array())}));
    }
    if matches!(
        render_instances,
        bevy::pbr::RenderMeshInstances::GpuBuilding(_)
    ) {
        let p = world.resource::<bevy::pbr::PreprocessPipelines>();
        let ids = [
            p.direct_preprocess.pipeline_id,
            p.gpu_frustum_culling_preprocess.pipeline_id,
            p.early_gpu_occlusion_culling_preprocess.pipeline_id,
            p.late_gpu_occlusion_culling_preprocess.pipeline_id,
            p.gpu_frustum_culling_build_indexed_indirect_params
                .pipeline_id,
            p.gpu_frustum_culling_build_non_indexed_indirect_params
                .pipeline_id,
            p.early_phase.reset_indirect_batch_sets.pipeline_id,
            p.early_phase
                .gpu_occlusion_culling_build_indexed_indirect_params
                .pipeline_id,
            p.early_phase
                .gpu_occlusion_culling_build_non_indexed_indirect_params
                .pipeline_id,
            p.late_phase.reset_indirect_batch_sets.pipeline_id,
            p.late_phase
                .gpu_occlusion_culling_build_indexed_indirect_params
                .pipeline_id,
            p.late_phase
                .gpu_occlusion_culling_build_non_indexed_indirect_params
                .pipeline_id,
            p.main_phase.reset_indirect_batch_sets.pipeline_id,
            p.main_phase
                .gpu_occlusion_culling_build_indexed_indirect_params
                .pipeline_id,
            p.main_phase
                .gpu_occlusion_culling_build_non_indexed_indirect_params
                .pipeline_id,
            p.bin_unpacking.pipeline_id,
            p.uniform_allocation.local_scan.pipeline_id_local_scan,
            p.uniform_allocation.global_scan.pipeline_id_global_scan,
            p.uniform_allocation.fan.pipeline_id_fan,
        ];
        if ids.iter().any(|id| {
            id.is_none_or(|id| {
                world
                    .resource::<PipelineCache>()
                    .get_compute_pipeline(id)
                    .is_none()
            })
        }) {
            return;
        }
        assets.insert(
            "gpu_preprocess_pipeline_ids".into(),
            json!(ids.map(|id| format!("{id:?}"))),
        );
    }
    let mut camera_values = Vec::new();
    let mut q = world.query::<(
        &ExtractedCamera,
        &ExtractedView,
        &ViewTarget,
        Option<&ResolvedCompositingSpace>,
    )>();
    for (camera, view, target, space) in q.iter(world) {
        if !matches!(&camera.target,Some(bevy::camera::NormalizedRenderTarget::Image(t)) if t.handle==req.image)
        {
            continue;
        }
        let Some((_, expected)) = snapshot.cameras.iter().find(|(id, _)| {
            bevy::render::sync_world::MainEntity::from(*id) == view.retained_view_entity.main_entity
        }) else {
            status.fail(Failure::new(
                "zoo_camera_mismatch",
                "foreign camera wrote capture target",
            ));
            return;
        };
        let rect = [
            view.viewport.x,
            view.viewport.y,
            view.viewport.z,
            view.viewport.w,
        ];
        if expected["order"] != json!(camera.order)
            || expected["viewport"] != json!(rect)
            || expected["projection"] != json!(view.clip_from_view.to_cols_array())
            || expected["transform"] != json!(view.world_from_view.to_matrix().to_cols_array())
            || target.out_texture().map(|v| v.id()) != Some(gpu_view)
        {
            status.fail(Failure::new(
                "zoo_camera_mismatch",
                "extracted camera/viewport/matrices/target differ from requested snapshot",
            ));
            return;
        }
        // Read-only exact descriptor lookup, not a cache-total or speculative specialization.
        let blend = match camera.output_mode {
            bevy::camera::CameraOutputMode::Write { blend_state, .. } => {
                blend_state.or_else(|| {
                    (camera.sorted_camera_index_for_target > 0)
                        .then_some(BlendState::ALPHA_BLENDING)
                })
            }
            _ => {
                status.fail(Failure::new(
                    "zoo_camera_mismatch",
                    "camera skipped final target write",
                ));
                return;
            }
        };
        let Some(format) = target.out_texture_view_format() else {
            return;
        };
        let descriptor = world
            .resource::<BlitPipeline>()
            .specialize(BlitPipelineKey {
                target_format: format,
                blend_state: blend,
                samples: 1,
                source_space: ResolvedCompositingSpace::space(space),
            });
        let matching=world.resource::<PipelineCache>().pipelines().filter(|p|matches!(&p.descriptor,PipelineDescriptor::RenderPipelineDescriptor(d) if **d==descriptor)).collect::<Vec<_>>();
        if matching.len() != 1 || !matches!(matching[0].state, CachedPipelineState::Ok(_)) {
            return;
        }
        let mut value = expected.clone();
        value["hdr"] = json!(camera.hdr);
        camera_values.push(value);
    }
    camera_values.sort_by_key(|v| v["order"].as_i64());
    if camera_values.len() != 2 || camera_values[0]["order"] != 3 || camera_values[1]["order"] != 4
    {
        return;
    }
    let token = Token {
        run: req.run.clone(),
        world: req.world.clone(),
        generation: req.generation,
        shot: req.shot.clone(),
        capture_entity: format!("{:?}", req.entity),
        target_asset: format!("{:?}", req.image.id()),
        target_gpu: gpu_id,
        target_descriptor: json!({"width":1440,"height":900,"dimension":"d2","format":"rgba8_unorm_srgb","sample_count":1,"scale":1,"usages":gpu_usages}),
        scene: snapshot.scene,
        cameras: json!(camera_values),
        prepared_assets: json!(assets),
        origin_microseconds: req.origin_ns / 1000,
        deadline_seconds: 30,
    };
    world.resource_mut::<Current>().candidate = Some(token);
}
fn stop_rendering(world: &mut World) {
    if world.resource::<Shared>().control.check_terminal().is_err() {
        world
            .resource_mut::<bevy::render::camera::SortedCameras>()
            .0
            .clear();
    }
}
fn copy(world: &mut World) {
    let shared = world.resource::<Shared>().clone();
    if shared.control.check_terminal().is_err() {
        return;
    }
    let active = world.resource::<Current>().active.clone();
    let Some(active) = active else {
        return;
    };
    let req = &active.request;
    let Some(mut token) = world.resource::<Current>().candidate.clone() else {
        world.resource_mut::<Current>().stable = 0;
        return;
    };
    let marks = world.resource::<Marks>().0.lock().unwrap().clone();
    let attempts = world.resource::<Attempts>().0.lock().unwrap().clone();
    let successes = marks.iter().map(graphics::canonical).collect::<Vec<_>>();
    let graphics = graphics::collect(world);
    if !graphics::complete(&graphics, &attempts, &successes) {
        world.resource_mut::<Current>().stable = 0;
        if world.resource::<Current>().iteration <= 12 {
            clock::trace(
                "graphics_pending",
                json!({"pending":graphics.pending,"recipe":graphics.value,"attempts":attempts,"successes":successes}),
            );
        }
        return;
    }
    token.prepared_assets["graphics_recipe"] = graphics.value.clone();
    if req.bound.get().is_some_and(|b| b != &token) {
        shared.control.fail(Failure::new(
            "zoo_frame_changed",
            "bound physical shot or complete graphics recipe changed",
        ));
        return;
    }
    let graphics_proof = json!({"iteration":world.resource::<Current>().iteration,"recipe":graphics.value,"attempts":attempts,"successes":successes});
    let previous_graphics = world.resource::<Current>().last_graphics.clone();
    let tone = world.resource::<Tone>().0.lock().unwrap().clone();
    let Some(snap) = &active.snapshot else {
        return;
    };
    let ground = format!(
        "{:?}",
        bevy::render::sync_world::MainEntity::from(snap.ground_entity)
    );
    let opaque = marks.iter().any(|v| {
        v["phase"]
            .as_str()
            .is_some_and(|s| s.ends_with("::Opaque3d"))
    });
    let shadow = marks
        .iter()
        .any(|v| v["phase"].as_str().is_some_and(|s| s.ends_with("::Shadow")));
    let ground_draw = marks.iter().any(|v| {
        v["entity"] == ground
            && v["phase"]
                .as_str()
                .is_some_and(|s| s.ends_with("::Transparent3d"))
    });
    let glyphs = snap.glyphs.iter().all(|(id, n)| {
        marks
            .iter()
            .filter(|v| v["phase"] == "ui" && v["image"] == *id)
            .map(|v| v["indices"].as_u64().unwrap_or(0))
            .sum::<u64>()
            >= (*n as u64) * 6
    });
    let hdr = token.cameras[0]["hdr"] == true;
    let toned = if hdr {
        tone.contains_key("before") && tone.get("before") != tone.get("after")
    } else {
        marks.iter().any(|v| {
            v["phase"]
                .as_str()
                .is_some_and(|s| s.ends_with("::Opaque3d"))
                && v["shader_defs"].as_str().is_some_and(|s| {
                    s.contains("TONEMAP_IN_SHADER") && s.contains("TONEMAP_METHOD_ACES_FITTED")
                })
        })
    };
    if !opaque || !shadow || !ground_draw || !glyphs || !toned {
        world.resource_mut::<Current>().stable = 0;
        return;
    }
    let iteration = world.resource::<Current>().iteration;
    {
        let mut current = world.resource_mut::<Current>();
        let same = current.last.as_ref() == Some(&token) && current.last_frame + 1 == iteration;
        current.stable = if same { current.stable + 1 } else { 1 };
        current.last = Some(token.clone());
        current.last_frame = iteration;
        current.last_graphics = Some(graphics_proof.clone());
    }
    clock::trace(
        "frame_prepared",
        json!({"iteration":iteration,"generation":req.generation,"ns":clock::now()}),
    );
    req.bound.get_or_init(|| token.clone());
    req.first_prepared.store(true, Ordering::SeqCst);
    if world.resource::<Current>().stable < 2 {
        return;
    }
    if req.copied.swap(true, Ordering::SeqCst) {
        return;
    }
    let result = read(world, req, &token);
    match result {
        Ok(pixels) => {
            let proof = json!({"prepared_iterations":[iteration-1,iteration],"graphics_iterations":[previous_graphics,graphics_proof],"consecutive":true,"original_draw_tails":marks,"tonemapping_write":tone,"copy_after_all_views_and_submit":true,"gpu_completed":true,"mapped_scope_ended":true,"unmapped":true});
            let _ = shared.sender.send(Delivery {
                token,
                pixels,
                proof,
            });
        }
        Err(e) => shared.control.fail(e),
    }
}
fn read(world: &World, req: &Request, token: &Token) -> Result<Pixels, Failure> {
    let shared = world.resource::<Shared>();
    let device = world.resource::<RenderDevice>().wgpu_device().clone();
    shared.maps.fetch_add(1, Ordering::SeqCst);
    struct Scope(Arc<AtomicUsize>);
    impl Drop for Scope {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let _scope = Scope(shared.maps.clone());
    shared.control.check_terminal()?;
    let deadline = Deadline::at(req.origin);
    let remaining = deadline.remaining(Instant::now())?;
    let images = world.resource::<RenderAssets<GpuImage>>();
    let image = images
        .get(req.image.id())
        .ok_or_else(|| Failure::new("zoo_target_mismatch", "readback target missing"))?;
    if format!("{:?}", image.texture.id()) != token.target_gpu {
        return Err(Failure::new(
            "zoo_target_mismatch",
            "copy GPU allocation changed",
        ));
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zoo-owned-readback"),
        size: 5888 * 900,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    struct Mapping {
        buffer: wgpu::Buffer,
        device: wgpu::Device,
    }
    impl Drop for Mapping {
        fn drop(&mut self) {
            self.buffer.unmap();
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
    }
    let mapping = Mapping {
        buffer: buffer.clone(),
        device: device.clone(),
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("zoo-final-image-copy"),
    });
    encoder.copy_texture_to_buffer(
        image.texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(5888),
                rows_per_image: Some(900),
            },
        },
        wgpu::Extent3d {
            width: 1440,
            height: 900,
            depth_or_array_layers: 1,
        },
    );
    let submission = world.resource::<RenderQueue>().submit([encoder.finish()]);
    let done = Arc::new(OnceLock::new());
    let callback = done.clone();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = callback.set(r.map_err(|e| e.to_string()));
    });
    if req.fault == "render-panic" {
        panic!("intentional own unwind with an actual pending map");
    }
    if req.fault == "device-map" {
        device.destroy();
        shared.control.fail(Failure::new(
            "zoo_device_lost",
            "own device destroyed during actual map",
        ));
    }
    if req.fault == "cancel-readback" {
        shared.control.fail(Failure::new(
            "zoo_cancelled",
            "own terminal during actual map",
        ));
    }
    let polled = device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(remaining),
    });
    let result = (|| {
        polled.map_err(|e| Failure::new("zoo_map_failed", e))?;
        done.get()
            .ok_or_else(|| Failure::new("zoo_map_failed", "map callback not delivered"))?
            .as_ref()
            .map_err(|e| Failure::new("zoo_map_failed", e))?;
        shared.control.check_terminal()?;
        deadline.check(Instant::now())?;
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| Failure::new("zoo_map_failed", e))?;
        let rgba = mapped.to_vec();
        drop(mapped);
        Ok(Pixels {
            width: 1440,
            height: 900,
            padded_row_bytes: 5888,
            rgba,
        })
    })();
    drop(mapping);
    result
}
fn render_error(
    error: &bevy::render::error_handler::RenderError,
    main: &mut World,
    _: &mut World,
) -> bevy::render::error_handler::RenderErrorPolicy {
    let code = match error.ty {
        bevy::render::error_handler::ErrorType::DeviceLost => "zoo_device_lost",
        bevy::render::error_handler::ErrorType::Validation => "zoo_render_validation",
        _ => "zoo_render_failed",
    };
    main.resource::<Shared>()
        .control
        .fail(Failure::new(code, &error.description));
    bevy::render::error_handler::RenderErrorPolicy::StopRendering
}
pub(super) fn install(app: &mut App, shared: Shared) {
    app.insert_resource(shared.clone()).insert_resource(
        bevy::render::error_handler::RenderErrorHandler(render_error),
    );
    app.sub_app_mut(RenderApp)
        .insert_resource(shared)
        .init_resource::<Current>()
        .init_resource::<Receipts>()
        .init_resource::<Marks>()
        .init_resource::<Attempts>()
        .init_resource::<Tone>()
        .add_systems(ExtractSchedule, extract)
        .add_systems(
            Render,
            collect
                .in_set(RenderSystems::PrepareAssets)
                .before(render_asset::prepare_assets::<GpuImage>)
                .before(render_asset::prepare_assets::<RenderMesh>)
                .before(
                    erased_render_asset::prepare_erased_assets::<MeshMaterial3d<StandardMaterial>>,
                )
                .before(
                    erased_render_asset::prepare_erased_assets::<
                        MeshMaterial3d<crate::ground::ShadowCatcher>,
                    >,
                ),
        )
        .add_systems(
            RenderGraph,
            (install_draws, begin, stop_rendering)
                .chain()
                .before(RenderGraphSystems::Begin),
        )
        .add_systems(Core3d, tone_before.before(tonemapping))
        .add_systems(
            Core3d,
            tone_after
                .after(tonemapping)
                .before(bevy::core_pipeline::upscaling::upscaling),
        )
        .add_systems(
            RenderGraph,
            copy.after(RenderGraphSystems::Submit)
                .before(RenderGraphSystems::Finish),
        );
    pipeline_gate::install(app);
}
