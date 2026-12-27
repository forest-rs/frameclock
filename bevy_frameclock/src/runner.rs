// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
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
    /// Return control to the previous winit settings. Explicit clocks keep working.
    Off,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<FrameclockMode>()
        .add_systems(Last, configure.after(FrameclockSystems::Finish));
}

fn configure(
    mode: Res<FrameclockMode>,
    settings: Option<ResMut<WinitSettings>>,
    mut saved: Local<Option<WinitSettings>>,
) {
    let Some(mut settings) = settings else {
        return;
    };
    let interval = match *mode {
        FrameclockMode::Auto => DEFAULT_INTERVAL,
        FrameclockMode::Fixed(period) => {
            period.clamp(Duration::from_millis(1), Duration::from_millis(250))
        }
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
