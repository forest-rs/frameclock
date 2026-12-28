# Render with wgpu 30

Run the same animated scene with a Frameclock driver per window or with
continuous redraw requests. Both use FIFO and request a maximum frame latency
of two. The renderer uses the native Metal, Vulkan or DX12 backend.

```sh
cargo run --release -p wgpu_paced_redraw
cargo run --release -p wgpu_paced_redraw -- --baseline
```

Move the pointer to position the white ring. Scroll to zoom. Space pauses
animation and lets the loop sleep until input arrives. Up and Down change
synthetic CPU work by 1 ms per frame (0–50 ms). Right and Left double and
halve the shader's orbit count (1–256). Try `--pair` to open two windows,
then pause one or move it to a different monitor.

## Follow one frame

1. In [main.rs](src/main.rs), `View::request` records the reason to draw.
   `View::schedule` uses [frameclock_winit](../../frameclock_winit/) to
   read the driver's decision. The event loop requests due
   redraws and sleeps until the earliest remaining timer across windows.
2. `View::redraw` offers the monitor's nominal refresh period, falling back
   to 60 Hz when unavailable. A ready frame supplies the animation sample.
   The baseline samples the host clock at build start.
3. [frameclock_wgpu](../../frameclock_wgpu/) times acquisition. After
   [encoding](src/renderer.rs), the adapter submits commands and timestamps
   the return from the queue. Run the window hook, then present. The adapter
   attaches the measured wait to the submission. A timeout backs off one
   refresh. Surface occlusion retries after 250 ms. A hidden window sleeps
   until winit reports it visible again, which also clears the retry delay.
   An outdated surface gets a new configuration and a lost surface gets a
   new renderer.

## Compare host timing

```sh
cargo run --release -p wgpu_paced_redraw -- --frames 360 --work-ms 6 > paced.csv
cargo run --release -p wgpu_paced_redraw -- --frames 360 --work-ms 6 --baseline > fifo.csv
```

Keep the same monitor, window size, workload and foreground visibility.
Repeat in both orders. Each window closes after the requested number of
successful submissions. The CSV uses nanoseconds from each window's own
clock. Compare successive `start_ns` values within a window, separate the
first render, and subtract `requested_ns` from `acquired_ns` to measure
acquisition stalls. `submitted_ns` records return from queue submission.
These measurements cannot establish GPU completion, actual display time or
input-to-display latency.
