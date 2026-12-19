// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Records `frameclock`'s frame timing in Footfall traces.
//!
//! [`Recorder`] turns what [`FrameDriver`](frameclock::FrameDriver) knows
//! about each frame into Footfall observations, so a trace can say which
//! frames missed the display, by how much, and what their work did
//! differently:
//!
//! - [`Recorder::opportunity`] records each frame opportunity the platform
//!   offers, whether or not a frame starts at it, so analysis can tell a
//!   frame the platform made wait from one the program started late.
//! - [`Recorder::begin_frame`] and [`Recorder::end_frame`] delimit the frame's
//!   CPU work with Footfall frame markers numbered by frameclock's frame
//!   index.
//! - [`Recorder::record`] turns each [`FrameTimingSummary`] into frame points:
//!   when the frame was to start, and whether it waited for a tick or a
//!   wake, the platform's prediction, the commit deadline with the scheduler
//!   state the plan was made with, the target, sample, and expected present
//!   times, when the frame was submitted, and when it was shown, or that it
//!   never was and why.
//! - [`Recorder::sync`] records the host clock against Footfall's own, so
//!   analysis can place those times.
//!
//! Frame points stay in frameclock's host ticks on the wire, under
//! [`HOST_CLOCK`] and the platform adapter's [`Timebase`]. Footfall analysis
//! converts them, and `Trace::pacing` judges each frame from them.
//!
//! A summary often arrives frames after the frame's work, when the display
//! reports back. That is fine: frame points and the frame's plan carry the
//! frame's number, so they describe the frame they belong to whenever they
//! are recorded.
//!
//! # Example
//!
//! ```
//! use frameclock::{
//!     Duration, FrameBeginResult, FrameDemand, FrameDriver, FrameOpportunity,
//!     FrameSubmission, HostTime, OutputId, SchedulerConfig, time::Timebase,
//! };
//! use frameclock_footfall::Recorder;
//!
//! // Use the platform adapter's timebase, such as `frameclock_apple::timebase()`.
//! let timebase = Timebase::NANOS;
//! let recorder = Recorder::new(timebase);
//! let mut driver = FrameDriver::new(SchedulerConfig::pacing_only(timebase));
//! driver.request(FrameDemand::ANIMATION);
//!
//! let now = HostTime(1_000_000);
//! recorder.sync(now);
//! let opportunity = FrameOpportunity::pacing_only(now, Duration(16_666_667), OutputId(0));
//! recorder.opportunity(&opportunity);
//! let begin = driver.begin_frame(opportunity);
//! if let Some(summary) = &begin.resolved_feedback {
//!     recorder.record(summary);
//! }
//! if let FrameBeginResult::Ready(frame) = begin.result {
//!     recorder.begin_frame(&frame);
//!     // Build and submit the frame.
//!     recorder.end_frame(&frame);
//!     let submit = driver.submit_frame(frame, FrameSubmission::new(HostTime(2_000_000), None));
//!     if let Some(summary) = &submit.summary {
//!         recorder.record(summary);
//!     }
//! }
//! ```
//!
//! Without an installed Footfall backend every call does nothing.

#![no_std]

use footfall_core::{
    Args, BeginsAt, ClockDesc, ClockReading, ContextHandle, CounterDesc, DropReason, FrameNumber,
    FramePlan, FramePoint, FramePointKind, FrameStream, HoldReason, TickPeriod, TimingBasis, Unit,
};
use frameclock::diagnostics::{DiagnosticsSink, FrameDropReason, FrameTimingBasis};
use frameclock::time::Timebase;
use frameclock::timing::PresentationTiming;
use frameclock::{ActiveFrame, FrameOpportunity, FrameTimingSummary, HostTime};

/// The clock frameclock's [`HostTime`] values are read from: Mach absolute
/// time on Apple platforms, `QueryPerformanceCounter` on Windows, the clock
/// the Wayland or X11 adapter selected on Linux (usually `CLOCK_MONOTONIC`),
/// and `performance.now()` on the web. Feed [`Recorder::sync`] from that same
/// clock.
///
/// Every frame point a [`Recorder`] emits is a reading of this clock. Use it
/// for other host-clock readings too, such as the host half of a GPU
/// timestamp pair, via [`Recorder::reading`]. All recorders in a capture
/// must agree on the tick period and origin of this clock.
pub static HOST_CLOCK: ClockDesc = ClockDesc::new("frameclock host");

static SUBMISSION_WORK: CounterDesc = CounterDesc::new("frameclock_submission_work", Unit::Nanos);
/// Footfall's name for why frameclock dropped a frame.
const fn drop_reason(reason: FrameDropReason) -> DropReason {
    match reason {
        FrameDropReason::Discarded => DropReason::Discarded,
        FrameDropReason::Superseded => DropReason::Superseded,
        FrameDropReason::MissedDeadline => DropReason::MissedDeadline,
        FrameDropReason::SurfaceUnavailable => DropReason::SurfaceUnavailable,
        FrameDropReason::OutputUnavailable => DropReason::OutputUnavailable,
        FrameDropReason::NotPresented => DropReason::NotPresented,
    }
}

/// How frameclock says the platform's predicted present time should be
/// read, as the `presentation_timing` arg on a predicted point.
const fn presentation_timing(timing: PresentationTiming) -> &'static str {
    match timing {
        PresentationTiming::Predictive => "predictive",
        PresentationTiming::Estimated => "estimated",
        PresentationTiming::PacingOnly => "pacing only",
    }
}

/// Records one [`FrameDriver`](frameclock::FrameDriver)'s frames in Footfall.
///
/// Construct it with the [`Timebase`] of the platform adapter whose
/// [`HostTime`] values the driver uses. A recorder has no mutable state.
/// Give each driver its own [stream](Self::with_stream). If their clocks
/// start at different instants, [align them](Self::with_clock_anchor).
///
/// It also implements [`DiagnosticsSink`] for integrations that call the
/// scheduler directly: it records each
/// [`on_frame_timing_summary`](DiagnosticsSink::on_frame_timing_summary).
#[derive(Clone, Copy, Debug)]
pub struct Recorder {
    timebase: Timebase,
    context: ContextHandle,
    stream: FrameStream,
    // A difference between two u64 readings can exceed i64 in either direction.
    offset: i128,
}

impl Recorder {
    /// Creates a recorder for host times in `timebase`.
    #[must_use]
    pub const fn new(timebase: Timebase) -> Self {
        Self {
            timebase,
            context: ContextHandle::ROOT,
            stream: FrameStream::DEFAULT,
            offset: 0,
        }
    }

    /// Aligns this driver's local timestamps with the shared [`HOST_CLOCK`].
    ///
    /// Pass two readings of the same instant, one in the driver's time
    /// coordinates and one in the capture's shared host coordinates. Both
    /// must count ticks of the same clock at the same rate. This replaces
    /// the previous offset. It cannot compensate for drift between clocks.
    ///
    /// Keep passing local times to every recorder method, including
    /// [`sync`](Self::sync). The recorder translates absolute timestamps,
    /// including those in delayed reports, and leaves durations unchanged.
    /// Choose a shared origin early enough for every event. A timestamp
    /// outside the shared clock's `u64` range is omitted.
    #[must_use]
    pub const fn with_clock_anchor(mut self, local: HostTime, shared: HostTime) -> Self {
        self.offset = shared.ticks() as i128 - local.ticks() as i128;
        self
    }

    /// Converts a local timestamp to a shared host reading, for example
    /// for the host half of a GPU clock pair. Returns `None` if the reading
    /// precedes the shared origin or exceeds the clock's range.
    #[must_use]
    pub fn reading(&self, at: HostTime) -> Option<ClockReading> {
        let ticks = u64::try_from(i128::from(at.ticks()) + self.offset).ok()?;
        Some(ClockReading::new(&HOST_CLOCK, ticks, self.period()))
    }

    /// Returns this recorder, numbering frames in `stream`, such as one per
    /// window or surface when a program runs several frame drivers. Give a
    /// recreated driver, whose frame indices start again, a new generation
    /// of its stream.
    #[must_use]
    pub const fn with_stream(mut self, stream: FrameStream) -> Self {
        self.stream = stream;
        self
    }

    /// Returns the frame stream frames are numbered in.
    #[must_use]
    pub const fn stream(&self) -> FrameStream {
        self.stream
    }

    /// Returns this recorder, emitting frame markers and the submission-work
    /// histogram under `context`, such as the window or surface the driver
    /// paces.
    #[must_use]
    pub const fn with_context(mut self, context: ContextHandle) -> Self {
        self.context = context;
        self
    }

    /// Returns how long one host tick lasts, as Footfall records it.
    #[must_use]
    pub const fn period(&self) -> TickPeriod {
        TickPeriod::new(self.timebase.numer(), self.timebase.denom())
    }

    /// Returns the context frame markers and the histogram are emitted under.
    #[must_use]
    pub const fn context(&self) -> ContextHandle {
        self.context
    }

    /// Records that the host clock reads `now`.
    ///
    /// Read the host clock and call this right away, such as at the start
    /// of each frame. Footfall converts every host time through these syncs,
    /// so frame points recorded before the first one cannot be placed until
    /// it arrives, and analysis reports them as unplaced.
    pub fn sync(&self, now: HostTime) {
        if let Some(reading) = self.reading(now) {
            footfall_core::clock_sync(reading);
        }
    }

    /// Records a frame opportunity the platform offered, at its tick's time
    /// and with its tick's refresh interval, in the recorder's
    /// [`stream`](Self::stream).
    ///
    /// Call it with every opportunity passed to
    /// [`FrameDriver::begin_frame`](frameclock::FrameDriver::begin_frame),
    /// including those at which no frame starts. A frame that
    /// [starts at a tick](frameclock::PresentHints::starting_at_tick) is
    /// judged against them: begun at the first opportunity from its start,
    /// or late, and if that opportunity came later than its tick's interval
    /// said it would, made late by the platform.
    pub fn opportunity(&self, opportunity: &FrameOpportunity) {
        let tick = &opportunity.tick;
        let Some(time) = self.reading(tick.now) else {
            return;
        };
        let mut offered = footfall_core::FrameOpportunity::at(
            self.stream,
            time.clock(),
            time.period(),
            time.ticks(),
        )
        .with_args(Args::none().with("output", tick.output.0));
        if let Some(interval) = tick.refresh_interval {
            offered = offered.with_interval(interval.ticks());
        }
        footfall_core::frame_opportunity(&offered);
    }

    /// Marks the start of `frame`'s CPU work, numbered by its frame index.
    ///
    /// Call it once [`FrameDriver::begin_frame`](frameclock::FrameDriver::begin_frame)
    /// returns the frame ready.
    pub fn begin_frame(&self, frame: &ActiveFrame) {
        footfall_core::frame_begin_numbered(self.number(frame.plan().frame_index), self.context);
    }

    /// Marks the end of `frame`'s CPU work.
    ///
    /// Call it just before handing the frame to
    /// [`FrameDriver::submit_frame`](frameclock::FrameDriver::submit_frame) or
    /// [`FrameDriver::discard_frame`](frameclock::FrameDriver::discard_frame),
    /// so a frame whose work ends after its commit deadline shows as submitted
    /// late.
    pub fn end_frame(&self, frame: &ActiveFrame) {
        footfall_core::frame_end_numbered(self.number(frame.plan().frame_index), self.context);
    }

    /// Records what `summary` says about its frame.
    ///
    /// Pass every summary the driver returns: from
    /// [`submit_frame`](frameclock::FrameDriver::submit_frame),
    /// [`report_frame`](frameclock::FrameDriver::report_frame),
    /// [`FrameBegin::resolved_feedback`](frameclock::FrameBegin::resolved_feedback),
    /// [`FrameBeginResult::Expired`](frameclock::FrameBeginResult::Expired), and
    /// [`discard_frame`](frameclock::FrameDriver::discard_frame).
    ///
    /// Each frame gets a frame point for every time frameclock knows, all in
    /// host ticks and numbered in the recorder's [`stream`](Self::stream):
    ///
    /// | Summary field | Frame point | Basis | Args |
    /// | --- | --- | --- | --- |
    /// | `frame_start`, `starts_at_tick` | [`Scheduled`](FramePointKind::Scheduled), beginning at an [`Opportunity`](BeginsAt::Opportunity) or the [`Time`](BeginsAt::Time) | | |
    /// | `predicted_present` | [`Predicted`](FramePointKind::Predicted) | | `presentation_timing` |
    /// | `commit_deadline` | [`Deadline`](FramePointKind::Deadline) | | |
    /// | `target_present` | [`Target`](FramePointKind::Target) | | |
    /// | `sample_time` | [`Sampled`](FramePointKind::Sampled) | | |
    /// | `buffer_wait.requested` | [`BufferRequested`](FramePointKind::BufferRequested) | observed | |
    /// | `buffer_wait.acquired` | [`BufferAcquired`](FramePointKind::BufferAcquired) | observed | |
    /// | `submitted_at` | [`Submitted`](FramePointKind::Submitted) | observed | `work_ns`, when reported |
    /// | `expected_present` | [`Expected`](FramePointKind::Expected) | | |
    /// | `actual_present` | [`Presented`](FramePointKind::Presented) | observed for `ActualPresent`, otherwise estimated | |
    /// | `drop_reason` | [`Dropped`](FramePointKind::Dropped), with the matching [`DropReason`] | | |
    ///
    /// What the scheduler decided for the frame goes in a [`FramePlan`],
    /// so it stays with that frame however late the summary arrives:
    /// `frame_interval` as its interval, `pipeline_depth` as its depth,
    /// `present_latency` as its latency allowance, `held_back` as a hold to
    /// [drain the queue](HoldReason::DrainQueue), and
    /// [`synchronous`](FrameTimingSummary::synchronous) as its kind, with
    /// `safety_margin_ns` as an arg. A synchronous frame, such as one for a
    /// window resize, was presented when the platform asked for it, outside
    /// pacing, so it records no prediction, deadline, or target either.
    ///
    /// Every drop is recorded with its reason, including frames the host
    /// discarded or superseded itself; Footfall's analysis counts only some
    /// reasons as misses. `NotPresented` stays
    /// [`DropReason::NotPresented`]: frameclock does not say whether a later
    /// frame replaced it.
    ///
    /// The submission work, when reported, also goes to the
    /// `frameclock_submission_work` histogram, in nanoseconds, under
    /// [`context`](Self::context).
    pub fn record(&self, summary: &FrameTimingSummary) {
        let number = self.number(summary.frame_index);
        let begins_at = if summary.starts_at_tick {
            BeginsAt::Opportunity
        } else {
            BeginsAt::Time
        };
        let point = |kind, at, basis, args| {
            if let Some(time) = self.reading(at) {
                footfall_core::frame_point(
                    &FramePoint::at(number, kind, time.clock(), time.period(), time.ticks())
                        .with_basis(basis)
                        .with_args(args),
                );
            }
        };
        let planned = |kind, at| point(kind, at, TimingBasis::Unknown, Args::none());
        planned(FramePointKind::Scheduled(begins_at), summary.frame_start);
        footfall_core::frame_plan(&self.plan(number, summary));
        // A synchronous frame was presented when the platform asked for it,
        // outside pacing: it had no deadline or target to be judged by.
        let paced = !summary.synchronous;
        if let Some(at) = summary.predicted_present.filter(|_| paced) {
            point(
                FramePointKind::Predicted,
                at,
                TimingBasis::Unknown,
                Args::none().with(
                    "presentation_timing",
                    presentation_timing(summary.presentation_timing),
                ),
            );
        }
        if paced {
            planned(FramePointKind::Deadline, summary.commit_deadline);
        }
        if let Some(at) = summary.target_present.filter(|_| paced) {
            planned(FramePointKind::Target, at);
        }
        planned(FramePointKind::Sampled, summary.sample_time);
        if let Some(wait) = summary.buffer_wait {
            for (kind, at) in [
                (FramePointKind::BufferRequested, wait.requested),
                (FramePointKind::BufferAcquired, wait.acquired),
            ] {
                point(kind, at, TimingBasis::Observed, Args::none());
            }
        }
        if let Some(at) = summary.submitted_at {
            let work = match summary.work {
                Some(work) => Args::none().with("work_ns", self.nanos(work.ticks())),
                None => Args::none(),
            };
            point(FramePointKind::Submitted, at, TimingBasis::Observed, work);
        }
        if let Some(at) = summary.expected_present {
            planned(FramePointKind::Expected, at);
        }
        if let Some(at) = summary.actual_present {
            let basis = match summary.timing_basis {
                FrameTimingBasis::ActualPresent => TimingBasis::Observed,
                _ => TimingBasis::Estimated,
            };
            point(FramePointKind::Presented, at, basis, Args::none());
        }
        if let Some(reason) = summary.drop_reason {
            footfall_core::frame_point(&FramePoint::dropped(number, drop_reason(reason)));
        }
        if let Some(work) = summary.work {
            footfall_core::histogram_record(
                &SUBMISSION_WORK,
                self.context,
                self.nanos(work.ticks()),
            );
        }
    }

    /// What the scheduler decided for the frame: its cadence, depth, and
    /// latency allowance, whether it held the frame back and why, and
    /// whether the frame was synchronous.
    fn plan(&self, number: FrameNumber, summary: &FrameTimingSummary) -> FramePlan {
        let plan = FramePlan::new(number, self.period())
            .with_interval(summary.frame_interval.ticks())
            .with_depth(summary.pipeline_depth)
            .with_latency_allowance(summary.present_latency.ticks())
            .with_args(
                Args::none().with("safety_margin_ns", self.nanos(summary.safety_margin_ticks)),
            );
        let plan = if summary.held_back.is_zero() {
            plan
        } else {
            plan.with_hold(summary.held_back.ticks(), HoldReason::DrainQueue)
        };
        if summary.synchronous {
            plan.synchronous()
        } else {
            plan
        }
    }

    const fn number(&self, frame_index: u64) -> FrameNumber {
        self.stream.frame(frame_index)
    }

    const fn nanos(&self, ticks: u64) -> u64 {
        self.timebase.ticks_to_nanos(ticks)
    }
}

impl DiagnosticsSink for Recorder {
    fn on_frame_timing_summary(&mut self, event: &FrameTimingSummary) {
        self.record(event);
    }
}
