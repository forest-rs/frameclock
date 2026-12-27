// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use bevy_app::First;
use bevy_window::{Ime, WindowEvent};
use bevy_winit::{UpdateMode, WinitSettings};

/// Native event-loop policy. Insert before adding the plugin or change at runtime.
///
/// While enabled the plugin owns both modes of Bevy's `WinitSettings`.
/// Input, OS redraws and explicit wake-ups can run an update early. This is
/// a target cadence, not a hard FPS cap or a change to the swapchain.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameclockMode {
    /// Use the nominal refresh interval, falling back to 60 Hz.
    #[default]
    Auto,
    /// Set an update interval, clamped to 1–250 ms.
    Fixed(Duration),
    /// Sleep until a clock needs work or an external event wakes Bevy.
    /// Timers and fixed-step simulation also pause while the whole app sleeps.
    OnDemand,
    /// Return control to the previous winit settings. Explicit clocks keep working.
    Off,
}

impl FrameclockMode {
    pub(super) fn fixed(self) -> Option<Duration> {
        match self {
            Self::Fixed(period) => {
                Some(period.clamp(Duration::from_millis(1), Duration::from_millis(250)))
            }
            _ => None,
        }
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<FrameclockMode>()
        .init_resource::<WakeTimer>()
        .add_systems(First, |mut timer: ResMut<WakeTimer>| {
            timer.start = Instant::now()
        })
        .add_systems(
            PreUpdate,
            window::sync_windows
                .before(input)
                .before(FrameclockSystems::Begin),
        )
        .add_systems(
            PreUpdate,
            input
                .before(FrameclockSystems::Begin)
                .run_if(resource_exists::<Messages<WindowEvent>>),
        )
        .add_systems(
            PreUpdate,
            choose_rate
                .after(window::sync_windows)
                .after(input)
                .before(FrameclockSystems::Begin),
        )
        .add_systems(Last, configure.after(FrameclockSystems::Finish));
}

fn input(
    mode: Res<FrameclockMode>,
    mut events: MessageReader<WindowEvent>,
    mut clocks: Query<&mut FramePacing>,
) {
    for event in events.read() {
        if *mode == FrameclockMode::Off {
            continue;
        }
        let (window, demand) = match event {
            WindowEvent::KeyboardInput(e) => (e.window, FrameDemand::INPUT),
            WindowEvent::MouseButtonInput(e) => (e.window, FrameDemand::INPUT),
            WindowEvent::TouchInput(e) => (e.window, FrameDemand::INPUT),
            WindowEvent::Ime(Ime::Commit { window, .. } | Ime::Preedit { window, .. }) => {
                (*window, FrameDemand::INPUT)
            }
            WindowEvent::CursorMoved(e) => (e.window, FrameDemand::CONTINUOUS_INPUT),
            WindowEvent::MouseWheel(e) => (e.window, FrameDemand::CONTINUOUS_INPUT),
            WindowEvent::WindowResized(e) => (e.window, FrameDemand::CONTINUOUS_INPUT),
            WindowEvent::WindowScaleFactorChanged(e) => (e.window, FrameDemand::CONTINUOUS_INPUT),
            WindowEvent::WindowOccluded(e) => {
                if let Ok(mut clock) = clocks.get_mut(e.window)
                    && let Some(state) = &mut clock.window
                {
                    state.occluded = e.occluded;
                    if !e.occluded {
                        clock.request(FrameDemand::ANIMATION);
                    }
                }
                continue;
            }
            _ => continue,
        };
        if let Ok(mut clock) = clocks.get_mut(window) {
            clock.request(demand);
        }
    }
}

// Bevy measures reactive waits from the start of the update. Changing the
// wait forces a redraw, so an early event must not re-arm an unchanged timer.
#[derive(Resource)]
pub(super) struct WakeTimer {
    pub(super) start: Instant,
    armed: Option<(Instant, Duration)>,
    interval: Duration,
}

impl Default for WakeTimer {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            armed: None,
            interval: DEFAULT_INTERVAL,
        }
    }
}

impl WakeTimer {
    fn wait(&mut self, deadline: Option<Instant>) -> Duration {
        let Some(at) = deadline else {
            self.armed = None;
            return Duration::MAX;
        };
        if let Some((armed, wait)) = self.armed
            && armed == at
            && at > self.start
        {
            return wait;
        }
        let wait = at.saturating_duration_since(self.start);
        self.armed = Some((at, wait));
        wait
    }
}

fn choose_rate(
    mode: Res<FrameclockMode>,
    mut clocks: Query<&mut FramePacing, With<bevy_window::Window>>,
    mut timer: ResMut<WakeTimer>,
) {
    timer.interval = mode.fixed().unwrap_or_else(|| {
        clocks
            .iter()
            .filter(|clock| !clock.paused())
            .map(FramePacing::refresh_interval)
            .min()
            .unwrap_or(DEFAULT_INTERVAL)
    });
    for mut clock in &mut clocks {
        let periodic =
            *mode != FrameclockMode::OnDemand && timer.interval == clock.refresh_interval();
        if let Some(state) = &mut clock.window {
            state.periodic = periodic;
        }
    }
}

fn configure(
    mode: Res<FrameclockMode>,
    settings: Option<ResMut<WinitSettings>>,
    wake: Res<NextFrameWake>,
    mut timer: ResMut<WakeTimer>,
    mut saved: Local<Option<WinitSettings>>,
) {
    let Some(mut settings) = settings else {
        return;
    };
    if *mode != FrameclockMode::OnDemand {
        timer.armed = None;
    }
    let interval = match *mode {
        FrameclockMode::OnDemand => timer.wait(wake.0),
        FrameclockMode::Auto | FrameclockMode::Fixed(_) => mode.fixed().unwrap_or(timer.interval),
        FrameclockMode::Off => {
            if let Some(previous) = saved.take() {
                *settings = previous;
            }
            return;
        }
    };
    saved.get_or_insert_with(|| settings.clone());
    let target = UpdateMode::reactive_low_power(interval);
    if settings.focused_mode != target || settings.unfocused_mode != target {
        *settings = WinitSettings {
            focused_mode: target,
            unfocused_mode: target,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_early_event_preserves_the_armed_timer_and_idle_cancels_it() {
        let mut timer = WakeTimer::default();
        let deadline = timer.start + Duration::from_millis(10);
        assert_eq!(timer.wait(Some(deadline)), Duration::from_millis(10));
        timer.start += Duration::from_millis(4);
        assert_eq!(timer.wait(Some(deadline)), Duration::from_millis(10));
        assert_eq!(timer.wait(None), Duration::MAX);
        assert_eq!(timer.wait(Some(deadline)), Duration::from_millis(6));
        timer.start = deadline;
        assert_eq!(timer.wait(Some(deadline)), Duration::ZERO);
    }

    #[test]
    fn sleeping_runner_routes_text_input_only_to_its_window() {
        let mut app = App::new();
        app.add_message::<WindowEvent>()
            .init_resource::<WinitSettings>()
            .insert_resource(FrameclockMode::OnDemand)
            .add_plugins(FrameclockPlugin);
        let target = app.world_mut().spawn(FramePacing::default()).id();
        let other = app.world_mut().spawn(FramePacing::default()).id();
        app.update();
        let idle = UpdateMode::reactive_low_power(Duration::MAX);
        assert_eq!(app.world().resource::<WinitSettings>().focused_mode, idle);
        app.world_mut().write_message(WindowEvent::Ime(Ime::Commit {
            window: target,
            value: "a".into(),
        }));
        app.update();
        let clock = app.world().get::<FramePacing>(target).unwrap();
        assert_eq!(clock.last_summary().unwrap().demand, FrameDemand::INPUT);
        assert!(
            app.world()
                .get::<FramePacing>(other)
                .unwrap()
                .last_summary()
                .is_none()
        );
        assert_eq!(app.world().resource::<WinitSettings>().focused_mode, idle);
    }

    #[test]
    fn one_plugin_paces_the_runner_and_off_restores_both_modes() {
        let mut app = App::new();
        let original = WinitSettings::desktop_app();
        app.insert_resource(original.clone())
            .add_plugins(FrameclockPlugin);
        app.update();
        let settings = |app: &App| app.world().resource::<WinitSettings>().clone();
        assert_eq!(
            settings(&app).focused_mode,
            UpdateMode::reactive_low_power(DEFAULT_INTERVAL)
        );
        app.insert_resource(FrameclockMode::Fixed(Duration::from_millis(33)));
        app.update();
        assert_eq!(
            settings(&app).unfocused_mode,
            UpdateMode::reactive_low_power(Duration::from_millis(33))
        );
        app.insert_resource(FrameclockMode::Off);
        app.update();
        assert_eq!(settings(&app).focused_mode, original.focused_mode);
        assert_eq!(settings(&app).unfocused_mode, original.unfocused_mode);
    }
}
