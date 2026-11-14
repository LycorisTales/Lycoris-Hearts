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
}

impl ScenePass {
}

impl ScenePass {
}

impl ScenePass {
}

impl ScenePass {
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
            None,
        )
    }
}
