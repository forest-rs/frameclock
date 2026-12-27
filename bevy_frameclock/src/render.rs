// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::ops::Range;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use bevy_app::{App, Last};
use bevy_ecs::prelude::*;
use bevy_render::renderer::{RenderGraph, RenderGraphSystems, RenderQueue, render_system};
use bevy_render::sync_world::MainEntity;
use bevy_render::view::ExtractedWindow;
use bevy_render::{Render, RenderApp, RenderSystems};

use crate::{FramePacing, FrameclockSystems};

/// Most recent completed render observed at extraction. Read as
/// `Option<Res<RenderTiming>>` in the main world. With pipelining the sample
/// can lag the current update. Use its sequence and window frame IDs.
///
/// All times are monotonic CPU observations. None is a scanout timestamp.
#[derive(Resource, Debug, Clone)]
pub struct RenderTiming {
    /// Sequential extraction number, starting at one. Skipped renders leave gaps.
    pub sequence: u64,
    /// Wall-clock bounds around the original render sub-app extraction.
    pub extraction: Range<Instant>,
    /// Bounds around Bevy's render graph submission set. This includes queue
    /// submission and handling uncovered surfaces, excluding later readbacks.
    pub submission: Range<Instant>,
    /// First observation after the render system returned, including present calls.
    pub render_end: Instant,
    /// Windows whose surface texture was consumed during rendering.
    pub presents: Vec<PresentRequest>,
    completion: Arc<OnceLock<Instant>>,
}

impl RenderTiming {
    /// Time when wgpu notified the CPU of completion of previously submitted
    /// work. May arrive late or never. Keep a clone to check again later.
    #[must_use]
    pub fn queue_completed_at(&self) -> Option<Instant> {
        self.completion.get().copied()
    }
}

/// Evidence of a present request, without implying display or delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentRequest {
    /// Window entity in the main world.
    pub window: Entity,
    /// Application plan for this extraction. Absent for unpaced redraws.
    pub frame_index: Option<u64>,
}

// Remember only plans active during this update. last_summary() could be
// from an earlier frame, especially when two windows run at different rates.
#[derive(Resource, Default)]
struct Plans(Vec<(Entity, u64)>);

fn capture_plans(clocks: Query<(Entity, &FramePacing)>, mut plans: ResMut<Plans>) {
    plans.0.clear();
    plans.0.extend(
        clocks
            .iter()
            .filter_map(|(id, clock)| Some((id, clock.plan()?.frame_index))),
    );
}

#[derive(Resource)]
struct Sample {
    sequence: u64,
    extraction: Range<Instant>,
    plans: Plans,
    textures: Vec<(Entity, Entity)>,
    start: Option<Instant>,
    submission: Option<Range<Instant>>,
}

pub(super) fn install(app: &mut App) {
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    let Some(mut extract) = render.take_extract() else {
        return;
    };
    let mut sequence = 0;
    // Bevy hands the render world back here even with pipelined rendering.
    // Transfer the completed sample without blocking or polling the GPU.
    render.set_extract(move |main, world| {
        if let Some(done) = world.remove_resource::<RenderTiming>() {
            main.insert_resource(done);
        }
        sequence += 1;
        let start = Instant::now();
        extract(main, world);
        let extraction = start..Instant::now();
        let plans = std::mem::take(&mut *main.resource_mut::<Plans>());
        world.insert_resource(Sample {
            sequence,
            extraction,
            plans,
            textures: Vec::new(),
            start: None,
            submission: None,
        });
    });
    render
        .add_systems(
            RenderGraph,
            (
                before_submit
                    .after(RenderGraphSystems::Render)
                    .before(RenderGraphSystems::Submit),
                after_submit
                    .after(RenderGraphSystems::Submit)
                    .before(RenderGraphSystems::Finish),
            ),
        )
        .add_systems(
            Render,
            after_render
                .in_set(RenderSystems::Render)
                .after(render_system),
        );
    app.init_resource::<Plans>()
        .add_systems(Last, capture_plans.before(FrameclockSystems::Finish));
}

fn before_submit(
    mut sample: ResMut<Sample>,
    windows: Query<(Entity, &MainEntity, &ExtractedWindow)>,
) {
    sample
        .textures
        .extend(windows.iter().filter_map(|(id, main, window)| {
            window.swap_chain_texture.as_ref().map(|_| (id, main.id()))
        }));
    sample.start = Some(Instant::now());
}

fn after_submit(mut sample: ResMut<Sample>) {
    let end = Instant::now();
    sample.submission = sample.start.take().map(|start| start..end);
}

fn after_render(
    mut commands: Commands,
    mut sample: ResMut<Sample>,
    windows: Query<&ExtractedWindow>,
    queue: Res<RenderQueue>,
) {
    let render_end = Instant::now();
    let Some(submission) = sample.submission.take() else {
        return;
    };
    let completion = Arc::new(OnceLock::new());
    let signal = completion.clone();
    queue.on_submitted_work_done(move || {
        let _ = signal.set(Instant::now());
    });
    let presents = sample
        .textures
        .iter()
        .filter_map(|&(id, window)| {
            if windows.get(id).ok()?.swap_chain_texture.is_some() {
                return None;
            }
            let frame_index = sample
                .plans
                .0
                .iter()
                .find(|(e, _)| *e == window)
                .map(|(_, index)| *index);
            Some(PresentRequest {
                window,
                frame_index,
            })
        })
        .collect();
    commands.insert_resource(RenderTiming {
        sequence: sample.sequence,
        extraction: sample.extraction.clone(),
        submission,
        render_end,
        presents,
        completion,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameDemand, FrameclockPlugin};
    use bevy_app::SubApp;

    #[test]
    fn extraction_preserves_bevy_and_never_reuses_an_idle_windows_plan() {
        let mut app = App::new();
        let mut render = SubApp::new();
        #[derive(Resource, Default)]
        struct Extractions(u32);
        render
            .init_resource::<Extractions>()
            .set_extract(|_, world| {
                world.resource_mut::<Extractions>().0 += 1;
            });
        app.insert_sub_app(RenderApp, render);
        app.add_plugins(FrameclockPlugin);
        app.finish();
        let mut clock = FramePacing::default();
        clock.request(FrameDemand::INPUT);
        let id = app.world_mut().spawn(clock).id();
        app.update();
        let world = app.sub_app_mut(RenderApp).world_mut();
        assert_eq!(world.resource::<Sample>().plans.0, [(id, 0)]);
        before_and_after(world);
        app.update();
        let world = app.sub_app(RenderApp).world();
        assert!(world.resource::<Sample>().plans.0.is_empty());
        assert_eq!(world.resource::<Extractions>().0, 2);
        let done = app.world().resource::<RenderTiming>();
        assert_eq!(done.sequence, 1);
        assert!(done.extraction.end <= done.submission.start);
        assert!(done.presents.is_empty());
        assert!(done.queue_completed_at().is_none());
    }

    fn before_and_after(world: &mut World) {
        world.run_schedule(RenderGraph);
        let sample = world.resource::<Sample>();
        world.insert_resource(RenderTiming {
            sequence: sample.sequence,
            extraction: sample.extraction.clone(),
            submission: sample.submission.clone().unwrap(),
            render_end: Instant::now(),
            presents: vec![],
            completion: Default::default(),
        });
    }
}
