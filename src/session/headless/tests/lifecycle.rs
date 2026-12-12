//! Renderer-free lifecycle phase of the existing viewport owner. The actual
//! App runner/controlled schedules are exercised; no GPU, pipes or fake join.
use super::*;
use bevy::{
    app::{AppLabel, ScheduleRunnerPlugin, SubApp},
    ecs::{lifecycle::RemovedComponentEntity, message::MessageCursor, schedule::ScheduleLabel},
};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

#[derive(Component)]
struct ChangedMarker(u32);
#[derive(Component)]
struct RemovedMarker;
#[derive(Component)]
struct BatchedRemoved;
#[derive(Message)]
struct ProbeMessage;
#[derive(Resource, Default)]
struct Counters {
    startup: u64,
    updates: u64,
    fixed: u64,
    messages: u64,
    removals: u64,
    batch_removals: u64,
    changes: u64,
}
#[derive(Resource)]
struct Witness(Entity);
#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    updates: u64,
    fixed: u64,
    startup: u64,
    messages: u64,
    removals: u64,
    batch_app_removals: u64,
    changes: u64,
    changed: bool,
    last_clear: u32,
    queued_messages: usize,
    queued_removals: usize,
    real: Duration,
    virtual_time: Duration,
    default_time: Duration,
    fixed_time: Duration,
    fixed_step: Duration,
}
#[derive(AppLabel, Clone, Debug, Hash, PartialEq, Eq)]
struct Observer;
#[derive(ScheduleLabel, Clone, Debug, Hash, PartialEq, Eq)]
struct Observe;

fn read(
    mut counters: ResMut<Counters>,
    mut messages: MessageReader<ProbeMessage>,
    mut removed: RemovedComponents<RemovedMarker>,
    mut batched: RemovedComponents<BatchedRemoved>,
    changed: Query<(), Changed<ChangedMarker>>,
) {
    counters.messages += messages.read().count() as u64;
    counters.removals += removed.read().count() as u64;
    counters.batch_removals += batched.read().count() as u64;
    counters.changes += changed.iter().count() as u64;
}

fn write(world: &mut World) {
    world.resource_mut::<Counters>().updates += 1;
    if world.resource::<Counters>().updates == 1 {
        let id = world.resource::<Witness>().0;
        world.get_mut::<ChangedMarker>(id).unwrap().0 = 7;
        world.entity_mut(id).remove::<RemovedMarker>();
        world.write_message(ProbeMessage);
    }
    if world.resource::<Counters>().updates == 2 {
        let id = world.resource::<Witness>().0;
        world.entity_mut(id).remove::<BatchedRemoved>();
    }
}

fn snapshot(world: &World, id: Entity) -> Snapshot {
    let c = world.resource::<Counters>();
    let removed = world.component_id::<RemovedMarker>().unwrap();
    Snapshot {
        updates: c.updates,
        fixed: c.fixed,
        startup: c.startup,
        messages: c.messages,
        removals: c.removals,
        batch_app_removals: c.batch_removals,
        changes: c.changes,
        changed: world
            .entity(id)
            .get_ref::<ChangedMarker>()
            .unwrap()
            .is_changed(),
        last_clear: world.last_change_tick().get(),
        queued_messages: world.resource::<Messages<ProbeMessage>>().len(),
        queued_removals: world
            .removed_components()
            .get(removed)
            .map_or(0, |v| v.len()),
        real: world.resource::<Time<Real>>().elapsed(),
        virtual_time: world.resource::<Time<Virtual>>().elapsed(),
        default_time: world.resource::<Time>().elapsed(),
        fixed_time: world.resource::<Time<Fixed>>().elapsed(),
        fixed_step: world.resource::<Time<Fixed>>().timestep(),
    }
}

#[derive(Clone, Copy)]
enum Mutation {
    None,
    IdleTrackerClear,
    ExtraUpdate,
}

pub(super) fn run() {
    run_case(Mutation::None);
    for (mutation, expected) in [
        (
            Mutation::IdleTrackerClear,
            "Idle outer frames cleared/aged a main-world tracker",
        ),
        (
            Mutation::ExtraUpdate,
            "Unexpected application tick beyond requested milestone",
        ),
    ] {
        let error = std::panic::catch_unwind(|| run_case(mutation))
            .expect_err("Lifecycle counterprobe accepted a deliberate lifecycle fault");
        let message = error
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| error.downcast_ref::<&str>().copied())
            .unwrap_or("");
        assert!(
            message.contains(expected),
            "Counterprobe failed for the wrong reason: {message}"
        );
    }
}

fn run_case(mutation: Mutation) {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::ZERO)))
        .init_resource::<Assets<Image>>()
        .add_plugins(Plugin(Headless {
            width: 1440,
            height: 900,
            scale_factor: 1.0,
        }))
        .init_resource::<Counters>()
        .add_message::<ProbeMessage>()
        .add_systems(Startup, |mut c: ResMut<Counters>| c.startup += 1)
        .add_systems(Update, (read, write).chain())
        .add_systems(FixedUpdate, |mut c: ResMut<Counters>| c.fixed += 1);
    let id = app
        .world_mut()
        .spawn((ChangedMarker(0), RemovedMarker, BatchedRemoved))
        .id();
    app.insert_resource(Witness(id));
    let (input, incoming) = mpsc::channel();
    let (outgoing, output) = mpsc::channel();
    crate::session::plugin::install(
        &mut app,
        incoming,
        outgoing,
        crate::command::tick::Config {
            pace: Default::default(),
            clock: crate::command::tick::Clock::Fixed {
                seconds_per_tick: 0.016666667,
            },
        },
    );
    match mutation {
        Mutation::None => {}
        Mutation::IdleTrackerClear => {
            bevy::app::Plugin::build(&ScheduleRunnerPlugin::run_loop(Duration::ZERO), &mut app)
        }
        Mutation::ExtraUpdate => {
            let control = app
                .world()
                .resource::<bevy::app::MainScheduleOrder>()
                .labels[0];
            app.add_systems(control, |world: &mut World| world.run_schedule(Update));
        }
    }
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let recorded = snapshots.clone();
    let mut observer = SubApp::new();
    observer.add_systems(Observe, || {});
    observer.update_schedule = Some(Observe.intern());
    let received = Arc::new(Mutex::new(Vec::<Entity>::new()));
    let receipts = received.clone();
    let mut removal_reader = MessageCursor::<RemovedComponentEntity>::default();
    let observation_deadline = std::time::Instant::now() + Duration::from_secs(10);
    observer.set_extract(move |main, _| {
        assert!(
            std::time::Instant::now() < observation_deadline,
            "Controlled lifecycle observation deadline"
        );
        let component = main.component_id::<BatchedRemoved>().unwrap();
        if let Some(events) = main.removed_components().get(component) {
            receipts
                .lock()
                .unwrap()
                .extend(removal_reader.read(events).cloned().map(Entity::from));
        }
        let value = snapshot(main, id);
        let mut all = recorded.lock().unwrap();
        let target = [0, 1, 4, 68][all.len() / 4];
        assert!(
            value.updates <= target,
            "Unexpected application tick beyond requested milestone"
        );
        if value.updates < target {
            // A 64-tick request may span several unchanged original Control
            // budgets. Only completed milestones are idle observations.
            return;
        }
        all.push(value);
        // Four genuine idle outer frames per explicit milestone. The next
        // original protocol request is sent only after the preceding Warp ended.
        match all.len() {
            4 | 8 | 12 => {
                let (request_id, ticks) = match all.len() {
                    4 => (1, 1),
                    8 => (2, 3),
                    _ => (3, 64),
                };
                input
                    .send(
                        serde_json::json!({"request_id":request_id,
                    "command":"tick.warp.start","arguments":{"ticks":ticks}})
                        .to_string(),
                    )
                    .unwrap();
            }
            16 => {
                main.write_message(bevy::app::AppExit::Success);
            }
            n => assert!(n < 16, "Original App runner did not observe exit"),
        }
    });
    app.insert_sub_app(Observer, observer);
    assert_eq!(app.run(), bevy::app::AppExit::Success);
    let all = snapshots.lock().unwrap();
    assert_eq!(all.len(), 16);
    for (frames, ticks) in all.as_chunks::<4>().0.iter().zip([0, 1, 4, 68]) {
        assert_eq!(
            frames[0].updates, ticks,
            "Only explicit counted ticks may run Update"
        );
        assert_eq!(frames[0].startup, 1);
        assert!(
            frames.iter().all(|value| value == &frames[0]),
            "Idle outer frames cleared/aged a main-world tracker or advanced simulation: {frames:#?}"
        );
        assert_eq!(
            frames[0].changed,
            ticks <= 1,
            "Tracker lifetime must advance at counted ticks, not render frames"
        );
        let elapsed = Duration::from_nanos(16_666_667) * ticks as u32;
        assert_eq!(frames[0].real, elapsed);
        assert_eq!(frames[0].virtual_time, elapsed);
        assert_eq!(frames[0].default_time, elapsed);
        assert_eq!(
            u128::from(frames[0].fixed),
            elapsed.as_nanos() / frames[0].fixed_step.as_nanos()
        );
        assert_eq!(
            frames[0].fixed_time.as_nanos(),
            u128::from(frames[0].fixed) * frames[0].fixed_step.as_nanos()
        );
    }
    assert_eq!(
        all[15].messages, 1,
        "Original application reader must consume the queued message once"
    );
    assert_eq!(
        all[15].removals, 1,
        "Idle rendering must not lose the component removal before the next tick"
    );
    assert_eq!(
        all[15].changes, 2,
        "Added and explicit tick1 mutation must each be seen once"
    );
    assert_eq!(
        all[15].batch_app_removals, 1,
        "Independent application removal reader"
    );
    assert_eq!(
        *received.lock().unwrap(),
        vec![id],
        "Counted tick aging lost a render-reader removal before extraction"
    );
    let messages: Vec<_> = output.try_iter().map(|(message, _)| message).collect();
    assert_eq!(messages.len(), 3);
    assert!(
        messages
            .iter()
            .all(|message| matches!(message, crate::session::protocol::Message::Completed { .. }))
    );
}
