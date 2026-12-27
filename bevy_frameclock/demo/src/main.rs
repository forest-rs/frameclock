// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Run the same scene with one pacing owner and common render instrumentation.

mod telemetry;

use std::time::{Duration, Instant};

use bevy::{
    asset::embedded_asset,
    camera::ScalingMode,
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
    sprite::Anchor,
    sprite_render::{Material2d, Material2dPlugin},
};
use bevy_frameclock::{FramePacing, FrameclockMode, FrameclockPlugin};
use bevy_framepace::{FramepacePlugin, FramepaceSettings, Limiter};

#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    Frameclock,
    Framepace,
    Stock,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let owner = match std::env::args().nth(1).as_deref() {
        None | Some("frameclock") => Owner::Frameclock,
        Some("framepace") => Owner::Framepace,
        Some("stock") => Owner::Stock,
        _ => return Err("choose frameclock, framepace or stock".into()),
    };
    let mut app = App::new();
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: format!("Orbital  /  {owner:?}"),
            resolution: (1120, 720).into(),
            ..default()
        }),
        ..default()
    }));
    embedded_asset!(app, "orbit.wesl");
    app.add_plugins((FrameclockPlugin, Material2dPlugin::<Orbit>::default()))
        .insert_resource(owner)
        .add_systems(Startup, setup)
        .add_systems(Update, (controls, animate).chain());
    if owner != Owner::Frameclock {
        app.insert_resource(FrameclockMode::Off);
    }
    if owner == Owner::Framepace {
        app.add_plugins(FramepacePlugin);
    }
    let capture = telemetry::install(&mut app)?;
    let exit = app.run();
    telemetry::save(capture)?;
    if exit.is_error() {
        return Err("Bevy exited with an error".into());
    }
    Ok(())
}

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
struct Orbit {
    #[uniform(0)]
    motion: Vec4,
    #[uniform(1)]
    graph: [Vec4; 32],
}

impl Material2d for Orbit {
    fn fragment_shader() -> ShaderRef {
        "embedded://bevy_frameclock_demo/orbit.wesl".into()
    }
}

#[derive(Component)]
struct Readout;

#[derive(Resource, Default)]
struct Playback {
    paused: bool,
    hz: Option<u32>,
    phase: f64,
    last_sample: Option<f64>,
    tilt: Vec2,
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<Orbit>>,
    owner: Res<Owner>,
) {
    commands.init_resource::<Playback>();
    commands.spawn((
        Camera2d,
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::AutoMin {
                min_width: 1120.,
                min_height: 720.,
            },
            ..OrthographicProjection::default_2d()
        }),
    ));
    commands.spawn((
        Mesh2d(meshes.add(Rectangle::new(4096., 4096.))),
        MeshMaterial2d(materials.add(Orbit {
            motion: Vec4::ZERO,
            graph: [Vec4::ZERO; 32],
        })),
    ));
    let mint = Color::srgb(0.44, 0.94, 0.85);
    let dim = Color::srgb(0.63, 0.71, 0.84);
    let mut label = |value: &str, x, y, size, color, anchor| {
        commands
            .spawn((
                Text2d::new(value),
                TextFont {
                    font_size: FontSize::Px(size),
                    ..default()
                },
                TextColor(color),
                anchor,
                Transform::from_xyz(x, y, 1.0),
            ))
            .id()
    };
    label(
        "ORBITAL",
        -514.,
        303.,
        34.,
        Color::WHITE,
        Anchor::CENTER_LEFT,
    );
    label(
        "MOTION STUDY   /   01",
        -513.,
        269.,
        13.,
        mint,
        Anchor::CENTER_LEFT,
    );
    label(
        &format!("{:?}    /    BEVY 0.20", *owner).to_uppercase(),
        510.,
        305.,
        15.,
        mint,
        Anchor::CENTER_RIGHT,
    );
    let readout = label("", 510., 272., 19., Color::WHITE, Anchor::CENTER_RIGHT);
    label(
        "UPDATE INTERVAL   /   128 SAMPLES",
        -514.,
        -226.,
        12.,
        dim,
        Anchor::CENTER_LEFT,
    );
    label("0 - 50 ms", 510., -226., 12., dim, Anchor::CENTER_RIGHT);
    let keys = if *owner == Owner::Stock {
        "STOCK RUNNER"
    } else {
        "1  AUTO     2  60 Hz     3  30 Hz     4  15 Hz"
    };
    label(keys, -514., -320., 14., dim, Anchor::CENTER_LEFT);
    label(
        "DRAG  TILT     SPACE  PAUSE     ESC  EXIT",
        510.,
        -320.,
        14.,
        dim,
        Anchor::CENTER_RIGHT,
    );
    commands.entity(readout).insert(Readout);
}

fn controls(
    keys: Res<ButtonInput<KeyCode>>,
    owner: Res<Owner>,
    mut mode: ResMut<FrameclockMode>,
    mut limiter: Option<ResMut<FramepaceSettings>>,
    mut play: ResMut<Playback>,
    mut exit: MessageWriter<AppExit>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        exit.write(AppExit::Success);
    }
    if keys.just_pressed(KeyCode::Space) {
        play.paused = !play.paused;
        play.last_sample = None;
    }
    if *owner == Owner::Stock {
        return;
    }
    for (key, hz) in [
        (KeyCode::Digit1, None),
        (KeyCode::Digit2, Some(60)),
        (KeyCode::Digit3, Some(30)),
        (KeyCode::Digit4, Some(15)),
    ] {
        if keys.just_pressed(key) {
            play.hz = hz;
        }
    }
    if keys.get_just_pressed().next().is_none() {
        return;
    }
    let hz = play.hz.map(f64::from);
    if let Some(settings) = &mut limiter {
        settings.limiter = hz.map_or(Limiter::Auto, Limiter::from_framerate);
    } else {
        *mode = if play.paused {
            FrameclockMode::OnDemand
        } else if let Some(hz) = hz {
            FrameclockMode::Fixed(Duration::from_secs_f64(1.0 / hz))
        } else {
            FrameclockMode::Auto
        };
    }
}

#[derive(Default)]
struct Graph {
    previous: Option<Instant>,
    readout: Option<Instant>,
}

fn animate(
    window: Single<(&Window, Option<&FramePacing>)>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut play: ResMut<Playback>,
    mut materials: ResMut<Assets<Orbit>>,
    mut text: Single<&mut Text2d, With<Readout>>,
    time: Res<Time<Real>>,
    mut graph: Local<Graph>,
) {
    let (window, clock) = *window;
    if mouse.pressed(MouseButton::Left)
        && let Some(pos) = window.cursor_position()
    {
        play.tilt = (pos / window.size() - Vec2::splat(0.5)) * Vec2::new(1.5, 0.4);
    }
    let sample = match clock {
        Some(clock) => clock.plan().map(|p| p.sample_time.ticks() as f64 * 1e-9),
        None => Some(time.elapsed_secs_f64()),
    };
    if !play.paused
        && let Some(sample) = sample
        && let Some(previous) = play.last_sample.replace(sample)
    {
        play.phase += sample - previous;
    }
    let Some((_, orbit)) = materials.iter_mut().next() else {
        return;
    };
    let now = Instant::now();
    let interval = graph
        .previous
        .replace(now)
        .map_or(0., |previous| (now - previous).as_secs_f32() * 1000.);
    orbit.motion = Vec4::new(play.phase as f32, play.tilt.x, play.tilt.y, 0.);
    for i in 0..127 {
        orbit.graph[i / 4][i % 4] = orbit.graph[(i + 1) / 4][(i + 1) % 4];
    }
    orbit.graph[31].w = interval;
    if (play.paused && play.is_changed())
        || graph
            .readout
            .is_none_or(|at| now - at > Duration::from_millis(200))
    {
        let mean = orbit.graph.iter().map(|v| v.element_sum()).sum::<f32>()
            / orbit
                .graph
                .iter()
                .flat_map(|v| v.to_array())
                .filter(|&v| v > 0.0)
                .count()
                .max(1) as f32;
        let state = if play.paused {
            "PAUSED".to_owned()
        } else if let Some(rate) = play.hz {
            format!("{rate} Hz")
        } else {
            "AUTO".to_owned()
        };
        text.0 = format!("{state}   /   {:.1} updates/s", 1000.0 / mean.max(0.1));
        graph.readout = Some(now);
    }
}
