# Frameclock and Mediaclock

Display-frame scheduling and media timeline mapping for Rust applications.

| Crate | Responsibility |
| --- | --- |
| [`frameclock`](frameclock/) | Frame demand, scheduling, presentation feedback, and diagnostics |
| [`mediaclock`](mediaclock/) | Mapping host time into media timelines |
| [`frameclock_apple`](frameclock_apple/) | Apple display-link timing |
| [`frameclock_wayland`](frameclock_wayland/) | Wayland clock and presentation timing |
| [`frameclock_windows`](frameclock_windows/) | Windows performance-counter timing |
| [`frameclock_x11`](frameclock_x11/) | X11 Present timing |
| [`frameclock_web`](frameclock_web/) | Browser animation-frame timing |
| [`frameclock_footfall`](frameclock_footfall/) | Frame timing observations for Footfall |

Two unpublished adapters work independently. [winit 0.30](frameclock_winit/)
turns a driver's wake into a redraw or timer and tracks the current monitor
per window. [wgpu 30](frameclock_wgpu/) measures acquisition waits and
reports why a surface failed to provide a texture.
The [Bevy 0.20 prototype](bevy_frameclock/) paces native updates through
Bevy's runner, follows per-window refresh rates and optionally observes
render submission. Its separate workspace uses Rust 1.95 for pacing and
1.97.1 for render timing.

The core clocks work without `std`. Platform adapters provide timing facts;
applications own their event loops, rendering, and presentation surfaces.

Start with the [host loop](frameclock/README.md#a-host-loop). For a timed
present, sample the animation at `frame.sample_time()` and ask the backend
for `frame.plan().requested_present()`. Only a presentation report tells you
when the frame was shown.

## Try it

- `cargo run -p frameclock_simulated` simulates 90 frames with four deliberate
  misses. It needs no display.
- `cargo run -p frameclock_simulated --bin pacing` compares fixed and adaptive
  depth at 60 and 120 Hz. The CSV reports 360 build-start gaps and CPU commit
  overruns per case after 180 warm-up frames. Compare eager redraws,
  refresh-aligned redraws with timers and callback-only starts on the same
  workload. These simulations have no presentation feedback.
- `cargo run -p winit_paced_redraw` demonstrates demand, timers and resize
  handling with synthetic rendering.
- [Render with wgpu 30](examples/wgpu_paced_redraw/) using
  `cargo run --release -p wgpu_paced_redraw`. Add `-- --baseline` to compare
  the same FIFO scene with continuous redraw requests.
- `cargo run -p platform_timing_probe` checks a synthetic Android timeline
  and Vulkan report. [Android](frameclock_android/) and
  [Vulkan](frameclock_vulkan/) are experimental and unpublished.

On macOS with MoltenVK installed at `/opt/homebrew/lib/libMoltenVK.dylib`,
run `./ci/check.sh live` and keep the window visible. The probe separates
surface startup from 120 measured submissions and writes a log and a Footfall
capture under `target/pacing.*/`. Inspect the capture with
`footfall analyze pacing <file.ffcap>`. The opportunities are host timer
wakes. The `VK_GOOGLE_display_timing` events carry the original request and
report in nanoseconds. Match them to frame plans by `frame_index`. The probe
fails if a measured report precedes its request by more than half a refresh
plus 1 µs. Even a passing run can have stutters or miss the learned target.

## Verification

The minimum supported Rust version is **1.88**. CI checks feature combinations,
native platforms, WebAssembly, `no_std`, documentation, spelling, and formatting.
Run `./ci/check.sh host` with stable Rust, Rust 1.88, Taplo, typos and
ripgrep installed. The script selects the adapters for the host OS.
On macOS, `./ci/check.sh cross package` also checks cross-target builds and
verifies the release archives. Install the Rust targets listed in
[`ci/check.sh`](ci/check.sh) first. Each package batch includes `frameclock`
so Cargo can verify the internal dependency before the first publication.

Licensed under Apache-2.0 OR MIT.
