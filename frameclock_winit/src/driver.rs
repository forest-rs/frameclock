// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use frameclock::{
    ActiveFrame, FrameBeginResult, FrameDriver, FrameOpportunity, HostTime, SchedulerConfig,
    time::Timebase,
};
use winit::{event::WindowEvent, event_loop::ControlFlow, window::Window};

use crate::WindowTiming;

/// A pacing-only driver and its winit state for one window.
///
/// Use one nanosecond clock for redraws, scheduling and rendering. Keep using
/// [`WindowTiming`] directly if a toolkit already owns a [`FrameDriver`], or
/// you need drop summaries, deferred feedback or custom opportunities.
#[derive(Debug)]
pub struct WindowDriver {
    /// Request work here and submit or discard every frame returned by
    /// [`Self::begin_redraw`]. Use immediate submission feedback.
    pub frames: FrameDriver,
    /// Window visibility, output identity and retry deadline.
    pub timing: WindowTiming,
}

impl Default for WindowDriver {
    fn default() -> Self {
        Self {
            frames: FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS)),
            timing: WindowTiming::default(),
        }
    }
}

impl WindowDriver {
    /// Apply visibility, resize and scale changes before dispatching an event.
    /// Dispatch input to the UI before requesting any work through [`Self::frames`].
    /// Repeating [`ANIMATION`](frameclock::FrameDemand::ANIMATION) keeps a queued
    /// animation start. Use [`INPUT`](frameclock::FrameDemand::INPUT) when the
    /// response needs to preempt it.
    pub fn window_event(&mut self, event: &WindowEvent) {
        self.frames.request(self.timing.reduce(event));
    }

    /// Service an actual `RedrawRequested` or first paint. An idle window
    /// repaints a system exposure synchronously without scheduling another
    /// frame. A hidden, empty, backed-off or waiting window returns `None`.
    /// Expired work is requested again for the next opportunity.
    ///
    /// Call this only when the window needs painting. To ignore unsolicited
    /// redraws, check [`FrameDriver::needs_tick`] first.
    #[must_use]
    pub fn begin_redraw(&mut self, window: &Window, now: HostTime) -> Option<ActiveFrame> {
        let opportunity = self.timing.opportunity(window, now)?;
        self.begin(opportunity)
    }

    fn begin(&mut self, opportunity: FrameOpportunity) -> Option<ActiveFrame> {
        match self.frames.begin_frame(opportunity).result {
            FrameBeginResult::Ready(frame) => Some(frame),
            FrameBeginResult::Idle => {
                Some(self.frames.begin_synchronous_frame(opportunity.tick.now))
            }
            FrameBeginResult::Wait(_) => None,
            FrameBeginResult::Expired(summary) => {
                self.frames.request(summary.demand);
                None
            }
        }
    }

    /// Merge this window into the current turn's control flow in `about_to_wait`.
    /// Start each turn with `Wait`, `Poll`, or the earliest application timer.
    pub fn schedule(&self, window: &Window, now: HostTime, sleep: &mut ControlFlow) {
        self.timing
            .redraw(window, now, self.frames.next_frame_wake())
            .apply(window, sleep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frameclock::{Duration, FrameDemand, FrameSubmission, FrameWait, OutputId};

    fn offer(now: u64) -> FrameOpportunity {
        FrameOpportunity::pacing_only(HostTime(now), Duration(10_000_000), OutputId(1))
    }

    #[test]
    fn an_exposure_paints_once_without_feeding_the_redraw_loop() {
        let mut window = WindowDriver::default();
        window.window_event(&WindowEvent::RedrawRequested);
        assert!(!window.frames.needs_tick());
        let frame = window.begin(offer(0)).unwrap();
        assert!(frame.plan().synchronous);
        let _ = window
            .frames
            .submit_frame(frame, FrameSubmission::new(HostTime(1), None));
        assert!(!window.frames.needs_tick());
    }

    #[test]
    fn moving_to_a_slower_display_preserves_work_and_allows_input_to_preempt() {
        let mut window = WindowDriver::default();
        let fast =
            |now| FrameOpportunity::pacing_only(HostTime(now), Duration(8_333_333), OutputId(1));
        let slow =
            |now| FrameOpportunity::pacing_only(HostTime(now), Duration(16_666_667), OutputId(2));
        window.frames.request(FrameDemand::ANIMATION);
        let first = window.begin(fast(0)).unwrap();
        let _ = window
            .frames
            .submit_frame(first, FrameSubmission::new(HostTime(500_000), None));
        window.frames.request(FrameDemand::ANIMATION);
        assert!(window.begin(fast(1_000_000)).is_none());
        let old_start = window.frames.next_frame_start().unwrap();

        assert!(window.begin(slow(2_000_000)).is_none());
        let new_start = window.frames.next_frame_start().unwrap();
        assert!(new_start > old_start);
        assert!(window.begin(slow(old_start.ticks())).is_none());
        window.frames.request(FrameDemand::ANIMATION);
        assert_eq!(window.frames.next_frame_start(), Some(new_start));

        window.frames.request(FrameDemand::INPUT);
        let frame = window.begin(slow(9_000_000)).unwrap();
        assert_eq!(frame.plan().output, OutputId(2));
        assert_eq!(
            frame.plan().demand,
            FrameDemand::ANIMATION | FrameDemand::INPUT
        );
        assert_eq!(frame.plan().frame_index, 1);
        let _ = window.frames.discard_frame(frame);
    }

    #[test]
    fn redraw_callbacks_do_not_act_as_display_ticks() {
        let mut window = WindowDriver::default();
        window.window_event(&WindowEvent::Occluded(false));
        let first = window.begin(offer(0)).unwrap();
        let _ = window
            .frames
            .submit_frame(first, FrameSubmission::new(HostTime(100), None));
        window.frames.request(FrameDemand::ANIMATION);
        assert!(window.begin(offer(1_000_000)).is_none());
        assert!(window.begin(offer(6_000_000)).is_none());
        assert_eq!(
            window.frames.next_frame_wake(),
            Some(FrameWait::Until(HostTime(10_000_000)))
        );
        assert!(window.begin(offer(21_000_000)).is_none());
        assert_eq!(window.frames.pending_demand(), FrameDemand::ANIMATION);
        window.frames.request(FrameDemand::INPUT);
        let next = window.begin(offer(21_000_001)).unwrap();
        assert!(next.plan().demand.contains(FrameDemand::INPUT));
        assert!(!next.plan().synchronous);
    }
}
