// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Measure wgpu 30 acquisition separately from CPU work. The application
//! picks the backend, queue depth and present mode. Supply the same clock
//! that produced the active frame, in the same units.
//!
//! ```no_run
//! use frameclock::{ActiveFrame, FrameDriver, HostTime};
//! use frameclock_wgpu::{acquire, AcquireError};
//!
//! fn draw(surface: &wgpu::Surface<'_>, queue: &wgpu::Queue,
//!         driver: &mut FrameDriver, frame: ActiveFrame, now: impl Fn() -> HostTime,
//!         render_and_submit: impl FnOnce(&wgpu::Texture)) -> Result<bool, AcquireError> {
//!     let image = match acquire(surface, &now) {
//!         Ok(image) => image,
//!         Err(error) => {
//!             let _ = error.discard(driver, frame);
//!             return Err(error);
//!         }
//!     };
//!     render_and_submit(&image.output.texture);
//!     let submitted = now();
//!     let reconfigure = image.suboptimal;
//!     // Call the window system's pre-present hook here if required.
//!     let submission = image.present(queue, submitted);
//!     let _ = driver.submit_frame(frame, submission);
//!     Ok(reconfigure)
//! }
//! ```

use frameclock::{
    ActiveFrame, BufferWait, FrameDriver, FrameSubmission, FrameTimingSummary, HostTime,
};
use wgpu::{CurrentSurfaceTexture, Queue, Surface, SurfaceTexture};

/// A surface texture and the host interval spent acquiring it.
#[derive(Debug)]
pub struct Acquired {
    /// Render into `output.texture` before presenting it.
    pub output: SurfaceTexture,
    /// Host timestamps bracketing `Surface::get_current_texture`.
    pub wait: BufferWait,
    /// The texture is usable, but the surface should be reconfigured after present.
    pub suboptimal: bool,
}

impl Acquired {
    /// Present on the queue that submitted the commands and return the
    /// submission facts for [`FrameDriver::submit_frame`]. Capture
    /// `submitted_at` immediately after `Queue::submit`, before any
    /// pre-present hook. Actual presentation remains unknown.
    #[must_use]
    pub fn present(self, queue: &Queue, submitted_at: HostTime) -> FrameSubmission {
        queue.present(self.output);
        submission(self.wait, submitted_at)
    }
}

fn submission(wait: BufferWait, submitted_at: HostTime) -> FrameSubmission {
    FrameSubmission::new(submitted_at, None).with_buffer_wait(wait.requested, wait.acquired)
}

/// Why a surface did not supply an image. The host owns recovery and
/// controls when a new acquisition is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquireError {
    /// Retry later, for example after one nominal refresh.
    Timeout,
    /// Wait for visibility before requesting another redraw.
    Occluded,
    /// Configure the surface for its current nonzero size before retrying.
    Outdated,
    /// Recreate the surface. Check for device loss as well.
    Lost,
    /// Handle the wgpu validation error before requesting more work.
    Validation,
}

impl AcquireError {
    /// Account for the dropped frame. Restore its demand unless validation
    /// failed. Gate redraws until the underlying condition is resolved to
    /// avoid a busy retry loop. Does not train the scheduler on a failed build.
    #[must_use]
    pub fn discard(self, driver: &mut FrameDriver, frame: ActiveFrame) -> FrameTimingSummary {
        let demand = frame.plan().demand;
        let summary = driver.discard_frame(frame);
        if self != Self::Validation {
            driver.request(demand);
        }
        summary
    }
}

impl core::fmt::Display for AcquireError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Timeout => "surface acquisition timed out",
            Self::Occluded => "surface is occluded",
            Self::Outdated => "surface needs reconfiguration",
            Self::Lost => "surface was lost",
            Self::Validation => "wgpu validation failed during surface acquisition",
        })
    }
}

impl core::error::Error for AcquireError {}

/// Acquire one image and measure the time spent waiting for it. A suboptimal
/// texture is returned with [`Acquired::suboptimal`] set.
pub fn acquire(
    surface: &Surface<'_>,
    mut now: impl FnMut() -> HostTime,
) -> Result<Acquired, AcquireError> {
    let requested = now();
    let result = surface.get_current_texture();
    let acquired = now();
    finish(
        result,
        BufferWait {
            requested,
            acquired,
        },
    )
}

fn finish(result: CurrentSurfaceTexture, wait: BufferWait) -> Result<Acquired, AcquireError> {
    let (output, suboptimal) = match result {
        CurrentSurfaceTexture::Success(output) => (output, false),
        CurrentSurfaceTexture::Suboptimal(output) => (output, true),
        CurrentSurfaceTexture::Timeout => return Err(AcquireError::Timeout),
        CurrentSurfaceTexture::Occluded => return Err(AcquireError::Occluded),
        CurrentSurfaceTexture::Outdated => return Err(AcquireError::Outdated),
        CurrentSurfaceTexture::Lost => return Err(AcquireError::Lost),
        CurrentSurfaceTexture::Validation => return Err(AcquireError::Validation),
    };
    Ok(Acquired {
        output,
        wait,
        suboptimal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use frameclock::{
        Duration, FrameBeginResult, FrameDemand, FrameOpportunity, FrameWait, OutputId,
        SchedulerConfig, time::Timebase,
    };

    const WAIT: BufferWait = BufferWait {
        requested: HostTime(10),
        acquired: HostTime(70),
    };

    #[test]
    fn failures_preserve_the_reason_and_retry_only_recoverable_work() {
        for (status, reason) in [
            (CurrentSurfaceTexture::Timeout, AcquireError::Timeout),
            (CurrentSurfaceTexture::Occluded, AcquireError::Occluded),
            (CurrentSurfaceTexture::Outdated, AcquireError::Outdated),
            (CurrentSurfaceTexture::Lost, AcquireError::Lost),
            (CurrentSurfaceTexture::Validation, AcquireError::Validation),
        ] {
            let error = finish(status, WAIT).unwrap_err();
            assert_eq!(error, reason);
            let mut driver = FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS));
            driver.request(FrameDemand::ANIMATION);
            let op = FrameOpportunity::pacing_only(HostTime(0), Duration(16_666_667), OutputId(0));
            let FrameBeginResult::Ready(frame) = driver.begin_frame(op).result else {
                panic!("first paint should be ready")
            };
            let summary = error.discard(&mut driver, frame);
            assert_eq!(summary.demand, FrameDemand::ANIMATION);
            assert_eq!(
                driver.next_frame_wake(),
                (reason != AcquireError::Validation).then_some(FrameWait::NextTick)
            );
        }
    }

    #[test]
    fn submission_preserves_wait_without_claiming_presentation() {
        let facts = submission(WAIT, HostTime(100));
        assert_eq!(facts.buffer_wait, Some(WAIT));
        assert_eq!(facts.submitted_at, HostTime(100));
        assert_eq!(facts.actual_present(), None);
    }
}
