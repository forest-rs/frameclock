# Frameclock for wgpu 30

Use the same monotonic clock as the active frame. Keep the choice of backend,
surface configuration and rendering commands in your application.

```rust
let image = frameclock_wgpu::acquire(&surface, now)?;
let commands = encode(&image.output.texture);
let submitted = image.submit(&queue, [commands]);
let reconfigure = submitted.suboptimal;
window.pre_present_notify();
let submission = submitted.present();
```

Pass the result to `driver.submit_frame(frame, submission)`. It includes
the acquisition interval and the instant queue submission returned. Display
time remains unknown. A suboptimal image can be presented before
reconfiguring the surface.

Route acquisition errors to the active frame's owner. If you own the
driver, call `error.discard(&mut driver, frame)` to restore recoverable
demand. Wait for visibility on occlusion, back off on timeout, reconfigure
an outdated surface and recreate a lost one. Resolve validation failures
before requesting more work.

## Migrating from manual submission

The image now retains its clock. Infer `Acquired<C>` at the call site or
use the clock type as its parameter. Replace `queue.submit` and the
following timestamp read with `image.submit`, then call `submitted.present()`.
If your renderer already owns submission, keep using
`image.present(&queue, submitted_at)`. Capture that timestamp before any
pre-present hook.

See the [compiled example](src/lib.rs) and the [rendered FIFO comparison](../examples/wgpu_paced_redraw/).
