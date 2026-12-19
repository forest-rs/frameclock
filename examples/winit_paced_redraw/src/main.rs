// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Minimal winit paced redraw loop using `frameclock`.
//!
//! This example does not render anything. It shows where `frameclock` planning
//! fits in a winit application: send redraw demand to [`FrameDriver`], convert
//! redraw opportunities into [`FrameOpportunity`] values, wake at the plan's
//! frame-start time, submit work, and feed pacing feedback back into the
//! scheduler.
//!
//! A real renderer would replace the synthetic submit and feedback below with
//! surface acquisition, command submission, and platform or swapchain timing
//! feedback. The `frameclock` calls should stay in the same places.
//!
//! The driver retains the frame wake. At the end of each event-loop turn,
//! the host can merge it with any application timers before sleeping.

use std::time::Duration as StdDuration;

use frameclock::time::Timebase;
use frameclock::{
    Duration, FrameBeginResult, FrameDemand, FrameDriver, FrameOpportunity, FrameSubmission,
    FrameWait, HostTime, OutputId, SchedulerConfig,
};
use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

const REFRESH_INTERVAL: Duration = Duration(16_666_667);
const DEMO_ANIMATION_DURATION: Duration = Duration(5_000_000_000);
const SYNTHETIC_BUILD_COST: Duration = Duration(500_000);

struct App {
    started_at: Instant,
    window: Option<WindowState>,
}

struct WindowState {
    window: Window,
    model: DemoModel,
    renderer: SyntheticRenderer,
    driver: FrameDriver,
}

struct DemoModel {
    animation_active: bool,
    sampled_position: u64,
}

struct SyntheticRenderer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorkMode {
    LatencySensitive,
    Normal,
    Background,
}

impl WorkMode {
    fn from_demand(demand: FrameDemand) -> Self {
        if demand.contains(FrameDemand::INPUT) || demand.contains(FrameDemand::CONTINUOUS_INPUT) {
            Self::LatencySensitive
        } else if demand.contains(FrameDemand::BACKGROUND)
            && !demand.contains(FrameDemand::ANIMATION)
        {
            Self::Background
        } else {
            Self::Normal
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::LatencySensitive => "interactive",
            Self::Normal => "normal",
            Self::Background => "background",
        }
    }
}

fn host_time(started_at: Instant) -> HostTime {
    let nanos = started_at.elapsed().as_nanos();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "example runtime is far shorter than u64 nanoseconds"
    )]
    {
        HostTime(nanos as u64)
    }
}

impl App {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            window: None,
        }
    }
}

impl WindowState {
    fn new(window: Window) -> Self {
        Self {
            window,
            model: DemoModel::new(),
            renderer: SyntheticRenderer,
            driver: FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS)),
        }
    }

    fn begin_frame(&mut self, now: HostTime) -> FrameBeginResult {
        // Plain winit does not expose a future present timestamp here, so this
        // example uses a pacing-only opportunity with a conservative "submit
        // by around the next refresh" boundary.
        let opportunity = FrameOpportunity::pacing_only(now, REFRESH_INTERVAL, OutputId(0));
        self.driver.begin_frame(opportunity).result
    }

    /// Draws the frame for a new window size now, outside pacing.
    fn draw_synchronous(&mut self, started_at: Instant) {
        let now = host_time(started_at);
        // This consumes any queued frame, including its wake.
        let frame = self.driver.begin_synchronous_frame(now);
        let plan = frame.plan();
        let work_mode = WorkMode::LatencySensitive;
        self.model.update_for_frame(plan.sample_time, work_mode);
        let submission = self.renderer.render(work_mode, now);
        // The driver learns nothing from it, so a resize leaves the pacing of
        // later frames as it was.
        let summary = self.driver.submit_frame(frame, submission).summary;
        debug_assert!(
            summary.is_some_and(|summary| summary.synchronous),
            "a pacing-only submission resolves at once, as synchronous"
        );
        if self.model.animation_active {
            self.driver.request(FrameDemand::ANIMATION);
        }
    }

    fn redraw(&mut self, started_at: Instant) {
        let now = host_time(started_at);
        let frame = match self.begin_frame(now) {
            FrameBeginResult::Ready(frame) => frame,
            FrameBeginResult::Expired(summary) => {
                // Retry the dropped work on a fresh opportunity.
                self.driver.request(summary.demand);
                return;
            }
            FrameBeginResult::Idle | FrameBeginResult::Wait(_) => return,
        };
        let plan = frame.plan();

        // Update application state and models here. Time-varying content samples
        // `plan.sample_time`, not wall-clock "now", so CPU work targets the
        // frame that is expected to be displayed. `plan.demand` is the demand
        // that selected this frame; the app can use it to choose workload
        // quality. Scrolling frames might skip optional refinement, while
        // animation frames can take the normal visual path.
        let work_mode = WorkMode::from_demand(plan.demand);
        self.model.update_for_frame(plan.sample_time, work_mode);

        // Render here. A real renderer would acquire the surface texture, encode
        // commands, and submit before `plan.commit_deadline`. If the backend
        // provides a real `plan.target_present`, presentation-aware renderers can
        // use it to pick content or configure platform-specific present timing.
        let submission = self.renderer.render(work_mode, now);

        // Submitting through the driver feeds scheduler feedback internally and
        // returns the frameclock-owned timing summary a devtools view would use.
        let summary = self
            .driver
            .submit_frame(frame, submission)
            .summary
            .expect("pacing-only submission should resolve immediately");

        if plan.frame_index.is_multiple_of(60) {
            self.window.set_title(&format!(
                "Frameclock + winit: mode={} sample={}ms x={}",
                work_mode.label(),
                plan.sample_time.ticks() / 1_000_000,
                self.model.sampled_position,
            ));
            println!(
                "frame={:04} mode={} start={} sample={} target={:?} deadline={} depth={} overrun={:?}",
                plan.frame_index,
                work_mode.label(),
                plan.frame_start.ticks(),
                plan.sample_time.ticks(),
                plan.target_present.map(HostTime::ticks),
                plan.commit_deadline.ticks(),
                plan.pipeline_depth,
                summary.pacing_overrun,
            );
        }

        if self.model.animation_active {
            self.driver.request(FrameDemand::ANIMATION);
        }
    }
}

impl DemoModel {
    const fn new() -> Self {
        Self {
            animation_active: true,
            sampled_position: 0,
        }
    }

    fn update_for_frame(&mut self, sample_time: HostTime, work_mode: WorkMode) {
        let millis = sample_time.ticks() / 1_000_000;
        let phase = millis % 2_000;
        self.sampled_position = if phase <= 1_000 { phase } else { 2_000 - phase };
        if work_mode == WorkMode::LatencySensitive {
            self.sampled_position = (self.sampled_position / 8) * 8;
        }
        self.animation_active = sample_time < HostTime(DEMO_ANIMATION_DURATION.ticks());
    }
}

impl SyntheticRenderer {
    fn render(&mut self, work_mode: WorkMode, now: HostTime) -> FrameSubmission {
        // This example has no renderer, so it invents a short submit span.
        // The driver recorded frame build start when it returned ActiveFrame;
        // a real backend would provide the queue submit time and attach
        // platform present feedback when available. The span is not clamped
        // to the commit deadline: a late wake that leaves less time than the
        // work needs should reach the scheduler as a pacing overrun.
        let build_cost = match work_mode {
            WorkMode::LatencySensitive => Duration(SYNTHETIC_BUILD_COST.ticks() / 2),
            WorkMode::Normal => SYNTHETIC_BUILD_COST,
            WorkMode::Background => Duration(SYNTHETIC_BUILD_COST.ticks().saturating_mul(2)),
        };

        FrameSubmission::new(now + build_cost, None)
    }
}

impl ApplicationHandler for App {
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = &self.window else { return };
        // Read the current decision once, after input, redraws and resize.
        // A due timer only requests a redraw. It creates no new demand.
        if let Some(wake) = state.driver.next_frame_wake() {
            if let FrameWait::Until(start) = wake {
                let deadline = self.started_at + StdDuration::from_nanos(start.ticks());
                if deadline > Instant::now() {
                    // A host with UI timers would use the earliest deadline.
                    event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
                    return;
                }
            }
            state.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::Wait);
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = event_loop
            .create_window(WindowAttributes::default().with_title("Frameclock + winit"))
            .expect("failed to create window");
        let mut window = WindowState::new(window);

        // Kick the first animation frame. After that, animation demand keeps
        // scheduling frames until the demo animation marks itself inactive.
        window.driver.request(FrameDemand::ANIMATION);
        self.window = Some(window);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let window_matches = self
            .window
            .as_ref()
            .is_some_and(|window| window.window.id() == window_id);
        if !window_matches {
            return;
        }

        match event {
            WindowEvent::CloseRequested => {
                self.window = None;
                event_loop.exit();
            }
            WindowEvent::Resized(_) => {
                if let Some(window) = &mut self.window {
                    // The platform shows the new size with a frame drawn at
                    // it, and on macOS a live resize waits for that frame here:
                    // draw it now rather than at the next planned frame.
                    window.draw_synchronous(self.started_at);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(window) = &mut self.window {
                    window.redraw(self.started_at);
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("failed to create event loop");
    let mut app = App::new();
    event_loop.run_app(&mut app).expect("event loop failed");
}
