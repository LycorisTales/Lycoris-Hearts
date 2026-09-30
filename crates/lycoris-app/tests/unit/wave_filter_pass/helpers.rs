impl WaveFilterPass {
    pub(crate) fn resources(&self) -> (wgpu::TextureView, usize, usize) {
        (
            self.snapshot.clone(),
            self.vertex_capacity,
            self.index_capacity,
        )
    }
}
