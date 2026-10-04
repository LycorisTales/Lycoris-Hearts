/// Identity in this scene's MaterialLibrary; equal pixels do not imply equal
/// sampler/bind state and are never a reason to combine submissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SceneMaterial(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SceneDrawRun {
    key: PipelineKey,
    material: SceneMaterial,
    start: u32,
    end: u32,
}

impl SceneDrawRun {
    fn can_extend(self, next: Self) -> bool {
        self.key == next.key
            && self.material == next.material
            && self.end == next.start
            && self
                .end
                .checked_sub(self.start)
                .is_some_and(|count| count.is_multiple_of(3))
            && next
                .end
                .checked_sub(next.start)
                .is_some_and(|count| count.is_multiple_of(3))
    }

    fn extend(&mut self, next: Self) -> bool {
        if self.can_extend(next) {
            self.end = next.end;
            true
        } else {
            false
        }
    }
}

/// One pending run, with no collection/allocation. None is an explicit barrier
/// (zero count, shadow-only item or end of span), not permission to look across.
#[derive(Default)]
struct SceneDrawRuns(Option<SceneDrawRun>);

impl SceneDrawRuns {
    fn push(&mut self, next: Option<SceneDrawRun>) -> Option<SceneDrawRun> {
        if let (Some(current), Some(next)) = (&mut self.0, next)
            && current.extend(next)
        {
            return None;
        }
        std::mem::replace(&mut self.0, next)
    }
}

impl ScenePass {
    /// Admit only repeated exact command plans; no draws are merged or moved.
    /// This work belongs to main-thread preparation, including cache misses.
    pub(crate) fn prepare_bundles(&self, device: &wgpu::Device, split: bool) {
        if self.bundle_reference.get() || self.list.items.iter().any(|item| item.screen_locked) {
            self.bundles.borrow_mut().clear();
            return;
        }
        self.bundles.borrow_mut().prepare(self, device, split);
    }
}

impl ScenePass {
    fn encode_span_coalesced_candidate(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        span: SceneSpan,
    ) -> io::Result<()> {
        let state = self.clip.borrow();
        let range = span.range(state.draws.len(), state.resolve_at);
        let Some(draws) = state.draws.get(range) else {
            return Err(other("submission span is outside the prepared order"));
        };
        if draws.is_empty() {
            return Ok(());
        }
        pass.set_bind_group(0, &self.camera_bind, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        let mut current: Option<PipelineKey> = None;
        let mut material = None;
        let mut validated = None;
        let mut pending = SceneDrawRuns::default();
        let mut stats = self.draw_stats.get();
        for &(index, start, count) in draws {
            if count == 0 {
                if let Some(run) = pending.push(None) {
                    self.encode_run(pass, run, &mut current, &mut material, &mut stats)?;
                }
                continue;
            }
            let Some(item) = self.items.get(index) else {
                if let Some(run) = pending.push(None) {
                    self.encode_run(pass, run, &mut current, &mut material, &mut stats)?;
                }
                self.draw_stats.set(stats);
                return Err(other("submission names no scene item"));
            };
            if item.shadow {
                if let Some(run) = pending.push(None) {
                    self.encode_run(pass, run, &mut current, &mut material, &mut stats)?;
                }
                continue;
            }
            let end = start.checked_add(count);
            let next = end.map(|end| SceneDrawRun {
                key: item.key,
                material: SceneMaterial(item.material),
                start,
                end,
            });
            if !pending
                .0
                .zip(next)
                .is_some_and(|(prior, next)| prior.can_extend(next))
                && let Some(run) = pending.push(None)
            {
                // Finish prior validated commands before any later item can
                // refuse. Computing the checked end above does not report its
                // error ahead of the original pipeline/material checks below.
                self.encode_run(pass, run, &mut current, &mut material, &mut stats)?;
            }
            // Preserve the original per-item validation order before deciding
            // whether its command can join the preceding run.
            if validated != Some(item.key) {
                self.pipelines
                    .get(&item.key)
                    .ok_or_else(|| other("no pipeline for a submitted state"))?;
                validated = Some(item.key);
            }
            self.materials
                .bind(item.material)
                .ok_or_else(|| other("submission names no material bind"))?;
            let run = next.ok_or_else(|| other("submission index range overflow"))?;
            stats.logical_draws = stats.logical_draws.saturating_add(1);
            if let Some(run) = pending.push(Some(run)) {
                self.encode_run(pass, run, &mut current, &mut material, &mut stats)?;
            }
        }
        if let Some(run) = pending.push(None) {
            self.encode_run(pass, run, &mut current, &mut material, &mut stats)?;
        }
        self.draw_stats.set(stats);
        Ok(())
    }
}

impl ScenePass {
    fn encode_run(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        run: SceneDrawRun,
        current: &mut Option<PipelineKey>,
        material: &mut Option<SceneMaterial>,
        stats: &mut SceneDrawStats,
    ) -> io::Result<()> {
        if *current != Some(run.key) {
            let pipeline = self
                .pipelines
                .get(&run.key)
                .ok_or_else(|| other("no pipeline for a submitted state"))?;
            pass.set_pipeline(pipeline);
            *current = Some(run.key);
            stats.pipeline_sets = stats.pipeline_sets.saturating_add(1);
        }
        if *material != Some(run.material) {
            let bind = self
                .materials
                .bind(run.material.0)
                .ok_or_else(|| other("submission names no material bind"))?;
            pass.set_bind_group(1, bind, &[]);
            *material = Some(run.material);
            stats.material_sets = stats.material_sets.saturating_add(1);
        }
        pass.draw_indexed(run.start..run.end, 0, 0..1);
        stats.draw_calls = stats.draw_calls.saturating_add(1);
        Ok(())
    }
}

impl ScenePass {
    pub(crate) fn use_reference_encoding(&self, enabled: bool) {
        self.reference_encoding.set(enabled);
        self.bundle_reference.set(true);
        self.bundles.borrow_mut().clear();
        self.draw_stats.set(SceneDrawStats::default());
    }
}

impl ScenePass {
    pub(crate) fn use_bundle_encoding(&self, enabled: bool) {
        self.reference_encoding.set(true);
        self.bundle_reference.set(!enabled);
        if !enabled {
            self.bundles.borrow_mut().clear();
        } else {
            self.bundles.borrow_mut().begin_frame();
        }
        self.draw_stats.set(SceneDrawStats::default());
    }
}

impl ScenePass {
    pub(crate) fn encode_original_span(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        span: SceneSpan,
    ) -> io::Result<()> {
        self.encode_span_reference(pass, span)
    }
}

impl PreparedSceneContent {
    /// [`Self::prepare_with_particles`] with no particle content.
    pub fn prepare(
        &mut self,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        lights: Option<&materials::LightBindings>,
    ) -> io::Result<()> {
        self.prepare_with_particles(packages, live, lights, None)
    }
}

impl PreparedSceneContent {
    pub fn prepare_with_particles(
        &mut self,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        lights: Option<&materials::LightBindings>,
        particles: Option<&SceneParticles>,
    ) -> io::Result<()> {
        self.prepare_picture(
            packages,
            live,
            lights,
            particles,
            SceneOptions::default(),
            None,
        )
    }
}
