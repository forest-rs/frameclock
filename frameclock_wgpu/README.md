# Frameclock for wgpu 30

This prototype measures acquisition using the caller's clock. The application
selects wgpu backends, owns surface configuration and submits render commands.

1. Call `acquire(&surface, now)` after Frameclock hands you an active frame.
2. Draw into `image.output.texture`. Capture the time immediately after
   queue submission and run any window pre-present hook.
3. Pass `image.present(&queue, submitted_at)` to `driver.submit_frame`.
   The returned facts identify the buffer wait and leave actual display
   time unknown. A suboptimal image can be presented before reconfiguration.

On failure call `error.discard(&mut driver, frame)`. This restores demand
for recoverable errors. Gate the next redraw until visibility returns for
occlusion, back off on timeout, reconfigure an outdated surface and recreate
a lost surface. Resolve validation failures before requesting more work.

See the [rendered FIFO comparison](../examples/wgpu_paced_redraw/).
