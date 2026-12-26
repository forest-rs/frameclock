# Frameclock for Bevy 0.20

This native prototype paces selected application systems. It uses only
`bevy_app`, `bevy_ecs` and `frameclock`. It has its own Rust 1.95 workspace
so that the core crates can continue to build with Rust 1.88.

Add the plugin and attach a `FramePacing` component to each window you
want to pace. See the [compiled example](src/lib.rs) for a full setup.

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
