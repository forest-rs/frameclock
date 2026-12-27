# Frameclock for Bevy 0.20

Try [Orbital](demo/), an interactive comparison with Bevy Framepace and
stock Bevy. It includes a timing graph and optional Footfall captures.

For a Bevy 0.20 project, use this draft from Git until the adapter ships.

```toml
[dependencies]
bevy_frameclock = { git = "https://github.com/forest-rs/frameclock", branch = "bevy-frameclock" }
```

Add the plugin after Bevy's `DefaultPlugins` to pace native updates.

```rust
use bevy_frameclock::FrameclockPlugin;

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

For manual scheduling attach a clock to a window or an animation root.
See the [compiled example](src/lib.rs) for a full setup.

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

## Observing rendering

Enable the optional `render` feature with Rust 1.97.1 or newer. The same
plugin instruments Bevy's render sub-app if present. Read the last completed
sample in an ordinary main-world system.

```rust
fn inspect(timing: Option<Res<RenderTiming>>) {
    let Some(frame) = timing else { return };
    let extraction = frame.extraction.end - frame.extraction.start;
    let submit = frame.submission.end - frame.submission.start;
    println!("{} {extraction:?} {submit:?} {:?}", frame.sequence, frame.presents);
}
```

Extraction transfers the previous result, which can lag by multiple updates.
Use the sequence to avoid double-counting. Each present request identifies
the main-world window and the plan used for that extraction, if any. The
render graph submission interval includes any work Bevy performs in its
submit set. Readbacks and present calls follow it. A consumed surface
texture indicates a present request. Actual scanout remains unknown.

Clone a sample and check `queue_completed_at()` again on a later update for
wgpu's asynchronous completion notification. This bounds queue completion
from above and includes any delay until the device was polled. The plugin
never waits for the GPU. The CPU summary in `last_summary()` still ends in
`Last` and measures only application work.

Run `./ci/check.sh bevy` with Rust 1.95 and `./ci/check.sh bevy-render`
with Rust 1.97.1 or newer from the parent repository.
