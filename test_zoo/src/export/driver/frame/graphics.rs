//! Complete current-view specialization/queue/batch recipe, not a cache population test.
use super::*;
use bevy::pbr::Transmissive3d;
use bevy::{
    camera::visibility::RenderLayers,
    core_pipeline::{core_3d::Opaque3dBatchSetKey, prepass::OpaqueNoLightmap3dBatchSetKey},
    material::RenderPhaseType,
    pbr::{
        LightEntity, PendingMeshMaterialQueues, PendingShadowQueues, RenderMeshInstanceFlags,
        ShadowBatchSetKey, SpecializedMaterialPipelineCache,
        SpecializedShadowMaterialPipelineCache,
    },
    render::{
        mesh::allocator::MeshAllocator,
        sync_world::MainEntity,
        view::{
            RetainedViewEntity,
            visibility::{RenderShadowMapVisibleEntities, RenderVisibleEntities},
        },
    },
};
use std::hash::{Hash, Hasher};
struct HashBytes(Sha256);
impl Hasher for HashBytes {
    fn finish(&self) -> u64 {
        let bytes = self.0.clone().finalize();
        u64::from_le_bytes(bytes[..8].try_into().expect("SHA256 prefix"))
    }
    fn write(&mut self, b: &[u8]) {
        self.0.update(b);
    }
}
fn fingerprint(v: &impl Hash) -> String {
    let mut h = HashBytes(Sha256::new());
    v.hash(&mut h);
    format!("{:x}", h.0.finalize())
}
pub(super) trait Item: PhaseItem + CachedRenderPipelinePhaseItem {
    fn batch(&self) -> String;
}
macro_rules! binned{($($t:ty),*)=>{$(impl Item for $t{fn batch(&self)->String{fingerprint(&self.batch_set_key)}})*};}
binned!(Opaque3d, AlphaMask3d, Shadow);
macro_rules! sorted{($($t:ty),*)=>{$(impl Item for $t{fn batch(&self)->String{fingerprint(&(self.main_entity(),self.cached_pipeline(),self.draw_function()))}})*};}
sorted!(Transparent3d, Transmissive3d, TransparentUi);
pub(super) fn item<P: Item>(p: &P, view: RetainedViewEntity) -> Value {
    json!({"phase":std::any::type_name::<P>(),"view_key":format!("{view:?}"),"batch_key":p.batch(),"pipeline":format!("{:?}",p.cached_pipeline()),"draw_function":format!("{:?}",p.draw_function()),"entity":format!("{:?}",p.main_entity()),"render_entity":format!("{:?}",p.entity()),"batch_range":[p.batch_range().start,p.batch_range().end],"extra_index":format!("{:?}",p.extra_index())})
}
fn phase<P>() -> &'static str {
    std::any::type_name::<P>()
}
fn locator(view: &str, phase: &str, batch: &str) -> String {
    format!("{view}|{phase}|{batch}")
}
pub(super) struct Recipe {
    pub value: Value,
    pub pending: Vec<String>,
    batches: BTreeMap<String, Value>,
    sorted: Vec<Value>,
    ids: Vec<CachedRenderPipelineId>,
}
impl Recipe {
    fn new() -> Self {
        Self {
            value: json!({}),
            pending: vec![],
            batches: BTreeMap::new(),
            sorted: vec![],
            ids: vec![],
        }
    }
    fn batch(
        &mut self,
        view: &str,
        phase: &str,
        key: String,
        pipeline: CachedRenderPipelineId,
        draw: DrawFunctionId,
        count: usize,
    ) {
        self.ids.push(pipeline);
        let loc = locator(view, phase, &key);
        let v=self.batches.entry(loc).or_insert_with(||json!({"view_key":view,"phase":phase,"batch_key":key,"pipeline":format!("{pipeline:?}"),"draw_function":format!("{draw:?}"),"dispatches":0}));
        v["dispatches"] = json!(v["dispatches"].as_u64().unwrap() + count as u64);
    }
}
trait Batch: PhaseItemBatchSetKey {
    fn pipeline(&self) -> CachedRenderPipelineId;
    fn draw(&self) -> DrawFunctionId;
}
macro_rules! keys{($($t:ty),*)=>{$(impl Batch for $t{fn pipeline(&self)->CachedRenderPipelineId{self.pipeline}fn draw(&self)->DrawFunctionId{self.draw_function}})*};}
keys!(
    Opaque3dBatchSetKey,
    OpaqueNoLightmap3dBatchSetKey,
    ShadowBatchSetKey
);
fn bins<P>(world: &World, r: &mut Recipe, view: RetainedViewEntity)
where
    P: BinnedPhaseItem,
    P::BatchSetKey: Batch,
{
    let name = phase::<P>();
    let vs = format!("{view:?}");
    let Some(p) = world
        .get_resource::<ViewBinnedRenderPhases<P>>()
        .and_then(|p| p.get(&view))
    else {
        return;
    };
    for k in p.multidrawable_meshes.keys() {
        r.batch(&vs, name, fingerprint(k), k.pipeline(), k.draw(), 1);
    }
    for (k, _) in p.batchable_meshes.keys() {
        r.batch(&vs, name, fingerprint(k), k.pipeline(), k.draw(), 1);
    }
    for ((k, _), v) in &p.unbatchable_meshes {
        r.batch(
            &vs,
            name,
            fingerprint(k),
            k.pipeline(),
            k.draw(),
            v.entities.len(),
        );
    }
    for ((k, _), v) in &p.non_mesh_items {
        r.batch(
            &vs,
            name,
            fingerprint(k),
            k.pipeline(),
            k.draw(),
            v.entities.len(),
        );
    }
}
fn sorted<P: Item + SortedPhaseItem>(world: &World, r: &mut Recipe, view: RetainedViewEntity) {
    let Some(p) = world
        .get_resource::<ViewSortedRenderPhases<P>>()
        .and_then(|p| p.get(&view))
    else {
        return;
    };
    for p in p.items.values().filter(|p| !p.batch_range().is_empty()) {
        r.ids.push(p.cached_pipeline());
        r.sorted.push(item(p, view));
    }
}
fn pipeline(
    world: &World,
    r: &mut Recipe,
    id: CachedRenderPipelineId,
    descriptors: &mut BTreeMap<String, Value>,
) {
    let cache = world.resource::<PipelineCache>();
    let label = format!("{id:?}");
    // A newly specialized ID may still be in the actual queue, before descriptor insertion.
    if id.id() >= cache.pipelines().count() {
        r.pending.push(format!("unflushed:{id:?}"));
        return;
    }
    if cache.get_render_pipeline(id).is_none() {
        r.pending.push(format!(
            "pipeline:{id:?}:{:?}",
            cache.get_render_pipeline_state(id)
        ));
    }
    let d = cache.get_render_pipeline_descriptor(id);
    descriptors.insert(label,json!({"gpu_pipeline":cache.get_render_pipeline(id).map(|p|format!("{:?}",p.id())),"descriptor":hash(d),"vertex_shader":format!("{:?}",d.vertex.shader.id()),"vertex_defs":format!("{:?}",d.vertex.shader_defs),"fragment_shader":d.fragment.as_ref().map(|f|format!("{:?}",f.shader.id())),"fragment_defs":d.fragment.as_ref().map(|f|format!("{:?}",f.shader_defs))}));
}
fn visible(
    world: &World,
    r: &mut Recipe,
    view: RetainedViewEntity,
    entities: Vec<MainEntity>,
    shadow: Option<&RenderLayers>,
    members: &mut Vec<Value>,
    descriptors: &mut BTreeMap<String, Value>,
) {
    let meshes = world.resource::<bevy::pbr::RenderMeshInstances>();
    let mats = world.resource::<bevy::pbr::RenderMaterialInstances>();
    let prepared = world.resource::<ErasedRenderAssets<PreparedMaterial>>();
    let allocator = world.resource::<MeshAllocator>();
    let vs = format!("{view:?}");
    for entity in entities {
        let Some(q) = meshes.render_mesh_queue_data(entity) else {
            r.pending.push(format!("mesh:{entity:?}"));
            continue;
        };
        let Some(m) = mats
            .instances
            .get(&entity)
            .and_then(|m| prepared.get(m.asset_id))
        else {
            r.pending.push(format!("material:{entity:?}"));
            continue;
        };
        if let Some(layers) = shadow
            && (!m.properties.shadows_enabled
                || !q.flags().contains(RenderMeshInstanceFlags::SHADOW_CASTER)
                || !layers.intersects(q.render_layers.as_ref().unwrap_or_default()))
        {
            continue;
        }
        let id = if shadow.is_some() {
            world
                .resource::<SpecializedShadowMaterialPipelineCache>()
                .get(&view)
                .and_then(|v| v.get(&entity))
                .map(|v| v.0)
        } else {
            world
                .resource::<SpecializedMaterialPipelineCache>()
                .get(&view)
                .and_then(|v| v.get(&entity))
                .copied()
        };
        let Some(id) = id else {
            r.pending.push(format!("specialization:{vs}:{entity:?}"));
            continue;
        };
        pipeline(world, r, id, descriptors);
        let Some(slabs) = allocator.mesh_slabs(&q.mesh_asset_id()) else {
            r.pending.push(format!("mesh_slabs:{entity:?}"));
            continue;
        };
        let (ph, batch): (&'static str, Option<String>) = if shadow.is_some() {
            let (_, draw, depth_only) = world
                .resource::<SpecializedShadowMaterialPipelineCache>()
                .get(&view)
                .unwrap()[&entity];
            (
                phase::<Shadow>(),
                Some(fingerprint(&ShadowBatchSetKey {
                    pipeline: id,
                    draw_function: draw,
                    material_bind_group_index: if depth_only {
                        None
                    } else {
                        Some(m.binding.group.0)
                    },
                    slabs,
                })),
            )
        } else {
            // Original Zoo cameras do not enable ScreenSpaceTransmission; mirror that queue route.
            let ty = match m.properties.alpha_mode {
                AlphaMode::Blend
                | AlphaMode::Premultiplied
                | AlphaMode::Add
                | AlphaMode::Multiply => RenderPhaseType::Transparent,
                _ => RenderPhaseType::Opaque,
            };
            if matches!(m.properties.alpha_mode, AlphaMode::Mask(_)) {
                let Some(draw) = m
                    .properties
                    .get_draw_function(bevy::pbr::MainPassAlphaMaskDrawFunction)
                else {
                    r.pending.push("alpha draw function".into());
                    continue;
                };
                (
                    phase::<AlphaMask3d>(),
                    Some(fingerprint(&OpaqueNoLightmap3dBatchSetKey {
                        pipeline: id,
                        draw_function: draw,
                        material_bind_group_index: Some(m.binding.group.0),
                        slabs,
                    })),
                )
            } else if matches!(ty, RenderPhaseType::Opaque) {
                let Some(draw) = m
                    .properties
                    .get_draw_function(bevy::pbr::MainPassOpaqueDrawFunction)
                else {
                    r.pending.push("opaque draw function".into());
                    continue;
                };
                (
                    phase::<Opaque3d>(),
                    Some(fingerprint(&Opaque3dBatchSetKey {
                        pipeline: id,
                        draw_function: draw,
                        material_bind_group_index: Some(m.binding.group.0),
                        slabs,
                        lightmap_slab: q.shared.lightmap_slab_index().map(|n| *n),
                    })),
                )
            } else {
                (phase::<Transparent3d>(), None)
            }
        };
        if let Some(batch) = &batch {
            if !r.batches.contains_key(&locator(&vs, ph, batch)) {
                r.pending
                    .push(format!("unqueued:{vs}:{entity:?}:{ph}:{batch}"));
            }
        } else {
            let queued = world
                .resource::<ViewSortedRenderPhases<Transparent3d>>()
                .get(&view)
                .is_some_and(|p| p.items.keys().any(|(_, e)| *e == entity));
            if !queued {
                r.pending.push(format!("unqueued_sorted:{vs}:{entity:?}"));
            }
        }
        members.push(json!({"view_key":vs,"phase":ph,"entity":format!("{entity:?}"),"mesh":format!("{:?}",q.mesh_asset_id()),"pipeline":format!("{id:?}"),"batch_key":batch}));
    }
}
pub(super) fn collect(world: &mut World) -> Recipe {
    let mut r = Recipe::new();
    let mut views = Vec::new();
    let mut members = Vec::new();
    let mut descriptors = BTreeMap::new();
    let mut query = world.query::<(
        &ExtractedView,
        &ExtractedCamera,
        Option<&RenderVisibleEntities>,
    )>();
    let mains = query
        .iter(world)
        .filter(|(_, c, _)| c.order == 3 || c.order == 4)
        .map(|(v, c, e)| {
            (
                v.retained_view_entity,
                c.order,
                e.and_then(|e| e.get::<Mesh3d>())
                    .map(|e| e.iter_visible().map(|(_, e)| *e).collect::<Vec<_>>())
                    .unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    let main_ids = mains
        .iter()
        .map(|(v, _, _)| v.main_entity)
        .collect::<Vec<_>>();
    for (view, order, entities) in mains {
        views.push(json!({"view_key":format!("{view:?}"),"order":order,"kind":if order==3{"pbr"}else{"ui"},"phases":if order==3{vec![phase::<Opaque3d>(),phase::<AlphaMask3d>(),phase::<Transparent3d>(),phase::<Transmissive3d>()]}else{vec![phase::<TransparentUi>()]}}));
        bins::<Opaque3d>(world, &mut r, view);
        bins::<AlphaMask3d>(world, &mut r, view);
        sorted::<Transparent3d>(world, &mut r, view);
        sorted::<Transmissive3d>(world, &mut r, view);
        sorted::<TransparentUi>(world, &mut r, view);
        if order == 3 {
            if let Some(p) = world.resource::<PendingMeshMaterialQueues>().get(&view) {
                for (_, e) in &p.current_frame {
                    r.pending.push(format!("queue:{view:?}:{e:?}"));
                }
            }
            visible(
                world,
                &mut r,
                view,
                entities,
                None,
                &mut members,
                &mut descriptors,
            );
        }
    }
    let mut ui_views = world.query::<(&ExtractedView, &bevy::ui_render::UiViewTarget)>();
    let ui = ui_views
        .iter(world)
        .filter_map(|(v, t)| {
            world
                .get::<ExtractedCamera>(t.0)
                .filter(|c| [3, 4].contains(&c.order))
                .map(|c| (v.retained_view_entity, c.order))
        })
        .collect::<Vec<_>>();
    for (view, order) in ui {
        views.push(json!({"view_key":format!("{view:?}"),"kind":"ui_subview","parent_order":order,"phases":[phase::<TransparentUi>()]}));
        sorted::<TransparentUi>(world, &mut r, view);
    }
    let mut lights = world.query::<(&ExtractedView, &LightEntity, &RenderLayers)>();
    let shadows = lights
        .iter(world)
        .filter(|(v, _, _)| {
            v.retained_view_entity
                .auxiliary_entity
                .is_none_or(|e| main_ids.contains(&e))
        })
        .map(|(v, l, layers)| {
            let (mut key, light) = (
                v.retained_view_entity,
                match l {
                    LightEntity::Directional { light_entity, .. }
                    | LightEntity::Point { light_entity, .. }
                    | LightEntity::Spot { light_entity } => *light_entity,
                },
            );
            match l {
                LightEntity::Point { face_index, .. } => {
                    key.auxiliary_entity = None;
                    key.subview_index = *face_index as u32;
                }
                LightEntity::Spot { .. } => {
                    key.auxiliary_entity = None;
                    key.subview_index = 0;
                }
                _ => {}
            }
            let entities = world
                .get::<RenderShadowMapVisibleEntities>(light)
                .and_then(|v| v.subviews.get(&key))
                .and_then(|v| v.1.get::<Mesh3d>())
                .map(|e| e.iter_visible().map(|(_, e)| *e).collect::<Vec<_>>());
            (v.retained_view_entity, layers.clone(), entities)
        })
        .collect::<Vec<_>>();
    for (view, layers, entities) in shadows {
        views.push(
            json!({"view_key":format!("{view:?}"),"kind":"shadow","phases":[phase::<Shadow>()]}),
        );
        bins::<Shadow>(world, &mut r, view);
        if let Some(p) = world.resource::<PendingShadowQueues>().get(&view) {
            for (_, e) in &p.current_frame {
                r.pending.push(format!("shadow_queue:{view:?}:{e:?}"));
            }
        }
        if let Some(entities) = entities {
            visible(
                world,
                &mut r,
                view,
                entities,
                Some(&layers),
                &mut members,
                &mut descriptors,
            );
        } else {
            r.pending.push(format!("shadow_visibility:{view:?}"));
        }
    }
    // All queued pipelines too, not only pipelines for individual visible source meshes.
    let batch_ids = r
        .batches
        .values()
        .map(|v| v["pipeline"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    for id in batch_ids {
        if !descriptors.contains_key(&id) {
            r.pending.push(format!("batch_without_specialization:{id}"));
        }
    }
    for id in r.ids.clone() {
        pipeline(world, &mut r, id, &mut descriptors);
    }
    views.sort_by_key(|v| v.to_string());
    members.sort_by_key(|v| v.to_string());
    r.sorted.sort_by_key(|v| v.to_string());
    r.pending.sort();
    r.pending.dedup();
    // UI extraction recycles render-only batch entities each frame. Their exact
    // identities remain in the invocation proof; version the stable source entity,
    // complete batch range/pipeline/view recipe, not that transient storage slot.
    let semantic_sorted = r
        .sorted
        .iter()
        .cloned()
        .map(|mut v| {
            v.as_object_mut().unwrap().remove("render_entity");
            v
        })
        .collect::<Vec<_>>();
    r.value = json!({"views":views,"visible_members":members,"batches":r.batches.values().collect::<Vec<_>>(),"sorted_dispatches":semantic_sorted,"pipelines":descriptors});
    r
}
pub(super) fn canonical(mark: &Value) -> Value {
    let mut v = serde_json::Map::new();
    for k in [
        "phase",
        "view_key",
        "batch_key",
        "pipeline",
        "draw_function",
        "entity",
        "render_entity",
        "batch_range",
        "extra_index",
    ] {
        v.insert(k.into(), mark[k].clone());
    }
    if v["phase"] == "ui" {
        v.insert("phase".into(), json!(phase::<TransparentUi>()));
    }
    Value::Object(v)
}
pub(super) fn complete(r: &Recipe, attempts: &[Value], successes: &[Value]) -> bool {
    if !r.pending.is_empty() {
        return false;
    }
    for b in r.batches.values() {
        let matches = |a: &&Value| {
            a["view_key"] == b["view_key"]
                && a["phase"] == b["phase"]
                && a["batch_key"] == b["batch_key"]
                && a["pipeline"] == b["pipeline"]
                && a["draw_function"] == b["draw_function"]
        };
        if attempts.iter().filter(matches).count() != b["dispatches"].as_u64().unwrap() as usize {
            return false;
        }
    }
    for s in &r.sorted {
        if !attempts.iter().any(|a| a == s) {
            return false;
        }
    }
    for a in attempts {
        if !r.sorted.contains(a)
            && !r.batches.values().any(|b| {
                a["view_key"] == b["view_key"]
                    && a["phase"] == b["phase"]
                    && a["batch_key"] == b["batch_key"]
                    && a["pipeline"] == b["pipeline"]
                    && a["draw_function"] == b["draw_function"]
            })
        {
            return false;
        }
    }
    // Exact invocation multiset, including multiplicity: Skip lacks its original tail.
    let mut a = attempts.iter().map(Value::to_string).collect::<Vec<_>>();
    let mut s = successes.iter().map(Value::to_string).collect::<Vec<_>>();
    a.sort();
    s.sort();
    a == s
}
