use super::decoder::DecodedFrame;
use std::{io, ops::Range};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum OutputMarker {
    Ordinary,
    LoopEntry,
    Final,
}

pub fn sample_range(
    marker: OutputMarker,
    final_samples: usize,
    loop_offset: usize,
) -> io::Result<Range<usize>> {
    match marker {
        OutputMarker::Ordinary => Ok(0..1024),
        OutputMarker::Final if (1..=1024).contains(&final_samples) => Ok(0..final_samples),
        OutputMarker::LoopEntry if loop_offset < 1024 => Ok(loop_offset..1024),
        OutputMarker::Final => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid final sample count",
        )),
        OutputMarker::LoopEntry => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid loop sample offset",
        )),
    }
}

pub fn render(
    frame: &DecodedFrame,
    marker: OutputMarker,
    final_samples: usize,
    loop_offset: usize,
    joint: bool,
    output: &mut [[i16; 2]; 1024],
) -> io::Result<usize> {
    let range = sample_range(marker, final_samples, loop_offset)?;
    let mut interleaved = [0i16; 2048];
    frame.write_output_interleaved(joint, &mut interleaved);
    for (dest, source) in output.iter_mut().zip(
        interleaved[range.start * 2..range.end * 2]
            .as_chunks::<2>()
            .0
            .iter(),
    ) {
        *dest = [source[0], source[1]];
    }
    Ok(range.len())
}
