// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A native FIFO renderer with optional per-window frame planning.

mod renderer;

use std::sync::Arc;
use std::time::{Duration as Span, Instant};

use frameclock::time::Timebase;
use frameclock::{
    Duration, FrameBeginResult, FrameDemand, FrameDriver, FrameOpportunity, FrameSubmission,
    FrameWait, HostTime, OutputId, SchedulerConfig,
};
use renderer::Renderer;
use wgpu::CurrentSurfaceTexture;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

#[derive(Default)]
struct Options {
    baseline: bool,
    pair: bool,
    frames: Option<u64>,
    work_ms: u64,
}

impl Options {
    fn parse() -> Self {
        let mut options = Self::default();
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--baseline" => options.baseline = true,
                "--pair" => options.pair = true,
                "--frames" => options.frames = Some(args.next().unwrap().parse().unwrap()),
                "--work-ms" => options.work_ms = args.next().unwrap().parse().unwrap(),
                _ => panic!(
                    "usage: wgpu_paced_redraw [--baseline] [--pair] [--frames N] [--work-ms N]"
                ),
            }
        }
        assert!(
            options.frames != Some(0) && options.work_ms <= 50,
            "frames must be positive and work limited to 50 ms"
        );
        options
    }
}

struct Scene {
    cursor: [f32; 2],
    zoom: f32,
    layers: u32,
    work_ms: u64,
    paused: Option<HostTime>,
}

struct View {
    window: Arc<Window>,
    renderer: Renderer,
    scene: Scene,
    driver: Option<FrameDriver>,
    dirty: bool,
    hidden: bool,
    retry: Option<Instant>,
    count: u64,
    start: Instant,
}

impl View {
    fn new(window: Arc<Window>, options: &Options) -> Self {
        let renderer = pollster::block_on(Renderer::new(window.clone()));
        let mut view = Self {
            window,
            renderer,
            scene: Scene {
                cursor: [-20.0; 2],
                zoom: 1.0,
                layers: 8,
                work_ms: options.work_ms,
                paused: None,
            },
            driver: (!options.baseline)
                .then(|| FrameDriver::new(SchedulerConfig::pacing_only(Timebase::NANOS))),
            dirty: false,
            hidden: false,
            retry: None,
            count: 0,
            start: Instant::now(),
        };
        view.request(FrameDemand::ANIMATION);
        view
    }

    fn now(&self) -> HostTime {
        HostTime(self.start.elapsed().as_nanos().try_into().unwrap())
    }

    fn request(&mut self, demand: FrameDemand) {
        if let Some(driver) = &mut self.driver {
            driver.request(demand);
        } else {
            self.dirty = true;
        }
    }

    fn visible(&self) -> bool {
        let size = self.window.inner_size();
        !self.hidden && size.width > 0 && size.height > 0
    }

    fn wake(&self) -> Option<Instant> {
        if !self.visible() {
            return None;
        }
        if let Some(retry) = self.retry {
            return Some(retry);
        }
        let wake = match &self.driver {
            Some(driver) => driver.next_frame_wake()?,
            None if self.dirty => FrameWait::NextTick,
            None => return None,
        };
        match wake {
            FrameWait::Until(t) => Some(self.start + Span::from_nanos(t.ticks())),
            FrameWait::NextTick => Some(self.start),
        }
    }

    fn redraw(&mut self, trace: bool) {
        if !self.visible() || self.retry.is_some_and(|t| t > Instant::now()) {
            return;
        }
        self.retry = None;
        let mhz = self
            .window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .filter(|rate| *rate > 0)
            .unwrap_or(60_000);
        let period = Duration(1_000_000_000_000 / u64::from(mhz));
        let start = self.now();
        let frame = if let Some(driver) = &mut self.driver {
            let opportunity = FrameOpportunity::pacing_only(start, period, OutputId(0));
            match driver.begin_frame(opportunity).result {
                FrameBeginResult::Ready(frame) => Some(frame),
                FrameBeginResult::Expired(summary) => {
                    driver.request(summary.demand);
                    return;
                }
                FrameBeginResult::Wait(_) | FrameBeginResult::Idle => return,
            }
        } else if std::mem::take(&mut self.dirty) {
            None
        } else {
            return;
        };

        let sample = self
            .scene
            .paused
            .unwrap_or_else(|| frame.as_ref().map_or(start, |f| f.sample_time()));
        let work = Span::from_millis(self.scene.work_ms);
        let work_start = Instant::now();
        while work_start.elapsed() < work {
            std::hint::spin_loop();
        }
        let requested = self.now();
        let output = match self.renderer.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(output) | CurrentSurfaceTexture::Suboptimal(output) => {
                output
            }
            CurrentSurfaceTexture::Validation => panic!("surface validation failed"),
            error => {
                if let (Some(driver), Some(frame)) = (&mut self.driver, frame) {
                    let demand = frame.plan().demand;
                    let _ = driver.discard_frame(frame);
                    driver.request(demand);
                } else {
                    self.dirty = true;
                }
                if matches!(
                    error,
                    CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Outdated
                ) {
                    let size = self.window.inner_size();
                    if size.width > 0 && size.height > 0 {
                        self.renderer.resize(size.width, size.height);
                    }
                }
                // Some hosts skip acquisition before the first visibility event.
                self.retry = Some(Instant::now() + Span::from_nanos(period.ticks()));
                return;
            }
        };
        let acquired = self.now();
        self.renderer.draw(
            &output,
            &self.scene,
            Span::from_nanos(sample.ticks()).as_secs_f32(),
        );
        let submitted = self.now();
        self.window.pre_present_notify();
        self.renderer.present(output);
        if let (Some(driver), Some(frame)) = (&mut self.driver, frame) {
            let submission =
                FrameSubmission::new(submitted, None).with_buffer_wait(requested, acquired);
            let _ = driver.submit_frame(frame, submission);
        }
        if trace {
            println!(
                "{:?},{},{},{},{},{},{}",
                self.window.id(),
                self.count,
                period.ticks(),
                start.ticks(),
                requested.ticks(),
                acquired.ticks(),
                submitted.ticks()
            );
        }
        self.count += 1;
        if self.scene.paused.is_none() {
            self.request(FrameDemand::ANIMATION);
        }
    }
}

struct App {
    options: Options,
    views: Vec<View>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.views.is_empty() {
            for _ in 0..=usize::from(self.options.pair) {
                let title = if self.options.baseline {
                    "FIFO"
                } else {
                    "FIFO + Frameclock"
                };
                let attrs = Window::default_attributes()
                    .with_title(title)
                    .with_inner_size(LogicalSize::new(640, 440));
                let window = Arc::new(event_loop.create_window(attrs).unwrap());
                self.views.push(View::new(window, &self.options));
            }
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.views.clear();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(view) = self.views.iter_mut().find(|v| v.window.id() == id) else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => {
                self.views.retain(|v| v.window.id() != id);
                if self.views.is_empty() {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                view.renderer.resize(size.width, size.height);
                view.request(FrameDemand::INPUT);
            }
            WindowEvent::Occluded(hidden) => {
                view.hidden = hidden;
                if !hidden {
                    view.retry = None;
                    view.request(FrameDemand::INPUT);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let point = position.cast::<f32>();
                view.scene.cursor = [point.x, point.y];
                view.request(FrameDemand::CONTINUOUS_INPUT);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 0.1,
                    MouseScrollDelta::PixelDelta(p) => p.cast::<f32>().y * 0.005,
                };
                view.scene.zoom = (view.scene.zoom + delta).clamp(0.2, 2.0);
                view.request(FrameDemand::CONTINUOUS_INPUT);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.logical_key {
                    Key::Named(NamedKey::Space) if !event.repeat => {
                        view.scene.paused = if view.scene.paused.is_some() {
                            None
                        } else {
                            Some(view.now())
                        };
                    }
                    Key::Named(NamedKey::ArrowUp) => {
                        view.scene.work_ms = (view.scene.work_ms + 1).min(50);
                    }
                    Key::Named(NamedKey::ArrowDown) => {
                        view.scene.work_ms = view.scene.work_ms.saturating_sub(1);
                    }
                    Key::Named(NamedKey::ArrowRight) => {
                        view.scene.layers = (view.scene.layers * 2).min(256);
                    }
                    Key::Named(NamedKey::ArrowLeft) => {
                        view.scene.layers = (view.scene.layers / 2).max(1);
                    }
                    _ => return,
                }
                view.request(FrameDemand::INPUT);
            }
            WindowEvent::RedrawRequested => {
                view.redraw(self.options.frames.is_some());
                if self.options.frames == Some(view.count) {
                    self.views.retain(|v| v.window.id() != id);
                    if self.views.is_empty() {
                        event_loop.exit();
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let mut next = None;
        for view in &self.views {
            if let Some(at) = view.wake() {
                if at <= Instant::now() {
                    view.window.request_redraw();
                } else {
                    next = Some(next.map_or(at, |t: Instant| t.min(at)));
                }
            }
        }
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

fn main() {
    let options = Options::parse();
    if options.frames.is_some() {
        println!("window,frame,period_ns,start_ns,requested_ns,acquired_ns,submitted_ns");
    }
    let mut app = App {
        options,
        views: Vec::new(),
    };
    EventLoop::new().unwrap().run_app(&mut app).unwrap();
}
