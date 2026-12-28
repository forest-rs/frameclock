# Frameclock for winit 0.30

For a new host, keep a `WindowDriver::default()` per window. The application
owns the event loop, window, renderer and monotonic nanosecond clock.

1. Forward events to `pacing.window_event(&event)`. Request work such as
   `pacing.frames.request(FrameDemand::ANIMATION)` when the UI needs it.
2. On `RedrawRequested`, call `pacing.begin_redraw(window, now)`. If it returns
   a frame, sample at `frame.sample_time()` and use `pacing.frames` to submit
   or discard it. An idle system exposure repaints once. Use
   `pacing.frames.needs_tick()` to skip unsolicited redraws instead.
3. In `about_to_wait`, call `pacing.schedule(window, now, &mut sleep)`
   for every window, then apply the combined control flow once.

A redraw can arrive several times per refresh even on a vsynced surface.
Keep timer pacing unless a display callback regulates frame starts.

## Choosing demand after input

Dispatch the event to the UI first. If nothing changed, there is no extra work
to request. If the change can ride an animation already running at the desired
rate, keep requesting `FrameDemand::ANIMATION`. A second animation request
keeps the queued start time.

Use `FrameDemand::INPUT` for a prompt response, such as a button press in an
idle window or a change that cannot wait for a slow animation. It preempts a
queued animation and can shift the timing of subsequent frames. Promoting
every raw event can disturb smooth animation even for events the UI ignores.

## Migrating an existing host

Replace a standalone pacing-only driver and window timing with `WindowDriver`.
Access them as `pacing.frames` and `pacing.timing`. If a toolkit already owns
its driver or records deferred feedback, keep the existing lower-level API.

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
  `timing.retry_at` to defer the retry. A surface can report occlusion without a
  corresponding window event. Use a longer retry delay in that case and
  reserve `set_occluded(true)` for actual window visibility changes.
- If a toolkit already manages visibility and timers, use
  `Redraw::from_wait` alone. Always compare against the host clock even
  when the UI sampled animation in the future.

See [the complete host](../examples/winit_paced_redraw/src/main.rs).
Nominal monitor rates cannot establish when a frame was displayed.
