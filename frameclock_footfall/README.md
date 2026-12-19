<div align="center">

# Frameclock Footfall

**Records `frameclock`'s frame timing in Footfall traces.**

</div>

`frameclock_footfall` turns what a `FrameDriver` learns about each frame into
[Footfall](https://github.com/forest-rs/footfall) observations. A trace can
then say which frames missed the display, by how much, and what their work did
differently.

The crate is `no_std`. Its recorder holds only the clock mapping and the
stream and context identifiers.
Without an installed Footfall backend every call does nothing.

## Core Flow

```text
platform tick       -> Recorder::sync(now)
FrameOpportunity    -> Recorder::opportunity(&opportunity)
                    -> FrameDriver::begin_frame(opportunity)
FrameBeginResult::Ready(frame)
                    -> Recorder::begin_frame(&frame)
                    -> build frame
                    -> Recorder::end_frame(&frame)
                    -> FrameDriver::submit_frame() / report_frame() / ...
FrameTimingSummary  -> Recorder::record(&summary)
```

Record every opportunity the platform offers, including those at which no
frame starts. A frame whose hints start it at a tick is recorded as
scheduled to begin at the first opportunity from its `frame_start`, so
Footfall can tell a frame the program started late from one whose tick the
platform skipped, and count the ticks skipped.

Pass every summary the driver returns, including the ones that arrive frames
later from `report_frame` or `FrameBegin::resolved_feedback`. Frame points
carry the frame's number, so they find their frame whenever they arrive. The
summary is the only source of frame points: the plan's deadline and target are
known at begin, but recording them then would only duplicate it.

## What Is Recorded

| `FrameTimingSummary` | Footfall |
| --- | --- |
| `frame_index` | the number on the frame markers and every frame point, in the recorder's `FrameStream` |
| `frame_start`, `starts_at_tick` | `FramePointKind::Scheduled`, beginning at `BeginsAt::Opportunity` for a frame that starts at a tick, otherwise `BeginsAt::Time` |
| `predicted_present` | `FramePointKind::Predicted`, with a `presentation_timing` arg |
| `commit_deadline` | `FramePointKind::Deadline` |
| `target_present` | `FramePointKind::Target` |
| `sample_time` | `FramePointKind::Sampled` |
| `buffer_wait` | observed `BufferRequested` and `BufferAcquired` points |
| `submitted_at` | `FramePointKind::Submitted`, observed, with a `work_ns` arg when reported |
| `expected_present` | `FramePointKind::Expected` |
| `actual_present` | `FramePointKind::Presented`, observed for `ActualPresent` and estimated otherwise |
| `drop_reason` | `FramePointKind::Dropped`, with the matching `DropReason` |
| `frame_interval`, `pipeline_depth`, `present_latency`, `held_back`, `synchronous` | a `FramePlan`: its interval, depth, latency allowance, a `HoldReason::DrainQueue` hold, and a synchronous kind, with `safety_margin_ns` as an arg |
| `work` | also the `frameclock_submission_work` histogram, in nanoseconds |

For captures made with earlier Git revisions, scheduler fields were arguments
on individual points. Read the typed plan with `FramePacing::plan()` for new
captures and handle `None` for older ones.

The plan carries the frame's number, rather than living in gauges set when the
summary arrives, which may be frames later, so it describes the frame it was
planned for. Footfall's analysis judges the frame by it: the cadence it meant,
a frame held back to drain the queue, a resize frame presented outside pacing,
and the depth or allowance behind a lasting change in latency.
`FramePacing::plan` returns it. A synchronous frame records no prediction,
deadline, or target, since it was not paced.

A program with several frame drivers, such as one per window, gives each
recorder its own stream with `Recorder::with_stream`, and a recreated driver,
whose frame indices start again, a new generation of it.

Every drop is recorded with its reason, including frames the host discarded
or superseded itself. Footfall's analysis keeps those out of its miss counts,
while still counting the work they wasted. `NotPresented` stays
`DropReason::NotPresented`, a miss: frameclock does not say whether a later
frame replaced the frame or it was lost.

Frame points stay in host ticks under `HOST_CLOCK`, with the platform
adapter's timebase as the tick period. Footfall's analysis converts them
through the clock syncs `Recorder::sync` records, and `Trace::pacing` judges
each frame on time, late, dropped, skipped, or submitted late from them.
`Pacing::prediction_error` compares the predicted, target, and expected times
with when frames were shown.

## Several windows in one capture

All recorders share `HOST_CLOCK`. If the windows already read the same clock
from the same origin, give each a stream and use its timestamps unchanged.
If each window starts its own elapsed timer, align its zero to a common
monotonic origin chosen before the first window opened.

```rust
use footfall_core::FrameStream;
use frameclock::{HostTime, time::Timebase};
use frameclock_footfall::Recorder;

// This window opened 250 ms after the process clock started.
let recorder = Recorder::new(Timebase::NANOS)
    .with_stream(FrameStream::new(2))
    .with_clock_anchor(HostTime(0), HostTime(250_000_000));
let reading = recorder.reading(HostTime(1_000_000)).unwrap();
assert_eq!(reading.ticks(), 251_000_000);
```

The two anchor readings must describe one instant at the same tick rate.
Keep the original recorder for late reports from a retired driver. Give
the replacement its own anchor and stream generation.

**Migration.** If the host translates timestamps by hand, replace that
conversion with one anchor per driver. Pass local readings to `sync` and
the original opportunities and summaries to `opportunity` and `record`.
This also translates both buffer acquisition timestamps. Intervals, work
durations and safety margins stay unchanged. Use `reading` for the host
half of a GPU clock pair. Readings outside the shared clock's range
return `None` and the recorder omits those timestamps.

## Footfall Version

Use Footfall 0.2 for both recording and analysis. The recorder and the
installed backend must share one copy of `footfall_core`. Check for duplicate
versions with `cargo tree -d` if a trace has no frame events.

## Minimum Supported Rust Version (MSRV)

This crate has been verified to compile with **Rust 1.88** and later.

## License

Licensed under either of

- Apache License, Version 2.0, or
- MIT license,

at your option.
