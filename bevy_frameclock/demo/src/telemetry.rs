// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use bevy::{
    prelude::*,
    winit::{EventLoopProxyWrapper, WinitUserEvent},
};
use bevy_frameclock::{FramePacing, RenderTiming};
use footfall::{
    Args, ClockDesc, ClockReading, ContextHandle, FramePoint, FramePointKind, InstrumentationLevel,
    TickPeriod, TimingBasis, runtime::Runtime, session::capture::CaptureWriter,
};
use std::{
    collections::VecDeque,
    fs::File,
    io::BufWriter,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Capture = Option<(&'static Runtime, File)>;

pub fn install(app: &mut App) -> Result<Capture> {
    if let Ok(seconds) = std::env::var("ORBITAL_SECONDS") {
        let duration = Duration::from_secs(seconds.parse()?);
        let proxy = (**app.world().resource::<EventLoopProxyWrapper>()).clone();
        app.add_systems(Startup, move |mut commands: Commands| {
            let proxy = proxy.clone();
            commands.insert_resource(Stop(Instant::now() + duration));
            std::thread::spawn(move || {
                std::thread::sleep(duration);
                let _ = proxy.send_event(WinitUserEvent::WakeUp);
            });
        });
        app.add_systems(Last, stop);
    }
    let Some(path) = std::env::var_os("FRAMECLOCK_CAPTURE") else {
        return Ok(None);
    };
    let file = File::create_new(path)?;
    let runtime = Runtime::builder()
        .process_name("Orbital")
        .level(InstrumentationLevel::Trace)
        .event_capacity(32768)
        .install_global()
        .expect("demo owns the runtime");
    app.insert_resource(Recording {
        start: Instant::now(),
        update: 0,
        rendered: 0,
        pending: VecDeque::new(),
    })
    .add_systems(First, begin)
    .add_systems(Update, plan)
    .add_systems(Last, end);
    Ok(Some((runtime, file)))
}

#[derive(Resource)]
struct Stop(Instant);

fn stop(stop: Res<Stop>, mut exit: MessageWriter<AppExit>) {
    if Instant::now() >= stop.0 {
        exit.write(AppExit::Success);
    }
}

#[derive(Resource)]
struct Recording {
    start: Instant,
    update: u64,
    rendered: u64,
    pending: VecDeque<RenderTiming>,
}

static CLOCK: ClockDesc = ClockDesc::new("Orbital");
const NS: TickPeriod = TickPeriod::new(1, 1);

fn begin(mut log: ResMut<Recording>) {
    log.update += 1;
    footfall::clock_sync(ClockReading::new(
        &CLOCK,
        log.start.elapsed().as_nanos() as u64,
        NS,
    ));
    footfall::frame_begin_numbered(log.update, ContextHandle::ROOT);
}

fn plan(log: Res<Recording>, window: Single<Option<&FramePacing>, With<Window>>) {
    if let Some(plan) = window.as_ref().and_then(|clock| clock.plan()) {
        footfall::frame_plan(
            &footfall::FramePlan::new(log.update, NS)
                .with_interval(plan.frame_interval.ticks())
                .with_depth(plan.pipeline_depth)
                .with_latency_allowance(plan.present_latency.ticks())
                .with_args(Args::none().with("plan", plan.frame_index)),
        );
    }
}

fn end(mut log: ResMut<Recording>, render: Option<Res<RenderTiming>>) {
    footfall::frame_end_numbered(log.update, ContextHandle::ROOT);
    let Some(frame) = render else { return };
    if frame.sequence <= log.rendered {
        return;
    }
    log.rendered = frame.sequence;
    if !frame.presents.is_empty() {
        log.pending.push_back(frame.clone());
    }
    // Allow callbacks to arrive without making Bevy wait for wgpu. A
    // missing callback must never let the pending history grow unbounded.
    while log
        .pending
        .front()
        .is_some_and(|f| f.queue_completed_at().is_some())
        || log.pending.len() > 4
    {
        let frame = log.pending.pop_front().unwrap();
        let mut args = Args::none()
            .with(
                "extract_ns",
                (frame.extraction.end - frame.extraction.start).as_nanos() as u64,
            )
            .with(
                "submit_set_ns",
                (frame.submission.end - frame.submission.start).as_nanos() as u64,
            );
        if let Some(index) = frame.presents[0].frame_index {
            args = args.with("plan", index);
        }
        if let Some(at) = frame.queue_completed_at() {
            args = args.with(
                "callback_delay_ns",
                (at - frame.render_end).as_nanos() as u64,
            );
        }
        // The first timestamp after present is an upper bound on submission.
        let ticks = (frame.render_end - log.start).as_nanos() as u64;
        footfall::frame_point(
            &FramePoint::at(frame.sequence, FramePointKind::Submitted, &CLOCK, NS, ticks)
                .with_basis(TimingBasis::Estimated)
                .with_args(args),
        );
    }
}

pub fn save(capture: Capture) -> Result<()> {
    if let Some((runtime, file)) = capture {
        let mut writer = CaptureWriter::new(BufWriter::new(file))?;
        writer.write_snapshot(&runtime.snapshot())?;
        writer.finish()?;
    }
    Ok(())
}
