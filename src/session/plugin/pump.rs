//! Controlled non-pipelined image frames. Main changes follow counted ticks;
//! removal buffers cover their owning Main/extract interval, never idle frames.
use bevy::{
    app::{PluginsState, SubApps},
    ecs::change_detection::Tick,
    prelude::*,
};
use std::time::{Duration, Instant};

#[derive(Resource)]
struct TickTrackers {
    baseline: Tick,
    first_tick: bool,
}

pub(super) fn install(app: &mut App) {
    if !app
        .world()
        .contains_resource::<super::super::OffscreenTarget>()
        || app.is_plugin_added::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>()
    {
        return;
    }
    let baseline = app.world().last_change_tick();
    app.insert_resource(TickTrackers {
        baseline,
        first_tick: true,
    })
    .set_runner(|mut app| {
        if app.plugins_state() != PluginsState::Cleaned {
            while app.plugins_state() == PluginsState::Adding {
                bevy::tasks::tick_global_task_pools_on_main_thread();
            }
            app.finish();
            app.cleanup();
        }
        loop {
            let started = Instant::now();
            // The public SubApps sequence, without its unconditional outer
            // main.clear_trackers(). It would consume paused removal/change
            // state even though no application schedule had executed.
            let SubApps { main, sub_apps } = app.sub_apps_mut();
            main.world_mut().resource_mut::<TickTrackers>().first_tick = true;
            main.run_default_schedule();
            with_trackers(main.world_mut(), |world| {
                for sub_app in sub_apps.values_mut() {
                    sub_app.extract(world);
                    sub_app.update();
                }
            });
            if let Some(exit) = app.should_exit() {
                return exit;
            }
            if let Some(wait) = Duration::from_millis(1).checked_sub(started.elapsed()) {
                std::thread::sleep(wait);
            }
        }
    });
}

pub(super) fn before_tick(world: &mut World) {
    if world.contains_resource::<TickTrackers>() {
        // Both application and extract readers must see removals. Aging on
        // every tick would erase an early batch removal before extraction.
        // Age once before the first counted tick of an owning frame, not idle.
        if world.resource::<TickTrackers>().first_tick {
            world.clear_trackers();
        }
        // Outside-system Changed observations still use the preceding counted
        // tick, including when many ticks share one extraction interval.
        let baseline = world.increment_change_tick();
        let mut state = world.resource_mut::<TickTrackers>();
        state.baseline = baseline;
        state.first_tick = false;
    }
}

pub(super) fn with_trackers<T>(world: &mut World, run: impl FnOnce(&mut World) -> T) -> T {
    if let Some(baseline) = world
        .get_resource::<TickTrackers>()
        .map(|state| state.baseline)
    {
        // Exclusive systems temporarily substitute their own last_run tick.
        // Use Bevy's public scope rather than restoring private World fields.
        world.last_change_tick_scope(baseline, run)
    } else {
        run(world)
    }
}
