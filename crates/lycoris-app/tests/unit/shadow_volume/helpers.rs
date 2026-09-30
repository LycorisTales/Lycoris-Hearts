impl RetainedVolumes {
    pub(crate) fn check_arena_bytes(&self, inputs: &[VolumeInput<'_>]) -> io::Result<()> {
        let (buffer, _) = self
            .arena
            .as_ref()
            .ok_or_else(|| io::Error::other("no arena"))?;
        for input in inputs {
            let entry = self
                .entries
                .get(&input.key)
                .ok_or_else(|| io::Error::other("no entry"))?;
            let range = &entry.submission.vertex_bytes;
            assert_eq!(entry.submission.vertices, *buffer);
            assert_eq!(entry.submission.count as usize, input.vertices.len());
            assert_eq!(u64::from(entry.submission.first_vertex) * 12, range.start);
            assert_eq!(
                self.arena_bytes
                    .get(range.start as usize..range.end as usize),
                Some(pack_vertices(input.vertices, input.vertices.len() * 12)?.as_slice())
            );
        }
        Ok(())
    }
}
