//! Explicit real-asset witnesses. Mutations run only in requested Update;
//! independent application/ExtractSchedule cursors observe the real streams.
use bevy::{
    asset::{Asset, AssetEvent, UntypedAssetId},
    gizmos::{GizmoAsset, GizmoHandles, GizmoMeshSystems},
    mesh::VertexAttributeValues,
    prelude::*,
    render::{Extract, ExtractSchedule, MainWorld, RenderApp, storage::ShaderBuffer},
    shader::{Shader, Source},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const TARGET: &str = "meshes/environment/courtyard.gltf#Material1";

#[derive(Clone, Default, Reflect, PartialEq)]
struct Reader {
    total: u64,
    added: u64,
    modified: u64,
    removed: u64,
    last_ids: Vec<String>,
}
#[derive(Clone, Default, Reflect, PartialEq)]
struct Stream {
    name: String,
    assets: usize,
    registered: bool,
    app: Reader,
    render: Reader,
}
#[derive(Resource, Default, Reflect, PartialEq)]
#[reflect(Resource, no_auto_register)]
struct Snapshot {
    kind: String,
    streams: Vec<Stream>,
    target_path: String,
    target_runtime_path: String,
    target_id: String,
    target_entity_references: usize,
    live_gizmo_vertices: usize,
    generation: u64,
    remaining: u64,
    app_version: u64,
    render_version: u64,
    app_target_events: Vec<String>,
    render_target_events: Vec<String>,
    dropped_generation: u64,
}
#[derive(Default)]
struct State {
    kind: String,
    streams: BTreeMap<String, Stream>,
    target: Option<Handle<StandardMaterial>>,
    mesh: Option<Handle<Mesh>>,
    image: Option<Handle<Image>>,
    shader: Option<Handle<Shader>>,
    gizmo: Option<Handle<GizmoAsset>>,
    original_shader: Option<Shader>,
    original_positions: Vec<[f32; 3]>,
    generation: u64,
    remaining: u64,
    last_operation: u64,
    drop_stream: bool,
    dropped_generation: u64,
    app_version: u64,
    render_version: u64,
    app_target_events: Vec<String>,
    render_target_events: Vec<String>,
}
#[derive(Resource, Default)]
pub(crate) struct GizmoVariant {
    pub(crate) generation: u64,
}

#[derive(Resource, Clone)]
struct Probe {
    state: Arc<Mutex<State>>,
    command: std::path::PathBuf,
}

fn name<A: Asset>() -> String {
    std::any::type_name::<A>().into()
}
fn active_id(state: &State) -> Option<UntypedAssetId> {
    match state.kind.as_str() {
        "mesh" => state.mesh.as_ref().map(|handle| handle.id().untyped()),
        "image" => state.image.as_ref().map(|handle| handle.id().untyped()),
        "shader" => state.shader.as_ref().map(|handle| handle.id().untyped()),
        "gizmo" => state.gizmo.as_ref().map(|handle| handle.id().untyped()),
        _ => state.target.as_ref().map(|handle| handle.id().untyped()),
    }
}

pub(super) fn install(app: &mut App) {
    let root = std::path::PathBuf::from(std::env::var_os("WOODPECKER_ARTIFACT_DIR").unwrap());
    std::fs::create_dir_all(root.join("data")).unwrap();
    let kind = crate::app::launch::value::<String>("--woodpecker-asset-kind")
        .unwrap_or_else(|| "material".into());
    assert!(matches!(
        kind.as_str(),
        "material" | "mesh" | "image" | "shader" | "gizmo"
    ));
    if kind == "gizmo" {
        app.init_resource::<GizmoVariant>();
    }
    let probe = Probe {
        state: Arc::new(Mutex::new(State { kind, ..default() })),
        command: root.join("data/asset-command.json"),
    };
    app.insert_resource(probe.clone())
        .init_resource::<Snapshot>()
        .register_type::<Snapshot>()
        .add_systems(Update, mutate.before(crate::player::update_model));
    app.sub_app_mut(RenderApp).insert_resource(probe);
    register::<Mesh>(app);
    register::<Image>(app);
    register::<Shader>(app);
    register::<ShaderBuffer>(app);
    register::<StandardMaterial>(app);
    register::<GizmoAsset>(app);
    let render = app.sub_app_mut(RenderApp);
    render.add_systems(
        ExtractSchedule,
        drop_material_stream
            .before(bevy::render::render_asset::AssetExtractionSystems)
            .before(bevy::render::erased_render_asset::AssetExtractionSystems)
            .before(render_reader::<StandardMaterial>),
    );
    let mut extract = render.take_extract();
    render.set_extract(move |main, render| {
        select(main);
        if let Some(extract) = extract.as_mut() {
            extract(main, render);
        }
        refresh(main);
    });
}

fn register<A: Asset>(app: &mut App) {
    assert!(app.world().contains_resource::<Assets<A>>());
    assert!(app.world().contains_resource::<Messages<AssetEvent<A>>>());
    app.world()
        .resource::<Probe>()
        .state
        .lock()
        .unwrap()
        .streams
        .insert(
            name::<A>(),
            Stream {
                name: name::<A>(),
                registered: true,
                ..default()
            },
        );
    app.add_systems(Last, app_reader::<A>.after(GizmoMeshSystems));
    app.sub_app_mut(RenderApp)
        .add_systems(ExtractSchedule, render_reader::<A>);
}

fn select(world: &mut World) {
    let probe = world.resource::<Probe>().clone();
    let mut state = probe.state.lock().unwrap();
    if state.target.is_some()
        && (state.kind == "material"
            || (state.kind == "mesh" && state.mesh.is_some())
            || (state.kind == "image" && state.image.is_some())
            || (state.kind == "shader" && state.shader.is_some())
            || (state.kind == "gizmo" && state.gizmo.is_some()))
    {
        return;
    }
    // glTF Material1 is a GltfMaterial, not its derived StandardMaterial.
    // Bind only the actual, referenced StandardMaterial on the named primitive.
    let mut handles = world
        .query::<(
            &bevy::gltf::GltfMaterialName,
            &MeshMaterial3d<StandardMaterial>,
        )>()
        .iter(world)
        .filter(|(name, _)| name.0 == "Eingang")
        .map(|(_, material)| material.0.clone())
        .collect::<Vec<_>>();
    handles.sort_by_key(|handle| format!("{:?}", handle.id()));
    handles.dedup_by_key(|handle| handle.id());
    assert!(
        handles.len() <= 1,
        "More than one actual Eingang material requires explicit source mapping"
    );
    if let Some(handle) = handles.pop() {
        let path = world
            .resource::<AssetServer>()
            .get_path(handle.id())
            .expect("Actual material source path");
        assert_eq!(
            path.path(),
            std::path::Path::new("meshes/environment/courtyard.gltf")
        );
        assert!(path.label().unwrap().starts_with("Material1"));
        assert!(
            world
                .resource::<Assets<StandardMaterial>>()
                .get(&handle)
                .is_some()
        );
        state.target = Some(handle);
    }
    if state.kind == "mesh" && state.target.is_some() {
        let mut meshes = world
            .query::<(&bevy::gltf::GltfMaterialName, &Mesh3d)>()
            .iter(world)
            .filter(|(name, _)| name.0 == "Eingang")
            .map(|(_, mesh)| mesh.0.clone())
            .collect::<Vec<_>>();
        meshes.sort_by_key(|handle| format!("{:?}", handle.id()));
        meshes.dedup_by_key(|handle| handle.id());
        assert_eq!(meshes.len(), 1, "One actual Eingang primitive");
        let handle = meshes.pop().unwrap();
        let mesh = world.resource::<Assets<Mesh>>().get(&handle).unwrap();
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("Actual primitive position layout")
        };
        assert!(matches!(
            mesh.attribute(Mesh::ATTRIBUTE_UV_0),
            Some(VertexAttributeValues::Float32x2(_))
        ));
        state.original_positions = positions.clone();
        state.mesh = Some(handle);
    }
    if state.kind == "image" {
        let references = world
            .query::<&MeshMaterial3d<StandardMaterial>>()
            .iter(world)
            .map(|material| material.0.clone())
            .collect::<Vec<_>>();
        let materials = world.resource::<Assets<StandardMaterial>>();
        let server = world.resource::<AssetServer>();
        let mut images = references
            .iter()
            .filter_map(|handle| materials.get(handle))
            .filter_map(|material| material.base_color_texture.clone())
            .filter(|image| {
                server.get_path(image.id()).is_some_and(|path| {
                    path.path()
                        .to_string_lossy()
                        .starts_with("ui/stations/board")
                })
            })
            .collect::<Vec<_>>();
        images.sort_by_key(|handle| format!("{:?}", handle.id()));
        images.dedup_by_key(|handle| handle.id());
        assert!(
            images.len() <= 1,
            "One currently referenced mission-board texture"
        );
        state.image = images.pop();
    }
    if state.kind == "gizmo" {
        let handles = world
            .resource::<GizmoHandles>()
            .handles()
            .values()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        assert!(handles.len() <= 1, "One actual default player-circle gizmo");
        state.gizmo = handles.into_iter().next();
    }
    if state.kind == "shader" {
        let shaders = world.resource::<Assets<Shader>>();
        let mut candidates = shaders
            .iter()
            .filter(|(_, shader)| shader.path.ends_with("/render/pbr.wesl"));
        if let Some((id, shader)) = candidates.next() {
            assert!(
                candidates.next().is_none(),
                "One actual StandardMaterial fragment shader"
            );
            assert!(matches!(shader.source, Source::Wesl(_)));
            assert_eq!(shader.source.as_str().matches("return out;").count(), 1);
            state.shader = Some(
                world
                    .resource::<AssetServer>()
                    .get_id_handle(id)
                    .expect("Actual loaded PBR shader"),
            );
            state.original_shader = Some(shader.clone());
        }
    }
}

fn observe<A: Asset>(
    events: impl Iterator<Item = AssetEvent<A>>,
    assets: &Assets<A>,
    probe: &Probe,
    render: bool,
) {
    let mut state = probe.state.lock().unwrap();
    let target = active_id(&state);
    for event in events {
        let (kind, id) = match event {
            AssetEvent::Added { id } => ("added", id),
            AssetEvent::Modified { id } => ("modified", id),
            AssetEvent::Removed { id } => ("removed", id),
            AssetEvent::Unused { id } => ("unused", id),
            AssetEvent::LoadedWithDependencies { id } => ("loaded", id),
        };
        let identity = format!("{:?}", id.untyped());
        let stream = state.streams.get_mut(&name::<A>()).unwrap();
        let reader = if render {
            &mut stream.render
        } else {
            &mut stream.app
        };
        reader.total += 1;
        match kind {
            "added" => reader.added += 1,
            "modified" => reader.modified += 1,
            "removed" => reader.removed += 1,
            _ => {}
        }
        reader.last_ids.push(format!("{kind}:{identity}"));
        if reader.last_ids.len() > 8 {
            reader.last_ids.remove(0);
        }
        if Some(id.untyped()) == target {
            let asset = assets.get(id).map(|asset| asset as &dyn std::any::Any);
            let version = asset.and_then(|asset| {
                if let Some(material) = asset.downcast_ref::<StandardMaterial>() {
                    Some((material.metallic * 1024.).round() as u64)
                } else if let Some(mesh) = asset.downcast_ref::<Mesh>() {
                    let Some(VertexAttributeValues::Float32x2(uv)) =
                        mesh.attribute(Mesh::ATTRIBUTE_UV_0)
                    else {
                        panic!("Actual mesh version layout")
                    };
                    Some((uv[0][0] * 1024.).round() as u64)
                } else if let Some(image) = asset.downcast_ref::<Image>() {
                    let data = image.data.as_ref().unwrap();
                    Some(u64::from(data[0]) + u64::from(data[1]) * 256)
                } else if let Some(gizmo) = asset.downcast_ref::<GizmoAsset>() {
                    let positions = gizmo
                        .buffer()
                        .strip_positions
                        .iter()
                        .filter(|point| point.is_finite());
                    let (min, max) = positions
                        .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), point| {
                            (min.min(point.x), max.max(point.x))
                        });
                    Some((((max - min) / 2. / 0.65 - 2.) * 1024.).round().max(0.) as u64)
                } else {
                    asset.downcast_ref::<Shader>().map(|shader| {
                        shader
                            .source
                            .as_str()
                            .rsplit_once("// woodpecker-l3-version:")
                            .map_or(0, |(_, version)| version.trim().parse().unwrap())
                    })
                }
            });
            if let Some(version) = version {
                if render {
                    state.render_version = version;
                } else {
                    state.app_version = version;
                }
            }
            let seen = if render {
                &mut state.render_target_events
            } else {
                &mut state.app_target_events
            };
            seen.push(kind.into());
            if seen.len() > 16 {
                seen.remove(0);
            }
        }
    }
}
fn app_reader<A: Asset>(
    mut events: MessageReader<AssetEvent<A>>,
    assets: Res<Assets<A>>,
    probe: Res<Probe>,
) {
    observe(events.read().copied(), &assets, &probe, false);
}
fn render_reader<A: Asset>(
    mut events: Extract<MessageReader<AssetEvent<A>>>,
    assets: Extract<Res<Assets<A>>>,
    probe: Res<Probe>,
) {
    observe(events.read().copied(), &assets, &probe, true);
}

fn mutate(world: &mut World) {
    select(world);
    let probe = world.resource::<Probe>().clone();
    let mut state = probe.state.lock().unwrap();
    if state.remaining == 0
        && let Ok(bytes) = std::fs::read(&probe.command)
    {
        let command: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let operation = command["operation"].as_u64().unwrap();
        if operation != state.last_operation {
            let ticks = command["ticks"].as_u64().unwrap();
            assert!(matches!(ticks, 64 | 512));
            assert_eq!(
                command["generation"].as_u64(),
                Some(state.generation + ticks)
            );
            assert_eq!(command["asset"], state.kind);
            assert!(
                active_id(&state).is_some(),
                "Must use the actual referenced scene asset"
            );
            state.remaining = ticks;
            state.last_operation = operation;
            state.drop_stream = command["drop"].as_bool().unwrap();
        }
    }
    if state.remaining == 0 {
        return;
    }
    state.generation += 1;
    state.remaining -= 1;
    if state.kind == "gizmo" {
        assert!(!state.drop_stream);
        world.resource_mut::<GizmoVariant>().generation = state.generation;
        return;
    }
    if state.kind == "shader" {
        assert!(
            !state.drop_stream,
            "Only the declared material-loss counterprobe is enabled"
        );
        let handle = state.shader.as_ref().unwrap().clone();
        let original = state.original_shader.as_ref().unwrap();
        let modified=original.source.as_str().replace("return out;",
            "@if(!PREPASS_PIPELINE)\n    out.color = vec4<f32>(out.color.rgb * vec3<f32>(0.2, 1.0, 0.2), out.color.a);\n    return out;");
        let mut shaders = world.resource_mut::<Assets<Shader>>();
        shaders.get_mut(&handle).unwrap().source = Source::Wesl(
            format!(
                "{modified}\n// woodpecker-l3-version:{}\n",
                state.generation
            )
            .into(),
        );
        if state.remaining == 0 {
            let shader = shaders.remove(handle.id()).unwrap();
            shaders.insert(handle.id(), shader).unwrap();
        }
        return;
    }
    if state.kind == "image" {
        assert!(
            !state.drop_stream,
            "Only the declared material-loss counterprobe is enabled"
        );
        let handle = state
            .image
            .as_ref()
            .expect("Actual referenced board image")
            .clone();
        let mut images = world.resource_mut::<Assets<Image>>();
        {
            let mut image = images.get_mut(&handle).unwrap();
            assert_eq!(
                image.texture_descriptor.format,
                bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb
            );
            let bytes = image.data.as_mut().unwrap();
            for pixel in bytes.as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&[204, 5, 204, 255]);
            }
            bytes[0] = (state.generation % 256) as u8;
            bytes[1] = (state.generation / 256) as u8;
        }
        if state.remaining == 0 {
            let image = images.remove(handle.id()).unwrap();
            images.insert(handle.id(), image).unwrap();
        }
        return;
    }
    if state.kind == "mesh" {
        assert!(
            !state.drop_stream,
            "Only the declared material-loss counterprobe is enabled"
        );
        let handle = state.mesh.as_ref().unwrap().clone();
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        {
            let mut mesh = meshes.get_mut(&handle).unwrap();
            let positions = state
                .original_positions
                .iter()
                .map(|position| {
                    let mut value = *position;
                    value[0] *= 1. - state.generation as f32 / 2048.;
                    value
                })
                .collect::<Vec<_>>();
            let Some(VertexAttributeValues::Float32x2(original)) =
                mesh.attribute(Mesh::ATTRIBUTE_UV_0)
            else {
                panic!("Actual UV layout")
            };
            let mut uv = original.clone();
            uv[0][0] = state.generation as f32 / 1024.;
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
        }
        if state.remaining == 0 {
            let mesh = meshes.remove(handle.id()).unwrap();
            meshes.insert(handle.id(), mesh).unwrap();
        }
        return;
    }
    let handle = state.target.as_ref().unwrap().clone();
    let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
    {
        let mut material = materials.get_mut(&handle).unwrap();
        material.base_color = Color::srgb(0.8, 0.02, 0.8);
        material.metallic = state.generation as f32 / 1024.;
    }
    if state.remaining == 0 {
        let material = materials.remove(handle.id()).unwrap();
        materials.insert(handle.id(), material).unwrap();
    }
}

fn drop_material_stream(world: &mut World) {
    let probe = world.resource::<Probe>().clone();
    let mut state = probe.state.lock().unwrap();
    if state.drop_stream && state.generation > state.dropped_generation {
        // An explicit bounded negative control at the actual renderer seam.
        // The application cursor already consumed its independent tick stream.
        world
            .resource_mut::<MainWorld>()
            .resource_mut::<Messages<AssetEvent<StandardMaterial>>>()
            .clear();
        state.dropped_generation = state.generation;
    }
}

fn inventory<A: Asset>(world: &World, state: &mut State) {
    state.streams.get_mut(&name::<A>()).unwrap().assets = world.resource::<Assets<A>>().len();
}
fn refresh(world: &mut World) {
    let probe = world.resource::<Probe>().clone();
    let mut state = probe.state.lock().unwrap();
    inventory::<Mesh>(world, &mut state);
    inventory::<Image>(world, &mut state);
    inventory::<Shader>(world, &mut state);
    inventory::<ShaderBuffer>(world, &mut state);
    inventory::<StandardMaterial>(world, &mut state);
    inventory::<GizmoAsset>(world, &mut state);
    let target = active_id(&state);
    let references = if state.kind == "mesh" {
        world
            .query::<&Mesh3d>()
            .iter(world)
            .filter(|mesh| Some(mesh.0.id().untyped()) == target)
            .count()
    } else if state.kind == "gizmo" {
        world
            .resource::<GizmoHandles>()
            .handles()
            .values()
            .flatten()
            .filter(|handle| Some(handle.id().untyped()) == target)
            .count()
    } else if state.kind == "shader" {
        world
            .query::<&MeshMaterial3d<StandardMaterial>>()
            .iter(world)
            .count()
    } else if state.kind == "image" {
        let handles = world
            .query::<&MeshMaterial3d<StandardMaterial>>()
            .iter(world)
            .map(|material| material.0.clone())
            .collect::<Vec<_>>();
        handles
            .iter()
            .filter_map(|handle| world.resource::<Assets<StandardMaterial>>().get(handle))
            .filter(|material| {
                material
                    .base_color_texture
                    .as_ref()
                    .map(|handle| handle.id().untyped())
                    == target
            })
            .count()
    } else {
        world
            .query::<&MeshMaterial3d<StandardMaterial>>()
            .iter(world)
            .filter(|material| Some(material.0.id().untyped()) == target)
            .count()
    };
    let value = Snapshot {
        kind: state.kind.clone(),
        streams: state.streams.values().cloned().collect(),
        target_path: if state.kind == "gizmo" {
            "test_app::player::model::update_model/default-circle".into()
        } else if matches!(state.kind.as_str(), "image" | "shader") {
            target
                .and_then(|id| world.resource::<AssetServer>().get_path(id))
                .map_or_else(String::new, |path| path.to_string())
        } else {
            TARGET.into()
        },
        target_runtime_path: target
            .and_then(|id| world.resource::<AssetServer>().get_path(id))
            .map_or_else(String::new, |path| path.to_string()),
        target_id: target.map_or_else(String::new, |id| format!("{id:?}")),
        target_entity_references: references,
        live_gizmo_vertices: world
            .resource::<Assets<GizmoAsset>>()
            .iter()
            .map(|(_, asset)| {
                asset.buffer().list_positions.len() + asset.buffer().strip_positions.len()
            })
            .sum(),
        generation: state.generation,
        remaining: state.remaining,
        app_version: state.app_version,
        render_version: state.render_version,
        app_target_events: state.app_target_events.clone(),
        render_target_events: state.render_target_events.clone(),
        dropped_generation: state.dropped_generation,
    };
    world.resource_mut::<Snapshot>().set_if_neq(value);
}
