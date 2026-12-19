// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Distinct local epochs and reused frame indices in one Footfall capture.

use core::time::Duration as Elapsed;

use footfall_analysis::{OwnedSnapshot, Trace};
use footfall_core::{FramePointKind, FrameStream, InstrumentationLevel};
use footfall_runtime::Runtime;
use frameclock::{
    DisplayTiming, Duration, FrameBeginResult, FrameDemand, FrameDriver, FrameOpportunity,
    FrameSubmission, FrameTick, HostTime, OutputId, PresentHints, SchedulerConfig, time::Timebase,
};
use frameclock_footfall::Recorder;

const PERIOD: Duration = Duration(10_000_000);

fn tick(now: HostTime) -> FrameOpportunity {
    let target = now + PERIOD;
    FrameOpportunity::new(
        FrameTick {
            now,
            predicted_present: Some(target),
            refresh_interval: Some(PERIOD),
            output: OutputId(1),
            prev_actual_present: None,
        },
        PresentHints::predictive(target, now + Duration(8_000_000)).starting_at_tick(),
        DisplayTiming::fixed(PERIOD),
    )
}

#[test]
fn local_epochs_align_across_windows_and_recreated_drivers() {
    let runtime = Runtime::builder()
        .level(InstrumentationLevel::Trace)
        .event_capacity(4096)
        .install_global()
        .unwrap();
    let window = FrameStream::new(1);
    let other = FrameStream::new(2);
    let recreated = window.with_generation(1);
    let start = HostTime(1_000_000_000);
    let mut reports = Vec::new();
    for (stream, local, shared) in [
        (window, HostTime(0), start),
        (other, HostTime(9_000_000_000), start),
        (recreated, HostTime(0), start + PERIOD),
    ] {
        let recorder = Recorder::new(Timebase::NANOS)
            .with_stream(stream)
            .with_clock_anchor(local, shared);
        // One sync places the simulated timestamps of all three drivers.
        if stream == window {
            recorder.sync(local);
        }
        let mut driver = FrameDriver::new(SchedulerConfig::predictive(Timebase::NANOS));
        driver.request(FrameDemand::INPUT);
        recorder.opportunity(&tick(local));
        let FrameBeginResult::Ready(frame) = driver.begin_frame(tick(local)).result else {
            panic!("input starts at the tick");
        };
        recorder.begin_frame(&frame);
        recorder.end_frame(&frame);
        let submission = FrameSubmission::new(local + Duration(4_000_000), Some(local + PERIOD))
            .with_buffer_wait(local + Duration(1_000_000), local + Duration(3_000_000));
        let summary = driver.submit_frame(frame, submission).summary.unwrap();
        reports.push((recorder, summary));
        if stream == other {
            // Only this window missed a tick. No work was requested at the next one.
            recorder.opportunity(&tick(local + PERIOD + PERIOD));
        }
    }
    // The old window's last report arrives after its replacement's first.
    for (recorder, summary) in reports.into_iter().rev() {
        recorder.record(&summary);
    }

    let trace = Trace::from_snapshot(&OwnedSnapshot::from(runtime.snapshot()));
    let pacing = trace.pacing(Elapsed::from_millis(1));
    assert_eq!(pacing.unplaced_points(), 0);
    assert_eq!(pacing.opportunities().recorded, 4);
    assert_eq!(pacing.opportunities().skipped, 1);
    assert_eq!(pacing.frames().len(), 3);
    let first = pacing.frame(window.frame(0)).unwrap().scheduled().unwrap();
    for (stream, delay) in [(window, 0_u64), (other, 0), (recreated, 10)] {
        let frame = pacing.frame(stream.frame(0)).unwrap();
        let at = |ms: u64| Some(first + Elapsed::from_millis(delay + ms));
        assert!(frame.frame().is_some());
        assert_eq!(frame.scheduled(), at(0));
        assert_eq!(frame.time_of(FramePointKind::BufferRequested), at(1));
        assert_eq!(frame.time_of(FramePointKind::BufferAcquired), at(3));
        assert_eq!(frame.buffer_wait(), Some(Elapsed::from_millis(2)));
        assert_eq!(frame.submitted(), at(4));
        assert_eq!(frame.deadline(), at(8));
        assert_eq!(frame.predicted(), at(10));
        assert_eq!(frame.target(), at(10));
        assert_eq!(frame.expected(), at(10));
        assert_eq!(frame.presented(), at(10));
    }
}
