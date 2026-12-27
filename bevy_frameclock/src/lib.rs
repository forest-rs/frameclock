// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pace application work in Bevy 0.20 without replacing the runner.
//!
//! With the default `winit` feature, add [`FrameclockPlugin`] after Bevy's
//! `DefaultPlugins` to pace the native event loop. Disable default features
//! for an ECS-only application with its own runner.
//!
//! The plugin adds [`FramePacing`] to windows. For manual scheduling attach
//! your own clock to a window entity or another independent animation
//! root. Queue demand before [`FrameclockSystems::Begin`] in `PreUpdate`.
//! In `Update`, sample the plan and request another frame while animating.
//!
//! ```
//! use bevy_app::{App, Update};
//! use bevy_ecs::prelude::*;
//! use bevy_frameclock::{FrameclockPlugin, FrameclockSystems, FrameDemand, FramePacing};
//!
//! fn animate(mut clocks: Query<&mut FramePacing>) {
//!     for mut clock in &mut clocks {
//!         let Some(plan) = clock.plan() else { continue };
//!         let seconds = plan.sample_time.ticks() as f64 * 1e-9;
//!         // Update the visual state for this window at that time.
//!         if seconds < 2.0 {
//!             clock.request(FrameDemand::ANIMATION);
//!         }
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(FrameclockPlugin)
//!    .add_systems(Update, animate.in_set(FrameclockSystems::Update));
//! let mut pacing = FramePacing::default();
//! pacing.request(FrameDemand::ANIMATION);
//! app.world_mut().spawn(pacing);
//! app.update();
//! ```
//!
//! Each clock measures main-world CPU work through `Last`. The optional
//! `render` feature adds render-world timing and queue completion feedback.
//! Custom runners can consult [`NextFrameWake`].

use std::time::{Duration, Instant};

use bevy_app::{App, Last, Plugin, PreUpdate, Update};
use bevy_ecs::prelude::*;
pub use frameclock::FrameDemand;
use frameclock::time::Timebase;
use frameclock::timing::FramePlan;
use frameclock::{
    ActiveFrame, FrameBeginResult, FrameDriver, FrameOpportunity, FrameSubmission,
    FrameTimingSummary, FrameWait, HostTime, OutputId, SchedulerConfig,
};

#[cfg(feature = "render")]
mod render;
#[cfg(feature = "render")]
pub use render::{PresentRequest, RenderTiming};
#[cfg(feature = "winit")]
mod runner;
#[cfg(feature = "winit")]
mod window;
#[cfg(feature = "winit")]
pub use runner::FrameclockMode;

const DEFAULT_INTERVAL: Duration = Duration::from_nanos(16_666_667);

/// Installs per-entity pacing and configures the native Bevy runner when present.
#[derive(Debug, Default)]
pub struct FrameclockPlugin;

impl Plugin for FrameclockPlugin {
    #[cfg(feature = "render")]
    fn finish(&self, app: &mut App) {
        render::install(app);
    }

    fn build(&self, app: &mut App) {
        #[cfg(feature = "winit")]
        runner::install(app);
        app.init_resource::<Epoch>()
            .init_resource::<NextFrameWake>()
            .add_systems(PreUpdate, begin.in_set(FrameclockSystems::Begin))
            .configure_sets(Update, FrameclockSystems::Update.run_if(any_ready))
            .add_systems(Last, finish.in_set(FrameclockSystems::Finish));
    }
}

/// Ordering points for main-world application systems.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameclockSystems {
    /// Plan requested frames in `PreUpdate`. Queue input before this set.
    Begin,
    /// Optional `Update` set that runs only when some entity has a ready plan.
    /// Check each entity's [`FramePacing::plan`] when handling multiple windows.
    Update,
    /// Record application work in `Last` and update [`NextFrameWake`].
    Finish,
}

/// An independent, demand-driven CPU update clock. Defaults to 60 Hz and idle.
///
/// Host times in plans and summaries are nanoseconds since plugin startup.
/// Do not attach one clock per sprite or use the sample time as simulation time.
#[derive(Component, Debug)]
pub struct FramePacing {
    driver: FrameDriver,
    interval: frameclock::Duration,
    active: Option<ActiveFrame>,
    summary: Option<FrameTimingSummary>,
    #[cfg(feature = "winit")]
    repeat_at: Option<Instant>,
    #[cfg(feature = "winit")]
    window: Option<window::Managed>,
}

impl Default for FramePacing {
    fn default() -> Self {
        Self::new(DEFAULT_INTERVAL)
    }
}

impl FramePacing {
    /// Create an idle clock at the window's nominal refresh interval.
    ///
    /// # Panics
    ///
    /// The interval must be positive and at most 250 ms (4 Hz).
    #[must_use]
    pub fn new(interval: Duration) -> Self {
        Self {
            driver: FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS)),
            interval: refresh(interval),
            active: None,
            summary: None,
            #[cfg(feature = "winit")]
            repeat_at: None,
            #[cfg(feature = "winit")]
            window: None,
        }
    }

    /// Change refresh rate and take manual ownership of an automatic clock.
    /// Remove the component to resume automatic tracking on a window.
    ///
    /// # Panics
    ///
    /// The interval must be positive and at most 250 ms.
    pub fn set_refresh_interval(&mut self, interval: Duration) {
        self.interval = refresh(interval);
        #[cfg(feature = "winit")]
        {
            self.window = None;
            self.repeat_at = None;
        }
    }

    /// Request visual work. Requests made during a ready frame apply to a
    /// subsequent update. Stop requesting work to return to idle.
    pub fn request(&mut self, demand: FrameDemand) {
        #[cfg(feature = "winit")]
        if demand.preempts(FrameDemand::ANIMATION) {
            self.repeat_at = None;
        }
        self.driver.request(demand);
    }

    /// The current update's plan, available between the begin and finish sets.
    #[must_use]
    pub fn plan(&self) -> Option<FramePlan> {
        self.active.as_ref().map(ActiveFrame::plan)
    }

    /// The latest CPU update or expired plan. Presentation remains unknown.
    #[must_use]
    pub fn last_summary(&self) -> Option<&FrameTimingSummary> {
        self.summary.as_ref()
    }

    fn begin(&mut self, now: HostTime, output: OutputId) {
        let opportunity = FrameOpportunity::pacing_only(now, self.interval, output);
        #[cfg(feature = "winit")]
        let opportunity = if self.window.as_ref().is_some_and(|w| w.periodic) {
            // Bevy already woke us for this interval. A timer plan would
            // defer a slightly early callback by a whole extra update.
            FrameOpportunity {
                hints: opportunity.hints.starting_at_tick(),
                ..opportunity
            }
        } else {
            opportunity
        };
        match self.driver.begin_frame(opportunity).result {
            FrameBeginResult::Ready(frame) => self.active = Some(frame),
            FrameBeginResult::Expired(summary) => {
                self.driver.request(summary.demand);
                self.summary = Some(summary);
            }
            FrameBeginResult::Wait(_) | FrameBeginResult::Idle => {}
        }
    }

    #[cfg(feature = "winit")]
    fn repeat_interval(&self) -> Option<Duration> {
        // Reuse winit's periodic tick while an animation keeps requesting
        // itself. An immediate planning-only update would render again.
        let last = self.summary.as_ref()?;
        (self.driver.pending_demand() == FrameDemand::ANIMATION
            && last.submitted_at.is_some()
            && last.demand == FrameDemand::ANIMATION
            && last.refresh_interval == Some(self.interval))
        .then(|| Duration::from_nanos(last.frame_interval.ticks()))
    }

    fn finish(&mut self, now: HostTime) {
        if let Some(frame) = self.active.take() {
            self.summary = self
                .driver
                .submit_frame(frame, FrameSubmission::new(now, None))
                .summary;
        }
    }
}

fn refresh(interval: Duration) -> frameclock::Duration {
    assert!(
        !interval.is_zero() && interval <= Duration::from_millis(250),
        "refresh interval must be positive and at most 250 ms"
    );
    frameclock::Duration(interval.as_nanos().try_into().unwrap())
}

/// Earliest requested wake across all clocks as of [`FrameclockSystems::Finish`].
/// `None` means no frame work is pending. Custom runners should combine this
/// with other timers and always let input wake the application sooner.
#[derive(Resource, Default, Debug)]
pub struct NextFrameWake(pub Option<Instant>);

#[derive(Resource, Debug)]
struct Epoch(Instant);

impl Default for Epoch {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Epoch {
    fn ticks(&self, now: Instant) -> HostTime {
        HostTime((now - self.0).as_nanos().try_into().unwrap_or(u64::MAX))
    }
}

fn begin(epoch: Res<Epoch>, mut clocks: Query<(Entity, &mut FramePacing)>) {
    let now = epoch.ticks(Instant::now());
    for (entity, mut clock) in &mut clocks {
        #[cfg(feature = "winit")]
        if clock.paused() {
            continue;
        }
        #[cfg(feature = "winit")]
        let entity = clock.output(entity);
        if clock.driver.needs_tick() {
            clock.begin(now, OutputId(entity.index().index()));
        }
    }
}

fn any_ready(clocks: Query<&FramePacing>) -> bool {
    clocks.iter().any(|clock| clock.active.is_some())
}

fn finish(
    epoch: Res<Epoch>,
    #[cfg(feature = "winit")] timer: Res<runner::WakeTimer>,
    mut clocks: Query<&mut FramePacing>,
    mut wake: ResMut<NextFrameWake>,
) {
    let now = Instant::now();
    let ticks = epoch.ticks(now);
    wake.0 = clocks
        .iter_mut()
        .filter_map(|mut clock| {
            if clock.active.is_some() {
                clock.finish(ticks);
                #[cfg(feature = "winit")]
                {
                    clock.repeat_at = clock
                        .repeat_interval()
                        .and_then(|period| timer.start.checked_add(period));
                }
            }
            #[cfg(feature = "winit")]
            if clock.paused() {
                return None;
            }
            let wait = clock.driver.next_frame_wake()?;
            // When an early event produces a queued plan for the same
            // animation, keep the periodic timer already armed for this clock.
            #[cfg(feature = "winit")]
            if let Some(at) = clock.repeat_at
                && at > timer.start
                && (clock.driver.pending_frame().is_some_and(|f| {
                    f.plan.demand == FrameDemand::ANIMATION
                        && f.tick.refresh_interval == Some(clock.interval)
                }) || (wait == FrameWait::NextTick && clock.repeat_interval().is_some()))
            {
                return Some(at);
            }
            match wait {
                FrameWait::NextTick => Some(now),
                FrameWait::Until(start) => epoch.0.checked_add(Duration::from_nanos(start.ticks())),
            }
        })
        .min();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Updates(u32);

    fn count(mut updates: ResMut<Updates>) {
        updates.0 += 1;
    }

    #[test]
    fn only_requested_entities_run_and_the_set_sleeps_after_commit() {
        let mut app = App::new();
        app.add_plugins(FrameclockPlugin)
            .init_resource::<Updates>()
            .add_systems(Update, count.in_set(FrameclockSystems::Update));
        let a = app.world_mut().spawn(FramePacing::default()).id();
        let b = app.world_mut().spawn(FramePacing::default()).id();
        app.update();
        assert_eq!(app.world().resource::<Updates>().0, 0);
        app.world_mut()
            .get_mut::<FramePacing>(b)
            .unwrap()
            .request(FrameDemand::INPUT);
        app.update();
        let clock = app.world().get::<FramePacing>(b).unwrap();
        assert_eq!(clock.last_summary().unwrap().demand, FrameDemand::INPUT);
        assert!(clock.plan().is_none());
        assert!(
            app.world()
                .get::<FramePacing>(a)
                .unwrap()
                .last_summary()
                .is_none()
        );
        assert!(app.world().resource::<NextFrameWake>().0.is_none());
        app.update();
        assert_eq!(app.world().resource::<Updates>().0, 1);
    }

    #[test]
    fn a_new_request_during_update_survives_until_the_next_turn() {
        let mut app = App::new();
        app.add_plugins(FrameclockPlugin).add_systems(
            Update,
            (|mut clocks: Query<&mut FramePacing>| {
                for mut clock in &mut clocks {
                    if clock.plan().is_some() {
                        clock.request(FrameDemand::ANIMATION);
                    }
                }
            })
            .in_set(FrameclockSystems::Update),
        );
        let mut clock = FramePacing::default();
        clock.request(FrameDemand::ANIMATION);
        let entity = app.world_mut().spawn(clock).id();
        app.update();
        assert!(app.world().resource::<NextFrameWake>().0.is_some());
        app.world_mut().despawn(entity);
        app.update();
        assert!(app.world().resource::<NextFrameWake>().0.is_none());
    }

    #[cfg(feature = "winit")]
    #[test]
    fn recurring_animation_sleeps_to_the_next_slot_unless_interrupted() {
        let mut clock = FramePacing::new(Duration::from_millis(10));
        clock.request(FrameDemand::ANIMATION);
        clock.begin(HostTime(0), OutputId(1));
        clock.request(FrameDemand::ANIMATION);
        clock.finish(HostTime(100));
        assert_eq!(clock.repeat_interval(), Some(Duration::from_millis(10)));
        clock.request(FrameDemand::INPUT);
        assert_eq!(clock.repeat_interval(), None);
    }

    #[test]
    fn input_can_preempt_a_retained_animation() {
        let mut clock = FramePacing::new(Duration::from_millis(10));
        clock.request(FrameDemand::ANIMATION);
        clock.begin(HostTime(0), OutputId(1));
        assert_eq!(clock.plan().unwrap().sample_time, HostTime(10_000_000));
        clock.request(FrameDemand::ANIMATION);
        clock.finish(HostTime(100));
        clock.begin(HostTime(200), OutputId(1));
        assert!(clock.plan().is_none());
        clock.request(FrameDemand::INPUT);
        clock.begin(HostTime(300), OutputId(1));
        assert_eq!(
            clock.plan().unwrap().demand,
            FrameDemand::INPUT | FrameDemand::ANIMATION
        );
    }

    #[test]
    fn an_expired_plan_retries_without_faking_a_submission() {
        let mut clock = FramePacing::default();
        clock.request(FrameDemand::BACKGROUND);
        clock.begin(HostTime(0), OutputId(0));
        clock.begin(HostTime(100_000_000), OutputId(0));
        assert!(clock.plan().is_none());
        assert_eq!(
            clock.last_summary().unwrap().demand,
            FrameDemand::BACKGROUND
        );
        assert_eq!(clock.driver.next_frame_wake(), Some(FrameWait::NextTick));
    }
}
