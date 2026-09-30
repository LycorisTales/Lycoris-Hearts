impl GeometryView {
    pub(crate) fn wave_filter_resources(&self) -> Option<(wgpu::TextureView, usize, usize)> {
        self.wave_filter
            .borrow()
            .as_ref()
            .map(crate::wave_filter_pass::WaveFilterPass::resources)
    }
}
