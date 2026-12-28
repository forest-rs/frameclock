// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Redraw coordination for winit 0.30. Keep one [`WindowDriver`] per window.
//! Your application owns the window, renderer, UI timers and input policy.
//! Supply monotonic nanoseconds from the same clock throughout.
//!
//! ```
//! use frameclock::{FrameSubmission, HostTime};
//! use frameclock_winit::WindowDriver;
//! use winit::{event::WindowEvent, event_loop::ControlFlow, window::Window};
//!
//! fn event(state: &mut WindowDriver, window: &Window, event: &WindowEvent,
//!          now: HostTime, draw: impl FnOnce(HostTime) -> FrameSubmission) {
//!     state.window_event(event);
//!     if matches!(event, WindowEvent::RedrawRequested)
//!         && let Some(frame) = state.begin_redraw(window, now)
//!     {
//!         let submission = draw(frame.sample_time());
//!         let _ = state.frames.submit_frame(frame, submission);
//!     }
//! }
//!
//! fn about_to_wait(windows: &[(&Window, WindowDriver)], now: HostTime) -> ControlFlow {
//!     let mut sleep = ControlFlow::Wait; // Or the next application timer.
//!     for (window, state) in windows {
//!         state.schedule(window, now, &mut sleep);
//!     }
//!     sleep
//! }
//! ```
//!
//! Request animation through `state.frames.request(FrameDemand::ANIMATION)`.
//! If a toolkit already owns the driver, keep [`WindowTiming`] alongside it.

mod driver;

pub use driver::WindowDriver;

use core::time::Duration as Delay;

use frameclock::{Duration, FrameDemand, FrameOpportunity, FrameWait, HostTime, OutputId};
use winit::event::WindowEvent;
use winit::event_loop::ControlFlow;
use winit::monitor::MonitorHandle;
use winit::window::Window;

const FALLBACK: Duration = Duration(16_666_667);

/// The action to take before sleeping. Requesting a redraw never adds demand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redraw {
    /// No redraw or timer for this window.
    Idle,
    /// Ask winit for a redraw now.
    Now,
    /// Wake the event loop after this delay, then reconsider the driver.
    After(Delay),
}

impl Redraw {
    /// Convert the driver's wake using current host time in nanoseconds.
    /// The clock must be the one that produced the opportunity, even if
    /// the UI has already sampled animation at a future time.
    #[must_use]
    pub fn from_wait(now: HostTime, wait: Option<FrameWait>) -> Self {
        match wait {
            None => Self::Idle,
            Some(FrameWait::Until(at)) if at > now => {
                Self::After(Delay::from_nanos((at - now).ticks()))
            }
            Some(FrameWait::NextTick | FrameWait::Until(_)) => Self::Now,
        }
    }

    /// Request a due redraw or shorten the event loop's sleep. Preserves
    /// polling and earlier timers belonging to any window or application task.
    pub fn apply(self, window: &Window, sleep: &mut ControlFlow) {
        match self {
            Self::Idle => {}
            Self::Now => window.request_redraw(),
            Self::After(delay) => merge_timer(sleep, ControlFlow::wait_duration(delay)),
        }
    }
}

fn merge_timer(sleep: &mut ControlFlow, timer: ControlFlow) {
    if let ControlFlow::WaitUntil(at) = timer {
        match *sleep {
            ControlFlow::Poll => (),
            ControlFlow::WaitUntil(earlier) if earlier <= at => (),
            _ => *sleep = timer,
        }
    }
}

/// Per-window timing for a pacing-only driver using [`Timebase::NANOS`](frameclock::time::Timebase::NANOS).
///
/// The application retains its window, driver, timers and surface. Start
/// with [`Self::default`] and pass events through [`Self::reduce`].
#[derive(Debug, Default)]
pub struct WindowTiming {
    monitor: Option<MonitorHandle>,
    output: OutputId,
    occluded: bool,
    retry: Option<HostTime>,
}

impl WindowTiming {
    /// Update visibility and translate window changes into frame demand.
    ///
    /// Pass the result to [`FrameDriver::request`](frameclock::FrameDriver::request).
    /// Restoration requests fresh work even if a hidden surface discarded
    /// the last frame. A nonempty resize or scale change requests continuous
    /// input. Hosts drawing synchronously on resize can ignore that demand.
    ///
    /// The event is still yours to dispatch. In particular a redraw is an
    /// opportunity to service existing work and never creates more demand.
    /// The UI decides which input events actually change its content.
    #[must_use]
    pub fn reduce(&mut self, event: &WindowEvent) -> FrameDemand {
        match event {
            WindowEvent::Occluded(hidden) => {
                self.set_occluded(*hidden);
                if *hidden {
                    FrameDemand::NONE
                } else {
                    FrameDemand::ANIMATION
                }
            }
            WindowEvent::Resized(size) if size.width != 0 && size.height != 0 => {
                FrameDemand::CONTINUOUS_INPUT
            }
            WindowEvent::ScaleFactorChanged { .. } => FrameDemand::CONTINUOUS_INPUT,
            _ => FrameDemand::NONE,
        }
    }

    /// Forward `WindowEvent::Occluded`. Becoming visible releases any backoff.
    pub fn set_occluded(&mut self, occluded: bool) {
        self.occluded = occluded;
        if !occluded {
            self.retry = None;
        }
    }

    /// After a transient surface failure, defer redraws until this host time.
    /// Discard the active frame and restore its demand separately. This only
    /// gates existing work and cannot wake an idle driver.
    pub fn retry_at(&mut self, at: HostTime) {
        self.retry = Some(at);
    }

    /// Decide how to wake this window. Hidden and zero-sized windows sleep
    /// until a visibility or resize event. No queued demand is consumed.
    #[must_use]
    pub fn redraw(&self, window: &Window, now: HostTime, wait: Option<FrameWait>) -> Redraw {
        if wait.is_none() || self.occluded {
            return Redraw::Idle;
        }
        self.decide(drawable(window), now, wait)
    }

    fn decide(&self, drawable: bool, now: HostTime, wait: Option<FrameWait>) -> Redraw {
        if self.occluded || !drawable || wait.is_none() {
            return Redraw::Idle;
        }
        let wait = match (self.retry, wait) {
            (Some(at), Some(FrameWait::Until(start))) => Some(FrameWait::Until(start.max(at))),
            (Some(at), Some(FrameWait::NextTick)) => Some(FrameWait::Until(at)),
            _ => wait,
        };
        Redraw::from_wait(now, wait)
    }

    /// Offer a redraw in nanoseconds. Returns `None` while hidden, zero-sized
    /// or backing off, including for unsolicited redraws. Pass the result to
    /// [`FrameDriver::begin_frame`](frameclock::FrameDriver::begin_frame).
    ///
    /// The monitor's nominal refresh rate is a pacing hint. Missing or
    /// implausibly slow rates fall back to 60 Hz. Moving to another monitor
    /// changes the window-local output ID, even at the same refresh rate.
    pub fn opportunity(&mut self, window: &Window, now: HostTime) -> Option<FrameOpportunity> {
        if self.decide(drawable(window), now, Some(FrameWait::NextTick)) != Redraw::Now {
            return None;
        }
        self.retry = None;
        let monitor = window.current_monitor();
        // On X11 equality compares only the output ID. The current handle
        // can carry a different mode than an equal, older snapshot.
        let rate = monitor
            .as_ref()
            .and_then(MonitorHandle::refresh_rate_millihertz);
        if monitor != self.monitor {
            self.output.0 = self.output.0.wrapping_add(1);
            self.monitor = monitor;
        }
        Some(FrameOpportunity::pacing_only(
            now,
            period(rate),
            self.output,
        ))
    }
}

fn drawable(window: &Window) -> bool {
    let size = window.inner_size();
    size.width != 0 && size.height != 0
}

fn period(millihertz: Option<u32>) -> Duration {
    let Some(rate) = millihertz.filter(|&rate| rate >= 4_000) else {
        return FALLBACK;
    };
    let rate = u64::from(rate);
    Duration((1_000_000_000_000 + rate / 2) / rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_changes_queue_work_but_redraws_do_not_feed_themselves() {
        use winit::dpi::PhysicalSize;
        let mut timing = WindowTiming::default();
        let resize = |width| WindowEvent::Resized(PhysicalSize::new(width, 200));
        assert_eq!(timing.reduce(&resize(0)), FrameDemand::NONE);
        assert_eq!(timing.reduce(&resize(300)), FrameDemand::CONTINUOUS_INPUT);
        assert_eq!(
            timing.reduce(&WindowEvent::Focused(true)),
            FrameDemand::NONE
        );
        assert_eq!(
            timing.reduce(&WindowEvent::RedrawRequested),
            FrameDemand::NONE
        );
    }

    #[test]
    fn restoration_can_restart_an_idle_driver_after_a_discard() {
        use frameclock::{FrameDriver, SchedulerConfig, time::Timebase};
        let mut driver = FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS));
        let mut timing = WindowTiming::default();
        timing.retry_at(HostTime(100));
        driver.request(timing.reduce(&WindowEvent::Occluded(true)));
        assert_eq!(driver.next_frame_wake(), None);
        driver.request(timing.reduce(&WindowEvent::Occluded(false)));
        assert_eq!(driver.pending_demand(), FrameDemand::ANIMATION);
        assert_eq!(
            timing.decide(true, HostTime(5), driver.next_frame_wake()),
            Redraw::Now
        );
    }

    #[test]
    fn rates_are_rounded_and_missing_data_has_a_safe_fallback() {
        assert_eq!(period(Some(120_000)), Duration(8_333_333));
        assert_eq!(period(Some(59_940)), Duration(16_683_350));
        for rate in [None, Some(0), Some(1_000), Some(60_000)] {
            assert_eq!(period(rate), FALLBACK);
        }
    }

    #[test]
    fn a_mode_change_on_the_same_output_replaces_the_pending_timer() {
        use frameclock::{FrameDemand, FrameDriver, SchedulerConfig, time::Timebase};
        let mut driver = FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS));
        driver.request(FrameDemand::BACKGROUND);
        let output = OutputId(1);
        let offer =
            |now, rate| FrameOpportunity::pacing_only(HostTime(now), period(Some(rate)), output);
        let _ = driver.begin_frame(offer(0, 60_000));
        let original = driver.next_frame_start().unwrap();
        let _ = driver.begin_frame(offer(1, 120_000));
        assert!(driver.next_frame_start().unwrap() < original);
        assert_eq!(driver.pending_frame().unwrap().plan.output, output);
    }

    #[test]
    fn a_retry_neither_creates_demand_nor_advances_a_queued_start() {
        let mut timing = WindowTiming::default();
        timing.retry_at(HostTime(20));
        let now = HostTime(10);
        let redraw = |wait| timing.decide(true, now, wait);
        assert_eq!(redraw(None), Redraw::Idle);
        assert_eq!(
            redraw(Some(FrameWait::NextTick)),
            Redraw::After(Delay::from_nanos(10))
        );
        assert_eq!(
            redraw(Some(FrameWait::Until(HostTime(30)))),
            Redraw::After(Delay::from_nanos(20))
        );
        assert_eq!(
            timing.decide(true, HostTime(20), Some(FrameWait::NextTick)),
            Redraw::Now
        );
    }

    #[test]
    fn a_surface_retry_wakes_without_a_window_visibility_event() {
        let mut timing = WindowTiming::default();
        let work = Some(FrameWait::NextTick);
        let retry = HostTime(250_000_000);
        timing.retry_at(retry);
        assert_eq!(
            timing.decide(true, HostTime(0), work),
            Redraw::After(Delay::from_millis(250))
        );
        assert_eq!(timing.decide(true, retry, work), Redraw::Now);

        let _ = timing.reduce(&WindowEvent::Occluded(true));
        assert_eq!(timing.decide(true, retry, work), Redraw::Idle);
    }

    #[test]
    fn restoration_releases_the_backoff_but_zero_size_still_blocks() {
        let mut timing = WindowTiming::default();
        let now = HostTime(10);
        let demand = Some(FrameWait::NextTick);
        timing.retry_at(HostTime(100));
        timing.set_occluded(true);
        assert_eq!(timing.decide(true, now, demand), Redraw::Idle);
        timing.set_occluded(false);
        assert_eq!(timing.decide(false, now, demand), Redraw::Idle);
        assert_eq!(timing.decide(true, now, demand), Redraw::Now);
    }

    #[test]
    fn preempting_timed_background_work_replaces_its_wake() {
        use frameclock::{FrameDemand, FrameDriver, SchedulerConfig, time::Timebase};
        let mut driver = FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS));
        let now = HostTime(10);
        driver.request(FrameDemand::BACKGROUND);
        let _ = driver.begin_frame(FrameOpportunity::pacing_only(now, FALLBACK, OutputId(1)));
        assert!(matches!(
            Redraw::from_wait(now, driver.next_frame_wake()),
            Redraw::After(_)
        ));
        driver.request(FrameDemand::INPUT);
        assert_eq!(
            Redraw::from_wait(now, driver.next_frame_wake()),
            Redraw::Now
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn multiple_windows_keep_the_earliest_timer_and_respect_polling() {
        let now = std::time::Instant::now();
        let early = ControlFlow::WaitUntil(now);
        let late = ControlFlow::WaitUntil(now + Delay::from_secs(1));
        let mut sleep = ControlFlow::Wait;
        merge_timer(&mut sleep, late);
        assert_eq!(sleep, late);
        merge_timer(&mut sleep, early);
        merge_timer(&mut sleep, late);
        assert_eq!(sleep, early);
        sleep = ControlFlow::Poll;
        merge_timer(&mut sleep, early);
        assert_eq!(sleep, ControlFlow::Poll);
    }
}
