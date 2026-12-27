# Frameclock for Bevy 0.20

Add the plugin after Bevy's `DefaultPlugins` to pace native updates.

```rust
app.add_plugins(FrameclockPlugin);
```

The default `winit` feature uses Bevy's reactive runner. Both focused and
unfocused windows respond to window input and user events. The interval is a
target. Input and OS redraws may wake Bevy earlier. Vsync stays under app
control. Change the `FrameclockMode` resource at runtime to select
`Auto`, `Fixed(Duration::from_secs_f64(1.0 / 30.0))`, `OnDemand` or `Off`.

Choose `OnDemand` for an editor or viewer that can stop updating when idle.
The runner consumes `NextFrameWake` and waits indefinitely when it is empty.
Keyboard, pointer, touch, text and resize events request work on the affected
clock. A user event can also wake the app via Bevy's `EventLoopProxyWrapper`.
Use `Auto` for ongoing gameplay. An idle app suspends simulation and timers
too, including any system you might otherwise use to resume animation.

**Migration from the original draft** — Use `default-features = false` for
the original ECS-only dependency set and custom runner. Use `FrameclockMode::Off`
to keep existing `WinitSettings`. The adapter has its own Rust 1.95 workspace.

## Windows and displays

The plugin adds a `FramePacing` component to each window before planning.
`Auto` drives the runner at the fastest visible window's nominal rate.
Each automatic window requests animation at its own rate. The plugin
tracks display changes and falls back to 60 Hz for unknown or invalid rates.
`Fixed` applies one interval to the runner and automatic windows.
`OnDemand` requests an initial frame and waits for work thereafter.
Hidden or occluded automatic clocks retain demand until visible.

Check `is_automatic()` and `refresh_interval()` to inspect a clock.
Supplying your own component or calling `set_refresh_interval` takes over
its demand and rate. Remove the component to return to automatic tracking.
Turning the plugin off removes automatic clocks and keeps explicit ones.

## Selective updates

For manual scheduling attach a clock to a window or an animation root. See the [compiled example](src/lib.rs) for a full setup.

```rust
app.add_plugins(FrameclockPlugin)
   .add_systems(Update, animate.in_set(FrameclockSystems::Update));

let mut pacing = FramePacing::default();
pacing.request(FrameDemand::ANIMATION);
commands.entity(window).insert(pacing);
```

- Use `FramePacing::new(interval)` for a known nominal interval. The
  default is 60 Hz. Call `set_refresh_interval` on a display change.
- Request demand from input systems before `FrameclockSystems::Begin` in
  `PreUpdate`. Discrete input can interrupt a pending animation timer.
- During `Update`, check `plan()` on each component. Sample visuals at
  `plan.sample_time` and request animation again only while it continues.
  The set skips work when no entity is ready. Leave input, network processing
  and fixed-step simulation outside the set.
- In `Last`, `FrameclockSystems::Finish` records the end of main-world work.
  Inspect `last_summary()` for CPU timing. A custom runner can combine the
  absolute instant in `NextFrameWake` with its own input and timer sources.
  An immediate wake can be needed to plan a newly requested frame.

The default runner still drives updates and rendering. A sleeping custom
runner needs its own way to wake for new input. This prototype does not
control the swapchain or observe extraction, GPU completion or display time.

Run `./ci/check.sh bevy` from the parent repository with Rust 1.95 or newer.
