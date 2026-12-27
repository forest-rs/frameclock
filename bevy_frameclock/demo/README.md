# Orbital

A native Bevy 0.20 motion study. Follow seven satellites around an eclipsed
planet and watch the spacing of successive updates. The shader is embedded.
No extra assets or Footfall installation are needed to run the scene.

From the repository root on the `bevy-frameclock` branch, use Rust 1.97.1
or newer and a GPU supported by Bevy. The Linux build uses X11.

```sh
cargo run --release --locked --manifest-path bevy_frameclock/demo/Cargo.toml
```

| Control | Effect |
| --- | --- |
| Drag with the left mouse button | Tilt the orbits. Look for stalls as the pointer changes direction. |
| 1 / 2 / 3 / 4 | Select automatic pacing or a target of 60, 30 or 15 Hz. |
| Space | Pause or resume. With Frameclock, pausing also switches to on-demand updates. |
| Esc | Exit cleanly and finish any capture. |

Each bar is one main-world update interval. The graph shows the last 128
intervals, clips at 50 ms and marks intervals over 25 ms in orange. The rate
is a rolling average. Window events can interrupt a wait. A high update
rate alone says nothing about when the display changed.

## Compare runners

Append `-- framepace` or `-- stock` to the command to run the same scene
with Bevy Framepace or the standard Bevy runner. The default is
`-- frameclock`. Only one plugin sets pacing. All three retain the same
render instrumentation, window size and default presentation mode.
Stock has no rate controls. Pausing the other two comparison modes
freezes the orbits while their runners keep updating.

For repeatable captures, use a fresh directory and one build. This example
uses a POSIX shell.

```sh
out=$(mktemp -d)
for mode in frameclock framepace stock; do
  ORBITAL_SECONDS=15 FRAMECLOCK_CAPTURE="$out/$mode.ffcap" \
    cargo run --release --locked --manifest-path bevy_frameclock/demo/Cargo.toml -- "$mode"
done
echo "$out"
```

At exit each capture prints update, render and present-request counts
plus the number of unfocused and hidden updates. Compare runs only when
focus and visibility match and present requests cover a similar share of
renders. The OS can withhold a surface without reporting occlusion.

Run again in reverse order after warmup. Keep the same display, size,
focus and power settings. Leave input alone for baseline runs. Separately
try dragging, pausing, moving between displays, resizing and restoring a
minimized window. Record your OS, GPU, monitor rates, selected mode and
what happened. Include the capture and the commit from `git rev-parse HEAD`.

If you have the [Footfall CLI](https://github.com/forest-rs/footfall),
run `footfall analyze pacing "$out/frameclock.ffcap" --json`. Inspect
successive `work.start_ns` values for update intervals. Submission points
carry `extract_ns`, `submit_set_ns` and, when available, a window plan
index and `callback_delay_ns`. The callback delay includes time before
wgpu dispatches the notification. Submission times are estimated from the
return of the render system. Final frames can lack feedback at shutdown.
Presentation outcomes remain unknown without display reports.
