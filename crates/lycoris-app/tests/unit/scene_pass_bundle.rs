//! Bounded retention of the exact original per-span draw commands.
//! Buffer contents are dynamic; handles, ranges and command order are not.
use super::{BundleStats, PipelineKey, SceneDrawStats, ScenePass, SceneSpan, wgpu};

const MAX_SPAN_DRAWS: usize = 8192;

struct Draw {
    key: PipelineKey,
    pipeline: wgpu::RenderPipeline,
    material: wgpu::BindGroup,
    start: u32,
    end: u32,
}

struct CachedSpan {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    camera: wgpu::BindGroup,
    draws: Vec<Draw>,
    bundle: Option<wgpu::RenderBundle>,
    ready: bool,
    stats: SceneDrawStats,
}

#[derive(Default)]
pub(super) struct BundleCache {
    spans: [Option<CachedSpan>; 3],
    stats: BundleStats,
}

fn slot(span: SceneSpan) -> usize {
    match span {
        SceneSpan::All => 0,
        SceneSpan::BeforeResolve => 1,
        SceneSpan::AfterResolve => 2,
    }
}

impl BundleCache {
    pub(super) fn clear(&mut self) {
        self.spans = Default::default();
        self.stats = BundleStats::default();
    }

    pub(super) fn begin_frame(&mut self) {
        self.stats = BundleStats::default();
        for cached in self.spans.iter_mut().flatten() {
            cached.ready = false;
        }
    }

    pub(super) fn stats(&self) -> BundleStats {
        self.stats
    }

    pub(super) fn prepare(&mut self, scene: &ScenePass, device: &wgpu::Device, split: bool) {
        // At most two active spans; changing pass topology retires the old mode.
        if split {
            self.spans[0] = None;
            self.prepare_span(scene, device, SceneSpan::BeforeResolve);
            self.prepare_span(scene, device, SceneSpan::AfterResolve);
        } else {
            self.spans[1] = None;
            self.spans[2] = None;
            self.prepare_span(scene, device, SceneSpan::All);
        }
        for cached in self.spans.iter().flatten() {
            self.stats.resident += usize::from(cached.bundle.is_some());
            self.stats.plan_bytes += cached.draws.capacity() * std::mem::size_of::<Draw>();
        }
    }

    fn prepare_span(&mut self, scene: &ScenePass, device: &wgpu::Device, span: SceneSpan) {
        let state = scene.clip.borrow();
        let draws = &state.draws[span.range(state.draws.len(), state.resolve_at)];
        let index = slot(span);
        if draws.len() > MAX_SPAN_DRAWS || draws.is_empty() {
            self.spans[index] = None;
            self.stats.fallback += 1;
            return;
        }
        let matches = self.spans[index].as_ref().is_some_and(|cached| {
            cached.vertices == scene.vertices
                && cached.indices == scene.indices
                && cached.camera == scene.camera_bind
                && matches_draws(scene, draws, &cached.draws)
        });
        if matches {
            if let Some(cached) = &mut self.spans[index] {
                if cached.bundle.is_none() {
                    cached.bundle = Some(record_bundle(scene, device, cached));
                    self.stats.built += 1;
                } else {
                    self.stats.hits += 1;
                }
                cached.ready = true;
            }
            return;
        }
        // A first observation uses the original path. Only a repeated exact
        // command plan is admitted, avoiding bundle construction during churn.
        // This is cache admission, not an engine tick or presentation policy.
        let mut entries = self.spans[index]
            .take()
            .map_or_else(Vec::new, |cached| cached.draws);
        entries.clear();
        if entries.try_reserve_exact(draws.len()).is_err() {
            self.stats.fallback += 1;
            return;
        }
        let mut stats = SceneDrawStats::default();
        let mut current = None;
        for &(item_index, start, count) in draws {
            if count == 0 {
                continue;
            }
            let Some(item) = scene.items.get(item_index) else {
                self.stats.fallback += 1;
                return;
            };
            if item.shadow {
                continue;
            }
            let Some(pipeline) = scene.pipelines.get(&item.key) else {
                self.stats.fallback += 1;
                return;
            };
            let Some(material) = scene.materials.bind(item.material) else {
                self.stats.fallback += 1;
                return;
            };
            let Some(end) = start.checked_add(count) else {
                self.stats.fallback += 1;
                return;
            };
            if current != Some(item.key) {
                stats.pipeline_sets += 1;
                current = Some(item.key);
            }
            stats.logical_draws += 1;
            stats.draw_calls += 1;
            stats.material_sets += 1;
            entries.push(Draw {
                key: item.key,
                pipeline: pipeline.clone(),
                material: material.clone(),
                start,
                end,
            });
        }
        self.spans[index] = Some(CachedSpan {
            vertices: scene.vertices.clone(),
            indices: scene.indices.clone(),
            camera: scene.camera_bind.clone(),
            draws: entries,
            bundle: None,
            ready: false,
            stats,
        });
        self.stats.fallback += 1;
    }

    pub(super) fn encode(
        &self,
        scene: &ScenePass,
        pass: &mut wgpu::RenderPass<'_>,
        span: SceneSpan,
    ) -> bool {
        let Some(cached) = self.spans[slot(span)]
            .as_ref()
            .filter(|cached| cached.ready)
        else {
            return false;
        };
        let Some(bundle) = &cached.bundle else {
            return false;
        };
        pass.execute_bundles([bundle]);
        let mut stats = scene.draw_stats.get();
        stats.logical_draws += cached.stats.logical_draws;
        stats.draw_calls += cached.stats.draw_calls;
        stats.pipeline_sets += cached.stats.pipeline_sets;
        stats.material_sets += cached.stats.material_sets;
        scene.draw_stats.set(stats);
        true
    }
}

fn matches_draws(scene: &ScenePass, draws: &[(usize, u32, u32)], cached: &[Draw]) -> bool {
    let mut expected = cached.iter();
    for &(index, start, count) in draws {
        if count == 0 {
            continue;
        }
        let Some(item) = scene.items.get(index) else {
            return false;
        };
        if item.shadow {
            continue;
        }
        let Some(old) = expected.next() else {
            return false;
        };
        if old.key != item.key
            || old.start != start
            || Some(old.end) != start.checked_add(count)
            || scene.pipelines.get(&item.key) != Some(&old.pipeline)
            || scene.materials.bind(item.material) != Some(&old.material)
        {
            return false;
        }
    }
    expected.next().is_none()
}

fn record_bundle(
    scene: &ScenePass,
    device: &wgpu::Device,
    cached: &CachedSpan,
) -> wgpu::RenderBundle {
    let mut encoder = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
        label: Some("exact scene span"),
        color_formats: &[Some(super::COLOUR_FORMAT)],
        depth_stencil: Some(wgpu::RenderBundleDepthStencil {
            format: super::DEPTH_FORMAT,
            depth_read_only: false,
            stencil_read_only: true,
        }),
        sample_count: scene.sample_count,
        multiview: None,
    });
    encoder.set_bind_group(0, &cached.camera, &[]);
    encoder.set_vertex_buffer(0, cached.vertices.slice(..));
    encoder.set_index_buffer(cached.indices.slice(..), wgpu::IndexFormat::Uint32);
    let mut current = None;
    for draw in &cached.draws {
        if current != Some(draw.key) {
            encoder.set_pipeline(&draw.pipeline);
            current = Some(draw.key);
        }
        encoder.set_bind_group(1, &draw.material, &[]);
        encoder.draw_indexed(draw.start..draw.end, 0, 0..1);
    }
    encoder.finish(&wgpu::RenderBundleDescriptor {
        label: Some("exact scene span"),
    })
}
