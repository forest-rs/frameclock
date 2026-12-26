// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Compare scheduling policies on identical synthetic CPU workloads.
//!
//! Run `cargo run -p frameclock_simulated --bin pacing` for CSV. All intervals
//! measure elapsed time between actual build starts, including the gap from
//! the last warm-up start. No host here observes a display presentation.

use frameclock::scheduler::DegradationPolicy;
use frameclock::time::Timebase;
use frameclock::{
    Duration, FrameBeginResult, FrameDemand, FrameDriver, FrameOpportunity, FrameSubmission,
    FrameWait, HostTime, OutputId, SchedulerConfig,
};

const CYCLE: u64 = 180;
const SAMPLES: u64 = 2 * CYCLE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    /// Offer a redraw immediately after submission. Honor frame-start timers.
    Eager,
    /// Offer a redraw at the first refresh at or after submission. Honor timers.
    RefreshTimer,
    /// Offer the same refreshes, but allow starts only on callbacks.
    Callback,
}

#[derive(Clone, Copy, Debug)]
enum Work {
    Light,
    Alternating,
    Bursts,
    Sustained,
}

impl Work {
    fn cost(self, index: u64) -> Duration {
        let ms = match self {
            Self::Alternating if index.is_multiple_of(2) => 16,
            Self::Bursts if index % CYCLE < 6 => 19,
            Self::Sustained => 18,
            _ => 1,
        };
        Duration(ms * 1_000_000)
    }
}

#[derive(Debug, Default)]
struct Stats {
    gaps: Vec<u64>,
    overruns: u64,
    deeper_plans: u64,
}

fn simulate(host: Host, period: Duration, work: Work, policy: DegradationPolicy) -> Stats {
    let mut config = SchedulerConfig::pacing_only(Timebase::NANOS);
    config.degradation_policy = policy;
    let mut driver = FrameDriver::new(config);
    let step = period.ticks();
    let opportunity = |now| {
        let mut op = FrameOpportunity::pacing_only(now, period, OutputId(0));
        if host == Host::Callback {
            op.hints = op.hints.starting_at_tick();
        }
        op
    };

    let mut stats = Stats::default();
    let mut now = HostTime(10 * step);
    let mut previous = now;
    for index in 0..CYCLE + SAMPLES {
        driver.request(FrameDemand::ANIMATION);
        let mut result = driver.begin_frame(opportunity(now)).result;
        let frame = loop {
            result = match result {
                FrameBeginResult::Wait(FrameWait::Until(start)) => {
                    assert!(start > now, "a timer must advance the host clock");
                    now = start;
                    driver.begin_pending_frame(now)
                }
                FrameBeginResult::Wait(FrameWait::NextTick) => {
                    now = now + period;
                    driver.begin_frame(opportunity(now)).result
                }
                FrameBeginResult::Ready(frame) => break frame,
                other => panic!("{host:?} {work:?} frame {index}: {other:?}"),
            };
        };
        let start = frame.build_start();
        let end = start + work.cost(index);
        let depth = frame.plan().pipeline_depth;
        let summary = driver
            .submit_frame(frame, FrameSubmission::new(end, None))
            .summary
            .expect("commit-only submission resolves immediately");
        assert_eq!(
            summary.missed_deadline, None,
            "CPU submissions cannot establish display misses"
        );
        if index >= CYCLE {
            stats.gaps.push(start.ticks() - previous.ticks());
            stats.deeper_plans += u64::from(depth > 1);
            stats.overruns += u64::from(summary.pacing_overrun.expect("known commit deadline"));
        }
        previous = start;
        now = match host {
            Host::Eager => end,
            Host::RefreshTimer | Host::Callback => HostTime(end.ticks().div_ceil(step) * step),
        };
    }
    stats
}

fn main() {
    println!(
        "host,period_ns,work,depth_policy,frames,mean_start_gap_ns,p99_start_gap_ns,commit_overruns,deeper_plans"
    );
    let adaptive = SchedulerConfig::pacing_only(Timebase::NANOS).degradation_policy;
    for host in [Host::Eager, Host::RefreshTimer, Host::Callback] {
        for step in [16_666_667, 8_333_333] {
            for work in [
                Work::Light,
                Work::Alternating,
                Work::Bursts,
                Work::Sustained,
            ] {
                for (name, policy) in [("fixed", DegradationPolicy::Fixed), ("adaptive", adaptive)]
                {
                    let mut stats = simulate(host, Duration(step), work, policy);
                    stats.gaps.sort_unstable();
                    let mean = stats.gaps.iter().sum::<u64>() / SAMPLES;
                    let p99 = stats.gaps[(stats.gaps.len() * 99).div_ceil(100) - 1];
                    println!(
                        "{host:?},{step},{work:?},{name},{SAMPLES},{mean},{p99},{},{}",
                        stats.overruns, stats.deeper_plans
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_starts_skip_refreshes_spent_building() {
        let period = Duration(16_666_667);
        let stats = simulate(
            Host::Callback,
            period,
            Work::Sustained,
            DegradationPolicy::Fixed,
        );
        assert_eq!(stats.deeper_plans, 0);
        assert_eq!(stats.gaps.len() as u64, SAMPLES);
        for gap in stats.gaps {
            assert_eq!(gap % period.ticks(), 0);
            assert!(gap >= 18_000_000, "the host was still busy");
        }
    }

    #[test]
    fn eager_redraws_follow_refreshes_even_when_the_build_cost_changes() {
        for step in [16_666_667, 8_333_333] {
            let policy = SchedulerConfig::pacing_only(Timebase::NANOS).degradation_policy;
            let stats = simulate(Host::Eager, Duration(step), Work::Light, policy);
            assert!(stats.gaps.iter().all(|&gap| gap == step));
        }
        let step = 16_666_667;
        let stats = simulate(
            Host::Eager,
            Duration(step),
            Work::Alternating,
            DegradationPolicy::Fixed,
        );
        assert!(stats.gaps.iter().all(|&gap| gap == step));
    }

    #[test]
    fn a_missed_callback_already_counts_toward_the_slower_cadence() {
        let step = 16_666_667;
        let stats = simulate(
            Host::Callback,
            Duration(step),
            Work::Sustained,
            DegradationPolicy::Fixed,
        );
        assert!(stats.gaps.iter().all(|&gap| gap == 2 * step));
    }

    #[test]
    fn burst_window_contains_two_complete_cycles() {
        let heavy = (CYCLE..CYCLE + SAMPLES)
            .filter(|&i| Work::Bursts.cost(i).ticks() == 19_000_000)
            .count();
        assert_eq!(heavy, 12);
    }
}
