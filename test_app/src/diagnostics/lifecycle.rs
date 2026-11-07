//! Explicit read-only lifecycle witnesses on the real controlled app. The
//! witnesses change only during requested Updates 1/2, never in extraction.
use bevy::{
    ecs::{lifecycle::RemovedComponentEntity, message::MessageCursor},
    prelude::*,
    render::{
        RenderApp, RenderStartup,
        renderer::{RenderGraph, RenderGraphSystems},
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Component)]
struct ChangedWitness(u32);
#[derive(Component)]
struct RemovedWitness;
#[derive(Component)]
struct BatchWitness;
#[derive(Message)]
struct WitnessMessage;
#[derive(Resource, Default)]
struct Counts {
    startup: u64,
    updates: u64,
    fixed: u64,
    messages: u64,
    removed: u64,
    batch_app_removed: u64,
    changed: u64,
    entity: Option<Entity>,
}
#[derive(Resource, Clone, Default)]
struct RenderCounts {
    startup: Arc<AtomicU64>,
    frames: Arc<AtomicU64>,
}

#[derive(Resource, Reflect, Default, PartialEq)]
#[reflect(Resource, no_auto_register)]
struct Snapshot {
    startup: u64,
    updates: u64,
    fixed: u64,
    messages: u64,
    removed: u64,
    batch_app_removed: u64,
    batch_render_ids: Vec<u64>,
    witness_id: u64,
    changed: u64,
    witness_changed: bool,
    queued_messages: usize,
    queued_removals: usize,
    last_tracker_tick: u32,
    real_nanos: u64,
    virtual_nanos: u64,
    default_nanos: u64,
    fixed_nanos: u64,
    fixed_step_nanos: u64,
    fixed_overstep_nanos: u64,
    render_startup: u64,
    render_frames: u64,
    right_held_reads: u64,
    right_press_reads: u64,
}

#[derive(Resource, Default)]
struct InputReads {
    held: u64,
    pressed: u64,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Counts>()
        .init_resource::<InputReads>()
        .init_resource::<Snapshot>()
        .register_type::<Snapshot>()
        .add_message::<WitnessMessage>()
        .add_systems(Startup, setup)
        .add_systems(Update, (read, write).chain())
        .add_systems(FixedUpdate, |mut c: ResMut<Counts>| c.fixed += 1);
    let render_counts = RenderCounts::default();
    let observations = render_counts.clone();
    let render = app.sub_app_mut(RenderApp);
    render
        .insert_resource(render_counts)
        .add_systems(RenderStartup, |c: Res<RenderCounts>| {
            c.startup.fetch_add(1, Ordering::SeqCst);
        })
        .add_systems(
            RenderGraph,
            (|c: Res<RenderCounts>| {
                c.frames.fetch_add(1, Ordering::SeqCst);
            })
            .after(RenderGraphSystems::Submit),
        );
    let mut extract = render.take_extract();
    let mut removal_reader = MessageCursor::<RemovedComponentEntity>::default();
    let mut removed_ids = Vec::new();
    render.set_extract(move |main, render| {
        if let Some(events) = main
            .component_id::<BatchWitness>()
            .and_then(|id| main.removed_components().get(id))
        {
            removed_ids.extend(
                removal_reader
                    .read(events)
                    .cloned()
                    .map(|event| Entity::from(event).to_bits()),
            );
        }
        let c = main.resource::<Counts>();
        let input = main.resource::<InputReads>();
        let entity = c.entity.and_then(|id| main.get_entity(id).ok());
        let removed = main
            .component_id::<RemovedWitness>()
            .and_then(|id| main.removed_components().get(id))
            .map_or(0, |events| events.len());
        let value = Snapshot {
            startup: c.startup,
            updates: c.updates,
            fixed: c.fixed,
            messages: c.messages,
            removed: c.removed,
            batch_app_removed: c.batch_app_removed,
            batch_render_ids: removed_ids.clone(),
            witness_id: c.entity.map_or(0, Entity::to_bits),
            changed: c.changed,
            witness_changed: entity.is_some_and(|entity| {
                entity
                    .get_ref::<ChangedWitness>()
                    .is_some_and(|value| value.is_changed())
            }),
            queued_messages: main.resource::<Messages<WitnessMessage>>().len(),
            queued_removals: removed,
            last_tracker_tick: main.last_change_tick().get(),
            real_nanos: main
                .resource::<Time<Real>>()
                .elapsed()
                .as_nanos()
                .try_into()
                .unwrap(),
            virtual_nanos: main
                .resource::<Time<Virtual>>()
                .elapsed()
                .as_nanos()
                .try_into()
                .unwrap(),
            default_nanos: main
                .resource::<Time>()
                .elapsed()
                .as_nanos()
                .try_into()
                .unwrap(),
            fixed_nanos: main
                .resource::<Time<Fixed>>()
                .elapsed()
                .as_nanos()
                .try_into()
                .unwrap(),
            fixed_step_nanos: main
                .resource::<Time<Fixed>>()
                .timestep()
                .as_nanos()
                .try_into()
                .unwrap(),
            fixed_overstep_nanos: main
                .resource::<Time<Fixed>>()
                .overstep()
                .as_nanos()
                .try_into()
                .unwrap(),
            render_startup: observations.startup.load(Ordering::SeqCst),
            render_frames: observations.frames.load(Ordering::SeqCst),
            right_held_reads: input.held,
            right_press_reads: input.pressed,
        };
        main.resource_mut::<Snapshot>().set_if_neq(value);
        if let Some(extract) = extract.as_mut() {
            extract(main, render);
        }
    });
}

fn setup(mut commands: Commands, mut c: ResMut<Counts>) {
    c.startup += 1;
    c.entity = Some(
        commands
            .spawn((
                Name::new("woodpecker-lifecycle-witness"),
                ChangedWitness(0),
                RemovedWitness,
                BatchWitness,
            ))
            .id(),
    );
}

fn read(
    mut c: ResMut<Counts>,
    mut input: ResMut<InputReads>,
    keys: Res<ButtonInput<KeyCode>>,
    mut messages: MessageReader<WitnessMessage>,
    mut removed: RemovedComponents<RemovedWitness>,
    mut batched: RemovedComponents<BatchWitness>,
    changed: Query<(), Changed<ChangedWitness>>,
) {
    c.messages += messages.read().count() as u64;
    c.removed += removed.read().count() as u64;
    c.batch_app_removed += batched.read().count() as u64;
    c.changed += changed.iter().count() as u64;
    input.held += u64::from(keys.pressed(KeyCode::ArrowRight));
    input.pressed += u64::from(keys.just_pressed(KeyCode::ArrowRight));
}

fn write(world: &mut World) {
    world.resource_mut::<Counts>().updates += 1;
    if world.resource::<Counts>().updates == 1 {
        let id = world.resource::<Counts>().entity.unwrap();
        world.get_mut::<ChangedWitness>(id).unwrap().0 = 7;
        world.entity_mut(id).remove::<RemovedWitness>();
        world.write_message(WitnessMessage);
    }
    if world.resource::<Counts>().updates == 2 {
        let id = world.resource::<Counts>().entity.unwrap();
        world.entity_mut(id).remove::<BatchWitness>();
    }
}
