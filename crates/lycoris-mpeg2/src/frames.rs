//! Picture buffers. A frame holds Y, Cb and Cr of the macroblock-aligned
//! coded size back to back, so a frame whose coded size equals its display
//! size is already tightly packed `yuv420p`.

#[derive(Debug, Clone, Default)]
pub struct Frame {
    data: Vec<u8>,
    /// Luma size, multiples of 16.
    width: usize,
    height: usize,
}

impl Frame {
    /// Resizes to `width` x `height` luma samples (multiples of 16) and
    /// fills every plane with mid-grey, the stand-in for a missing
    /// reference. Keeps the allocation when the size is unchanged.
    pub fn allocate(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        self.data.clear();
        self.data.resize(width * height * 3 / 2, 128);
    }

    pub const fn width(&self) -> usize {
        self.width
    }

    pub const fn height(&self) -> usize {
        self.height
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Y, Cb, Cr.
    pub fn planes(&self) -> [&[u8]; 3] {
        let (luma, chroma) = self.data.split_at(self.width * self.height);
        let (cb, cr) = chroma.split_at(chroma.len() / 2);
        [luma, cb, cr]
    }

    pub fn planes_mut(&mut self) -> [&mut [u8]; 3] {
        let (luma, chroma) = self.data.split_at_mut(self.width * self.height);
        let half = chroma.len() / 2;
        let (cb, cr) = chroma.split_at_mut(half);
        [luma, cb, cr]
    }
}
