// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use bevy_ecs::system::NonSendMarker;
use bevy_window::{Monitor, OnMonitor, Window};
use bevy_winit::WINIT_WINDOWS;

#[derive(Debug, Default)]
pub(super) struct Managed {
    monitor: Option<Entity>,
    visible: bool,
    pub(super) occluded: bool,
    pub(super) periodic: bool,
}

impl FramePacing {
    /// Current nominal interval, including any fixed-rate override.
    #[must_use]
    pub fn refresh_interval(&self) -> Duration {
        Duration::from_nanos(self.interval.ticks())
    }

    /// Whether the plugin owns the window's clock and tracks its display.
    #[must_use]
    pub fn is_automatic(&self) -> bool {
        self.window.is_some()
    }

    pub(super) fn paused(&self) -> bool {
        self.window
            .as_ref()
            .is_some_and(|w| !w.visible || w.occluded)
    }

    pub(super) fn output(&self, entity: Entity) -> Entity {
        self.window
            .as_ref()
            .and_then(|w| w.monitor)
            .unwrap_or(entity)
    }

    fn sync(
        &mut self,
        mode: FrameclockMode,
        visible: bool,
        monitor: Option<Entity>,
        rate: Option<u32>,
    ) {
        let Some(state) = &mut self.window else {
            return;
        };
        let interval = mode.fixed().unwrap_or_else(|| period(rate));
        let changed =
            !state.visible || state.monitor != monitor || self.interval != refresh(interval);
        if changed && let Some(queued) = self.driver.pending_frame() {
            self.driver.clear_pending_frame();
            self.driver.request(queued.plan.demand);
        }
        state.visible = visible;
        state.monitor = monitor;
        self.interval = refresh(interval);
        if changed {
            self.repeat_at = None;
        }
        if !self.paused() && (changed || mode != FrameclockMode::OnDemand) {
            self.request(FrameDemand::ANIMATION);
        }
    }
}

fn period(rate: Option<u32>) -> Duration {
    let Some(rate) = rate.filter(|&hz| hz >= 4_000).map(u64::from) else {
        return DEFAULT_INTERVAL;
    };
    Duration::from_nanos((1_000_000_000_000 + rate / 2) / rate)
}

pub(super) fn sync_windows(
    mut commands: Commands,
    mode: Res<FrameclockMode>,
    mut windows: Query<(
        Entity,
        &Window,
        Option<&OnMonitor>,
        Option<&mut FramePacing>,
    )>,
    monitors: Query<&Monitor>,
    mut removed: RemovedComponents<Window>,
    orphaned: Query<&FramePacing, Without<Window>>,
    _main_thread: NonSendMarker,
) {
    for entity in removed.read() {
        if orphaned.get(entity).is_ok_and(FramePacing::is_automatic) {
            commands.entity(entity).remove::<FramePacing>();
        }
    }
    for (entity, window, link, clock) in &mut windows {
        if clock.as_ref().is_some_and(|c| !c.is_automatic()) {
            continue;
        }
        if *mode == FrameclockMode::Off {
            if clock.is_some() {
                commands.entity(entity).remove::<FramePacing>();
            }
            continue;
        }
        let visible = window.visible && window.physical_width() > 0 && window.physical_height() > 0;
        let monitor = link.map(|link| link.0);
        // OnMonitor can arrive after the first frame and Monitor can retain
        // an earlier video mode. Prefer the current native rate when available.
        let rate = WINIT_WINDOWS
            .with_borrow(|windows| {
                windows
                    .get_window(entity)?
                    .current_monitor()?
                    .refresh_rate_millihertz()
            })
            .or_else(|| monitors.get(monitor?).ok()?.refresh_rate_millihertz);
        if let Some(mut clock) = clock {
            clock.sync(*mode, visible, monitor, rate);
        } else {
            let mut clock = FramePacing {
                window: Some(Managed::default()),
                ..FramePacing::default()
            };
            clock.sync(*mode, visible, monitor, rate);
            commands.entity(entity).insert(clock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_winit::{UpdateMode, WinitSettings};

    fn display(rate: u32) -> Monitor {
        Monitor {
            name: None,
            physical_height: 900,
            physical_width: 1440,
            physical_position: Default::default(),
            refresh_rate_millihertz: Some(rate),
            scale_factor: 1.0,
            video_modes: vec![],
        }
    }

    #[test]
    fn a_slightly_early_periodic_tick_does_not_skip_a_whole_refresh() {
        let mut clock = FramePacing {
            window: Some(Managed {
                periodic: true,
                visible: true,
                ..Default::default()
            }),
            ..FramePacing::new(Duration::from_millis(10))
        };
        for t in [0, 9_900_000, 20_020_000, 29_980_000] {
            clock.request(FrameDemand::ANIMATION);
            clock.begin(HostTime(t), OutputId(1));
            assert!(clock.plan().is_some());
            clock.finish(HostTime(t + 100));
        }
    }

    #[test]
    fn windows_track_independent_displays_and_retire_old_rates() {
        let mut app = App::new();
        app.init_resource::<WinitSettings>()
            .add_plugins(FrameclockPlugin);
        let slow = app.world_mut().spawn(display(59_940)).id();
        let fast = app.world_mut().spawn(display(144_000)).id();
        let a = app
            .world_mut()
            .spawn((Window::default(), OnMonitor(slow)))
            .id();
        let b = app
            .world_mut()
            .spawn((Window::default(), OnMonitor(fast)))
            .id();
        app.update();
        assert_eq!(
            app.world()
                .get::<FramePacing>(a)
                .unwrap()
                .refresh_interval(),
            Duration::from_nanos(16_683_350)
        );
        let cadence = |app: &App| app.world().resource::<WinitSettings>().focused_mode;
        assert_eq!(
            cadence(&app),
            UpdateMode::reactive_low_power(period(Some(144_000)))
        );
        app.world_mut().entity_mut(b).insert(OnMonitor(slow));
        app.update();
        assert_eq!(
            cadence(&app),
            UpdateMode::reactive_low_power(period(Some(59_940)))
        );
        assert_eq!(app.world().get::<FramePacing>(b).unwrap().output(b), slow);
        app.world_mut().entity_mut(a).remove::<Window>();
        app.update();
        assert!(app.world().get::<FramePacing>(a).is_none());
    }

    #[test]
    fn explicit_clocks_survive_mode_changes_and_hidden_windows_keep_demand() {
        let mut app = App::new();
        app.add_plugins(FrameclockPlugin)
            .insert_resource(FrameclockMode::OnDemand);
        let manual = app
            .world_mut()
            .spawn((
                Window::default(),
                FramePacing::new(Duration::from_millis(40)),
            ))
            .id();
        let auto = app
            .world_mut()
            .spawn(Window {
                visible: false,
                ..Default::default()
            })
            .id();
        app.update();
        app.world_mut()
            .get_mut::<FramePacing>(auto)
            .unwrap()
            .request(FrameDemand::INPUT);
        app.update();
        assert!(app.world().resource::<NextFrameWake>().0.is_none());
        app.world_mut().get_mut::<Window>(auto).unwrap().visible = true;
        app.update();
        let clock = app.world().get::<FramePacing>(auto).unwrap();
        assert_eq!(clock.refresh_interval(), DEFAULT_INTERVAL);
        assert!(
            clock
                .last_summary()
                .unwrap()
                .demand
                .contains(FrameDemand::INPUT)
        );
        app.insert_resource(FrameclockMode::Off);
        app.update();
        assert!(app.world().get::<FramePacing>(auto).is_none());
        assert_eq!(
            app.world()
                .get::<FramePacing>(manual)
                .unwrap()
                .refresh_interval(),
            Duration::from_millis(40)
        );
    }
}
