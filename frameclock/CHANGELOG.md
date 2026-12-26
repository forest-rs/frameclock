# Changelog

## [Unreleased]

### Added

- Pace repeated redraws from a monotonic clock, start the first animation
  immediately and count skipped callbacks toward the selected cadence.
- Limit extra adaptive lookahead on pacing-only timers to the work margin
  that exceeds the current budget.
- Schedule display work from demand, refresh constraints and presentation
  evidence with a retained driver or a low-level scheduler.
- Use `FrameDriver::next_frame_wake` to choose between requesting a redraw,
  setting a timer and sleeping until new work arrives.
- Adapt cadence and pipeline depth, account for buffer waits and drain
  persistent queues. Handle synchronous resize outside pacing.
- Inspect typed frame summaries. See [migration notes](README.md#migration-notes)
  for changes since the pre-release Git versions.

[Unreleased]: https://github.com/forest-rs/frameclock/commits/main
