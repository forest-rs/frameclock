// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Live, visible `MoltenVK` GOOGLE presentation-timing probe.
//!
//! Run `cargo run -p platform_timing_probe --bin moltenvk -- /path/to/libMoltenVK.dylib`.
//! The default path is `/opt/homebrew/lib/libMoltenVK.dylib`. This opens a
//! fixed-size window, submits timed color clears, correlates real reports
//! through frameclock, prints results, and exits. No hardware is needed for
//! ordinary workspace tests; this binary must be run explicitly on macOS.
//!
//! Keep the window visible. The probe counts startup reports separately until
//! winit reports visibility and a swapchain's worth of images has been queued.
//! It then measures 120 frames. Set `FRAMECLOCK_CAPTURE` to a new file path
//! to keep a Footfall capture, including raw requests, reports and visibility
//! events. A measured report more than half a refresh plus 1 µs early fails
//! the run after analysis. The timing test concerns driver reports. A report
//! alone cannot prove when a pixel reached the display.

#[cfg(target_os = "macos")]
#[path = "../moltenvk.rs"]
mod macos;

fn main() {
    #[cfg(target_os = "macos")]
    macos::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("The live MoltenVK probe requires macOS.");
}
