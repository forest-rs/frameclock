# Frameclock for winit 0.30

Prototype for hosts using a monotonic nanosecond clock. Keep one
`WindowTiming::default()` next to each `FrameDriver`. The application
still owns the event loop, UI timers and the decision to animate.

- In `window_event`, call `driver.request(timing.reduce(&event))` before
  dispatch. This replaces manual occlusion forwarding, visibility recovery
  and asynchronous resize and scale-change requests. Keep surface resizing
  and input dispatch in the host. A synchronous resize can consume the
  event immediately and ignore its demand.
- On `RedrawRequested`, pass `timing.opportunity(window, now)` to
  `driver.begin_frame` when it returns `Some`. Skip a hidden or empty window.
- In `about_to_wait`, start with `ControlFlow::Wait` or your application timer.
  For each window call
  `timing.redraw(window, now, driver.next_frame_wake()).apply(window, &mut sleep)`.
  Set the event loop's control flow once, after visiting every window.
- For a transient acquisition failure, restore demand and use
  `timing.retry_at` to defer the retry. A surface reporting occlusion can
  call `timing.set_occluded(true)` until winit reports visibility.
- If a toolkit already manages visibility and timers, use
  `Redraw::from_wait` alone. Always compare against the host clock even
  when the UI sampled animation in the future.

See [the complete host](../examples/winit_paced_redraw/src/main.rs).
Nominal monitor rates cannot establish when a frame was displayed.
