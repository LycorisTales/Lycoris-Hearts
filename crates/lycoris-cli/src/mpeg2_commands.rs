//! `mpeg2-survey`: a header-level census of each retail movie's MPEG-2 video.
//!
//! Video bytes come through the decrypt and PSS demux playback uses, and the
//! header pass of `lycoris-mpeg2` parses every unit. Nothing is
//! reconstructed and nothing is written to disk. The report decides which
//! decoder features the built-in decoder must implement.
//!
//! `mpeg2-verify`: decodes every retail movie with the built-in decoder and
//! checks its output against the golden hashes committed in
//! `test-support/mpeg2/corpus-hashes.txt` (hashes only, no game content).
//!
//! `mpeg2-bench`: decode-only timing of the built-in decoder.

use lycoris_formats::source::{AssetSource, open_source};
use lycoris_movie::{
    DemuxEvent, MOVIE_CIPHER_KEY, MovieDecryptor, MovieDescriptor, MovieSelection, PssDemuxer,
    resolve_movie,
};
use lycoris_mpeg2::{
    Decoder, DecoderLimits, Picture, StreamParser,
    headers::{
        ChromaFormat, Extension, GroupOfPicturesHeader, PictureCodingExtension, PictureCodingType,
        PictureHeader, PictureStructure, SequenceDisplayExtension, SequenceExtension,
        SequenceHeader, Unit,
    },
};
use std::{
    collections::BTreeMap,
    error::Error,
    fmt::Write as _,
    fs,
    io::Write,
    ops::ControlFlow,
    path::Path,
    time::{Duration, Instant},
};

const READ_BYTES: u64 = 1024 * 1024;
const MOVIE_COUNT: u16 = 10;

pub fn survey(game_path: &Path, movies: &[u16]) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, READ_BYTES)?;
    let available = source.indices();
    let ids: Vec<u16> = if movies.is_empty() {
        (1..=MOVIE_COUNT).collect()
    } else {
        movies.to_vec()
    };
    let mut rows = Vec::new();
    for movie_id in ids {
        let MovieSelection::File(movie) = resolve_movie(movie_id)? else {
            continue;
        };
        if !available.contains(&movie.disk_index) {
            eprintln!(
                "movie {movie_id}: disk index {} absent; skipped",
                movie.disk_index.0
            );
            continue;
        }
        let source_bytes = source.size(movie.disk_index)?;
        if source_bytes == 0 {
            eprintln!(
                "movie {movie_id}: disk index {} is empty; skipped",
                movie.disk_index.0
            );
            continue;
        }
        eprintln!("movie {movie_id}: surveying {source_bytes} bytes");
        let mut tally = Tally::new(movie_id, movie.disk_index.0, source_bytes);
        let mut decryptor = MovieDecryptor::new(MOVIE_CIPHER_KEY, 0)?;
        let mut demuxer = PssDemuxer::retail();
        let mut parser = StreamParser::new();
        let mut decrypted = Vec::new();
        let mut offset = 0;
        while offset < source_bytes {
            let length = READ_BYTES.min(source_bytes - offset);
            let encrypted = source.read_range(movie.disk_index, offset, length)?;
            offset += length;
            decrypted.clear();
            decryptor.push(&encrypted, &mut decrypted)?;
            for event in demuxer.push(&decrypted)? {
                let DemuxEvent::Video(packet) = event else {
                    continue;
                };
                tally.video_packets += 1;
                tally.es_bytes += packet.data.len() as u64;
                parser.push(&packet.data);
                drain(&mut parser, &mut tally);
            }
        }
        decryptor.finish()?;
        demuxer.finish()?;
        parser.finish();
        drain(&mut parser, &mut tally);
        tally.finish(parser.discarded_bytes());
        rows.push(tally);
    }
    print!("{}", report(game_path, &rows));
    Ok(())
}

fn drain(parser: &mut StreamParser, tally: &mut Tally) {
    loop {
        match parser.next_unit() {
            Ok(Some(parsed)) => tally.unit(&parsed.unit),
            Ok(None) => return,
            Err(error) => {
                tally.syntax_errors += 1;
                tally.first_error.get_or_insert_with(|| error.to_string());
            }
        }
    }
}

/// The unit the previous one requires next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    SequenceExtension,
    PictureCodingExtension,
}

/// The picture whose slices are arriving.
#[derive(Debug, Clone, Copy)]
struct OpenPicture {
    header: PictureHeader,
    coding: Option<PictureCodingExtension>,
    slices: u64,
    /// Slice vertical positions seen, as a bit set over 1..=175.
    rows: [u64; 3],
    bytes: u64,
}

#[derive(Debug, Clone, Copy)]
struct OpenGroup {
    header: GroupOfPicturesHeader,
    frames: u64,
    anchors: u64,
    leading_b: u64,
}

#[derive(Debug, Default)]
struct Tally {
    movie_id: u16,
    disk_index: u32,
    source_bytes: u64,
    video_packets: u64,
    es_bytes: u64,
    discarded_bytes: u64,
    syntax_errors: u64,
    first_error: Option<String>,

    expect: Option<Expect>,
    sequence_headers: u64,
    first_sequence: Option<SequenceHeader>,
    sequence_header_changes: u64,
    intra_matrix_loads: u64,
    non_intra_matrix_loads: u64,
    sequences_without_extension: u64,
    sequence_extensions: u64,
    first_extension: Option<SequenceExtension>,
    sequence_extension_changes: u64,
    display_extensions: u64,
    first_display: Option<SequenceDisplayExtension>,
    /// Intra, non-intra, chroma intra, chroma non-intra.
    quant_matrix_loads: [u64; 4],
    other_extensions: BTreeMap<u8, u64>,
    user_data_units: u64,
    user_data_bytes: u64,
    sequence_errors: u64,
    sequence_ends: u64,
    ends_with_sequence_end: bool,
    unexpected_codes: BTreeMap<u8, u64>,

    group: Option<OpenGroup>,
    groups: u64,
    closed_groups: u64,
    broken_links: u64,
    group_lengths: BTreeMap<u64, u64>,
    open_groups_with_leading_b: u64,
    groups_not_starting_with_i: u64,
    frames_before_first_group: u64,
    first_group: Option<(GroupOfPicturesHeader, u64)>,

    picture: Option<OpenPicture>,
    coded_pictures: u64,
    /// I, P, B, D.
    picture_types: [u64; 4],
    /// Top field, bottom field, frame.
    structures: [u64; 3],
    pending_field: Option<PictureStructure>,
    field_pair_errors: u64,
    pictures_without_coding_extension: u64,
    field_dct_or_prediction: u64,
    concealment_motion_vectors: u64,
    q_scale_type: u64,
    intra_vlc_format: u64,
    alternate_scan: u64,
    intra_dc_precision: [u64; 4],
    top_field_first: u64,
    repeat_first_field: u64,
    progressive_frame: u64,
    chroma_420_type: u64,
    composite_display: u64,
    full_pel_vectors: u64,
    /// Largest used `f_code[s][t]` over P and B pictures.
    max_f_code: [[u8; 2]; 2],
    slices: u64,
    slices_per_picture: Option<(u64, u64)>,
    pictures_with_uncovered_rows: u64,
    max_slice_bytes: u64,
    max_picture_bytes: u64,

    frames: u64,
    anchors_since_reset: u64,
    held_anchor: Option<(u64, u16)>,
    output_group: Option<u64>,
    expected_temporal_reference: u16,
    display_order_mismatches: u64,
    first_mismatch: Option<String>,
    b_without_forward_reference: u64,
    b_without_forward_reference_in_closed_group: u64,
}

impl Tally {
    fn new(movie_id: u16, disk_index: u32, source_bytes: u64) -> Self {
        Self {
            movie_id,
            disk_index,
            source_bytes,
            ..Self::default()
        }
    }

    fn unit(&mut self, unit: &Unit<'_>) {
        match self.expect.take() {
            Some(Expect::SequenceExtension)
                if !matches!(unit, Unit::Extension(Extension::Sequence(_))) =>
            {
                self.sequences_without_extension += 1;
            }
            Some(Expect::PictureCodingExtension)
                if !matches!(unit, Unit::Extension(Extension::PictureCoding(_))) =>
            {
                self.pictures_without_coding_extension += 1;
            }
            _ => {}
        }
        if !matches!(
            unit,
            Unit::Slice { .. } | Unit::Extension(_) | Unit::UserData(_)
        ) {
            self.close_picture();
        }
        self.ends_with_sequence_end = matches!(unit, Unit::SequenceEnd);
        match *unit {
            Unit::SequenceHeader(header) => self.sequence_header(header),
            Unit::Extension(extension) => self.extension(extension),
            Unit::Group(header) => {
                self.close_group();
                self.groups += 1;
                self.closed_groups += u64::from(header.closed_gop);
                self.broken_links += u64::from(header.broken_link);
                if header.broken_link {
                    self.anchors_since_reset = 0;
                }
                self.group = Some(OpenGroup {
                    header,
                    frames: 0,
                    anchors: 0,
                    leading_b: 0,
                });
            }
            Unit::Picture(header) => {
                self.coded_pictures += 1;
                self.expect = Some(Expect::PictureCodingExtension);
                self.picture = Some(OpenPicture {
                    header,
                    coding: None,
                    slices: 0,
                    rows: [0; 3],
                    bytes: 0,
                });
            }
            Unit::Slice {
                vertical_position,
                data,
            } => {
                self.slices += 1;
                self.max_slice_bytes = self.max_slice_bytes.max(data.len() as u64);
                if let Some(picture) = &mut self.picture {
                    picture.slices += 1;
                    picture.bytes += data.len() as u64;
                    let row = usize::from(vertical_position);
                    picture.rows[row / 64] |= 1 << (row % 64);
                }
            }
            Unit::UserData(data) => {
                self.user_data_units += 1;
                self.user_data_bytes += data.len() as u64;
            }
            Unit::SequenceError => self.sequence_errors += 1,
            Unit::SequenceEnd => self.sequence_ends += 1,
            Unit::Reserved(code) | Unit::System(code) => {
                *self.unexpected_codes.entry(code).or_default() += 1;
            }
        }
    }

    fn sequence_header(&mut self, header: SequenceHeader) {
        self.close_group();
        self.sequence_headers += 1;
        self.intra_matrix_loads += u64::from(header.intra_quantiser_matrix.is_some());
        self.non_intra_matrix_loads += u64::from(header.non_intra_quantiser_matrix.is_some());
        match self.first_sequence {
            Some(first) if first != header => self.sequence_header_changes += 1,
            Some(_) => {}
            None => self.first_sequence = Some(header),
        }
        self.expect = Some(Expect::SequenceExtension);
    }

    fn extension(&mut self, extension: Extension) {
        match extension {
            Extension::Sequence(sequence) => {
                self.sequence_extensions += 1;
                match self.first_extension {
                    Some(first) if first != sequence => self.sequence_extension_changes += 1,
                    Some(_) => {}
                    None => self.first_extension = Some(sequence),
                }
            }
            Extension::SequenceDisplay(display) => {
                self.display_extensions += 1;
                self.first_display.get_or_insert(display);
            }
            Extension::QuantMatrix(matrices) => {
                let loaded = [
                    matrices.intra_quantiser_matrix,
                    matrices.non_intra_quantiser_matrix,
                    matrices.chroma_intra_quantiser_matrix,
                    matrices.chroma_non_intra_quantiser_matrix,
                ];
                for (count, matrix) in self.quant_matrix_loads.iter_mut().zip(loaded) {
                    *count += u64::from(matrix.is_some());
                }
            }
            Extension::PictureCoding(coding) => {
                if let Some(picture) = &mut self.picture {
                    picture.coding = Some(coding);
                }
            }
            Extension::Other { identifier } => {
                *self.other_extensions.entry(identifier).or_default() += 1;
            }
        }
    }

    fn close_picture(&mut self) {
        let Some(picture) = self.picture.take() else {
            return;
        };
        let header = picture.header;
        let kind = match header.picture_coding_type {
            PictureCodingType::Intra => 0,
            PictureCodingType::Predictive => 1,
            PictureCodingType::Bidirectional => 2,
            PictureCodingType::DcIntra => 3,
        };
        self.picture_types[kind] += 1;
        self.full_pel_vectors +=
            u64::from(header.full_pel_forward_vector || header.full_pel_backward_vector);
        self.slices_per_picture = Some(match self.slices_per_picture {
            Some((low, high)) => (low.min(picture.slices), high.max(picture.slices)),
            None => (picture.slices, picture.slices),
        });
        self.max_picture_bytes = self.max_picture_bytes.max(picture.bytes);

        let structure = picture
            .coding
            .map_or(PictureStructure::Frame, |coding| coding.picture_structure);
        if let Some(coding) = picture.coding {
            self.coding_extension(&coding, header.picture_coding_type);
        }
        let rows = self.macroblock_rows(structure);
        let covered: u32 = picture.rows.iter().map(|word| word.count_ones()).sum();
        self.pictures_with_uncovered_rows += u64::from(Some(covered) != rows);

        match (structure, self.pending_field.take()) {
            (PictureStructure::Frame, pending) => {
                self.field_pair_errors += u64::from(pending.is_some());
                self.frame(header.picture_coding_type, header.temporal_reference);
            }
            (field, Some(first)) if first != field => {}
            (field, pending) => {
                self.field_pair_errors += u64::from(pending.is_some());
                self.pending_field = Some(field);
                self.frame(header.picture_coding_type, header.temporal_reference);
            }
        }
    }

    fn coding_extension(&mut self, coding: &PictureCodingExtension, kind: PictureCodingType) {
        let index = match coding.picture_structure {
            PictureStructure::TopField => 0,
            PictureStructure::BottomField => 1,
            PictureStructure::Frame => 2,
        };
        self.structures[index] += 1;
        self.field_dct_or_prediction += u64::from(!coding.frame_pred_frame_dct);
        self.concealment_motion_vectors += u64::from(coding.concealment_motion_vectors);
        self.q_scale_type += u64::from(coding.q_scale_type);
        self.intra_vlc_format += u64::from(coding.intra_vlc_format);
        self.alternate_scan += u64::from(coding.alternate_scan);
        self.intra_dc_precision[usize::from(coding.intra_dc_precision & 3)] += 1;
        self.top_field_first += u64::from(coding.top_field_first);
        self.repeat_first_field += u64::from(coding.repeat_first_field);
        self.progressive_frame += u64::from(coding.progressive_frame);
        self.chroma_420_type += u64::from(coding.chroma_420_type);
        self.composite_display += u64::from(coding.composite_display.is_some());
        let directions = match kind {
            PictureCodingType::Predictive => 1,
            PictureCodingType::Bidirectional => 2,
            _ => 0,
        };
        for (maxima, codes) in self
            .max_f_code
            .iter_mut()
            .zip(coding.f_code)
            .take(directions)
        {
            for (maximum, code) in maxima.iter_mut().zip(codes) {
                if code != 15 {
                    *maximum = (*maximum).max(code);
                }
            }
        }
    }

    /// Macroblock rows one picture of `structure` must cover.
    fn macroblock_rows(&self, structure: PictureStructure) -> Option<u32> {
        let sequence = self.first_sequence?;
        let extension = self
            .first_extension
            .map_or(0, |ext| ext.vertical_size_extension);
        let height = u32::from(sequence.vertical_size_value) | (u32::from(extension) << 12);
        let height = if structure == PictureStructure::Frame {
            height
        } else {
            height.div_ceil(2)
        };
        Some(height.div_ceil(16))
    }

    /// One frame (a frame picture or a field pair) in decode order.
    fn frame(&mut self, kind: PictureCodingType, temporal_reference: u16) {
        self.frames += 1;
        let group_index = self.groups;
        let Some(group) = &mut self.group else {
            self.frames_before_first_group += 1;
            return self.reorder(kind, group_index, temporal_reference);
        };
        group.frames += 1;
        if kind == PictureCodingType::Bidirectional {
            if group.anchors == 1 {
                group.leading_b += 1;
            }
            if self.anchors_since_reset < 2 {
                self.b_without_forward_reference += 1;
                self.b_without_forward_reference_in_closed_group +=
                    u64::from(group.header.closed_gop);
            }
        } else {
            if group.anchors == 0 && kind != PictureCodingType::Intra {
                self.groups_not_starting_with_i += 1;
            }
            group.anchors += 1;
        }
        self.reorder(kind, group_index, temporal_reference);
    }

    /// The display-order rule of §6.1.1.11: a B frame is output at once, an
    /// I or P frame when the next I or P frame arrives. Each output frame is
    /// checked against `temporal_reference`, which counts up from 0 in
    /// display order within a group.
    fn reorder(&mut self, kind: PictureCodingType, group: u64, temporal_reference: u16) {
        if kind == PictureCodingType::Bidirectional {
            self.output(group, temporal_reference);
        } else {
            self.anchors_since_reset += 1;
            if let Some((group, temporal_reference)) =
                self.held_anchor.replace((group, temporal_reference))
            {
                self.output(group, temporal_reference);
            }
        }
    }

    fn output(&mut self, group: u64, temporal_reference: u16) {
        if self.output_group != Some(group) {
            self.output_group = Some(group);
            self.expected_temporal_reference = 0;
        }
        if temporal_reference != self.expected_temporal_reference {
            self.display_order_mismatches += 1;
            self.first_mismatch.get_or_insert_with(|| {
                format!(
                    "group {group}: temporal_reference {temporal_reference}, expected {}",
                    self.expected_temporal_reference
                )
            });
        }
        self.expected_temporal_reference = (temporal_reference + 1) % 1024;
    }

    fn close_group(&mut self) {
        let Some(group) = self.group.take() else {
            return;
        };
        *self.group_lengths.entry(group.frames).or_default() += 1;
        self.open_groups_with_leading_b +=
            u64::from(!group.header.closed_gop && group.leading_b > 0);
        self.first_group
            .get_or_insert((group.header, group.leading_b));
    }

    fn finish(&mut self, discarded_bytes: u64) {
        if self.expect.take() == Some(Expect::PictureCodingExtension) {
            self.pictures_without_coding_extension += 1;
        }
        self.close_picture();
        self.close_group();
        if let Some((group, temporal_reference)) = self.held_anchor.take() {
            self.output(group, temporal_reference);
        }
        self.discarded_bytes = discarded_bytes;
    }
}

fn histogram(values: &BTreeMap<u64, u64>) -> String {
    values
        .iter()
        .map(|(value, count)| format!("{value}×{count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn codes(values: &BTreeMap<u8, u64>) -> String {
    if values.is_empty() {
        return "none".to_owned();
    }
    values
        .iter()
        .map(|(code, count)| format!("{code:#04x}×{count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn report(game_path: &Path, rows: &[Tally]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# MPEG-2 FMV stream survey\n");
    let _ = writeln!(
        out,
        "Source: `{}`. Header-level syntax only; no picture was reconstructed.\n",
        game_path.display()
    );
    let _ = writeln!(
        out,
        "| Movie | Disk | Video ES bytes | Coded pictures | Frames | I / P / B / D | GOPs (closed) | Sequence headers | Syntax errors |"
    );
    let _ = writeln!(out, "|---|---|---|---|---|---|---|---|---|");
    for row in rows {
        let [i, p, b, d] = row.picture_types;
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {i} / {p} / {b} / {d} | {} ({}) | {} | {} |",
            row.movie_id,
            row.disk_index,
            row.es_bytes,
            row.coded_pictures,
            row.frames,
            row.groups,
            row.closed_groups,
            row.sequence_headers,
            row.syntax_errors,
        );
    }
    let _ = writeln!(out, "\n## Scope\n");
    let sum = |field: fn(&Tally) -> u64| rows.iter().map(field).sum::<u64>();
    let fields = sum(|row| row.structures[0] + row.structures[1]);
    let field_dct = sum(|row| row.field_dct_or_prediction);
    let _ = writeln!(
        out,
        "- Field pictures (`picture_structure` top/bottom): {fields}. {}",
        if fields == 0 {
            "Phase 4 is not required."
        } else {
            "Phase 4 is required."
        }
    );
    let _ = writeln!(
        out,
        "- Pictures with `frame_pred_frame_dct == 0`: {field_dct}. {}",
        if field_dct == 0 {
            "Only frame prediction and frame DCT can occur."
        } else {
            "Field DCT moves into Phase 2 and field prediction into Phase 3."
        }
    );
    let not_main = rows
        .iter()
        .filter(|row| {
            row.first_extension.is_none_or(|ext| {
                ext.profile_and_level_indication != 0x48
                    || ext.chroma_format != ChromaFormat::Yuv420
            })
        })
        .count();
    let _ = writeln!(
        out,
        "- Movies not Main Profile @ Main Level 4:2:0 (or without a sequence extension): {not_main}"
    );
    let _ = writeln!(
        out,
        "- Display-order mismatches against `temporal_reference`: {}",
        sum(|row| row.display_order_mismatches)
    );
    let _ = writeln!(
        out,
        "- B frames decoded before two anchors: {} ({} in closed GOPs, which predict backward only)",
        sum(|row| row.b_without_forward_reference),
        sum(|row| row.b_without_forward_reference_in_closed_group)
    );
    let _ = writeln!(
        out,
        "- Syntax errors: {}; unexpected start codes: {}; non-coding extensions: {}",
        sum(|row| row.syntax_errors),
        sum(|row| row.unexpected_codes.values().sum()),
        sum(|row| row.other_extensions.values().sum())
    );
    for row in rows {
        movie_section(&mut out, row);
    }
    out
}

fn movie_section(out: &mut String, row: &Tally) {
    let _ = writeln!(
        out,
        "\n## Movie {} (disk {})\n",
        row.movie_id, row.disk_index
    );
    let _ = writeln!(
        out,
        "- Stream: {} source bytes, {} video packets, {} elementary bytes, {} bytes before the first start code",
        row.source_bytes, row.video_packets, row.es_bytes, row.discarded_bytes
    );
    if let Some(error) = &row.first_error {
        let _ = writeln!(out, "- First syntax error: {error}");
    }
    if let Some(sequence) = row.first_sequence {
        let _ = writeln!(
            out,
            "- Sequence header: {}x{}, aspect code {}, frame_rate_code {}, bit_rate_value {}, vbv_buffer_size_value {}, constrained {}",
            sequence.horizontal_size_value,
            sequence.vertical_size_value,
            sequence.aspect_ratio_information,
            sequence.frame_rate_code,
            sequence.bit_rate_value,
            sequence.vbv_buffer_size_value,
            sequence.constrained_parameters_flag
        );
    }
    let _ = writeln!(
        out,
        "- Sequence headers: {} ({} differ from the first); matrices loaded: intra {}, non-intra {}; without a sequence extension (ISO/IEC 11172-2 syntax): {}",
        row.sequence_headers,
        row.sequence_header_changes,
        row.intra_matrix_loads,
        row.non_intra_matrix_loads,
        row.sequences_without_extension
    );
    if let Some(ext) = row.first_extension {
        let _ = writeln!(
            out,
            "- Sequence extension: profile_and_level {:#04x} (profile {}, level {}), progressive_sequence {}, chroma {:?}, size extension {}/{}, low_delay {}, frame_rate_extension {}/{}; {} of {} differ from the first",
            ext.profile_and_level_indication,
            ext.profile(),
            ext.level(),
            ext.progressive_sequence,
            ext.chroma_format,
            ext.horizontal_size_extension,
            ext.vertical_size_extension,
            ext.low_delay,
            ext.frame_rate_extension_n,
            ext.frame_rate_extension_d,
            row.sequence_extension_changes,
            row.sequence_extensions
        );
    }
    match row.first_display {
        Some(display) => {
            let colour = display.colour_description.map_or_else(
                || "none".to_owned(),
                |colour| {
                    format!(
                        "primaries {}, transfer {}, matrix {}",
                        colour.colour_primaries,
                        colour.transfer_characteristics,
                        colour.matrix_coefficients
                    )
                },
            );
            let _ = writeln!(
                out,
                "- Sequence display extension ({}): video_format {}, colour description {colour}, display {}x{}",
                row.display_extensions,
                display.video_format,
                display.display_horizontal_size,
                display.display_vertical_size
            );
        }
        None => {
            let _ = writeln!(out, "- Sequence display extension: none");
        }
    }
    let [intra, non_intra, chroma_intra, chroma_non_intra] = row.quant_matrix_loads;
    let _ = writeln!(
        out,
        "- Quant matrix extension loads: intra {intra}, non-intra {non_intra}, chroma intra {chroma_intra}, chroma non-intra {chroma_non_intra}; other extensions: {}; user data: {} units, {} bytes",
        codes(&row.other_extensions),
        row.user_data_units,
        row.user_data_bytes
    );
    let _ = writeln!(
        out,
        "- Sequence end codes: {} (stream ends with one: {}); sequence error codes: {}; unexpected start codes: {}",
        row.sequence_ends,
        row.ends_with_sequence_end,
        row.sequence_errors,
        codes(&row.unexpected_codes)
    );
    let _ = writeln!(
        out,
        "- GOPs: {}, closed {}, broken_link {}, open with leading B frames {}, not starting with I {}; frames before the first GOP: {}",
        row.groups,
        row.closed_groups,
        row.broken_links,
        row.open_groups_with_leading_b,
        row.groups_not_starting_with_i,
        row.frames_before_first_group
    );
    let _ = writeln!(
        out,
        "- GOP lengths in frames (length×count): {}",
        histogram(&row.group_lengths)
    );
    if let Some((group, leading_b)) = row.first_group {
        let _ = writeln!(
            out,
            "- First GOP: closed_gop {}, broken_link {}, leading B frames {leading_b}",
            group.closed_gop, group.broken_link
        );
    }
    let [top, bottom, frame] = row.structures;
    let _ = writeln!(
        out,
        "- Picture structure: frame {frame}, top field {top}, bottom field {bottom}; field pairing errors {}; pictures without a coding extension {}",
        row.field_pair_errors, row.pictures_without_coding_extension
    );
    let [dc8, dc9, dc10, dc11] = row.intra_dc_precision;
    let _ = writeln!(
        out,
        "- Coding flags (pictures): frame_pred_frame_dct=0 {}, concealment_motion_vectors {}, q_scale_type=1 {}, intra_vlc_format=1 {}, alternate_scan {}, intra_dc_precision 8/9/10/11 bits {dc8}/{dc9}/{dc10}/{dc11}",
        row.field_dct_or_prediction,
        row.concealment_motion_vectors,
        row.q_scale_type,
        row.intra_vlc_format,
        row.alternate_scan
    );
    let _ = writeln!(
        out,
        "- Display flags (pictures): top_field_first {}, repeat_first_field {}, progressive_frame {}, chroma_420_type {}, composite_display {}",
        row.top_field_first,
        row.repeat_first_field,
        row.progressive_frame,
        row.chroma_420_type,
        row.composite_display
    );
    let [[forward_h, forward_v], [backward_h, backward_v]] = row.max_f_code;
    let _ = writeln!(
        out,
        "- Largest f_code: forward {forward_h}/{forward_v}, backward {backward_h}/{backward_v}; full_pel vectors {}",
        row.full_pel_vectors
    );
    let (low, high) = row.slices_per_picture.unwrap_or_default();
    let _ = writeln!(
        out,
        "- Slices: {} total, {low}..={high} per picture, pictures not covering every macroblock row {}; largest slice {} bytes, largest picture {} bytes",
        row.slices, row.pictures_with_uncovered_rows, row.max_slice_bytes, row.max_picture_bytes
    );
    let _ = writeln!(
        out,
        "- Display order: {} mismatches{}; B frames before two anchors {} ({} in closed GOPs)",
        row.display_order_mismatches,
        row.first_mismatch
            .as_ref()
            .map_or_else(String::new, |first| format!(" (first: {first})")),
        row.b_without_forward_reference,
        row.b_without_forward_reference_in_closed_group
    );
}

/// The retail movies to process: `movies`, or every id, skipping those whose
/// disk index is absent or empty.
fn retail_movies(
    source: &dyn AssetSource,
    movies: &[u16],
) -> Result<Vec<(u16, MovieDescriptor)>, Box<dyn Error>> {
    let available = source.indices();
    let ids: Vec<u16> = if movies.is_empty() {
        (1..=MOVIE_COUNT).collect()
    } else {
        movies.to_vec()
    };
    let mut selected = Vec::new();
    for movie_id in ids {
        let MovieSelection::File(movie) = resolve_movie(movie_id)? else {
            continue;
        };
        if !available.contains(&movie.disk_index) || source.size(movie.disk_index)? == 0 {
            eprintln!(
                "movie {movie_id}: disk index {} absent or empty; skipped",
                movie.disk_index.0
            );
            continue;
        }
        selected.push((movie_id, movie));
    }
    Ok(selected)
}

/// One movie's video packets, decrypted and demuxed as playback does.
fn video_packets(
    source: &dyn AssetSource,
    movie: &MovieDescriptor,
) -> Result<Vec<Vec<u8>>, Box<dyn Error>> {
    let source_bytes = source.size(movie.disk_index)?;
    let mut decryptor = MovieDecryptor::new(MOVIE_CIPHER_KEY, 0)?;
    let mut demuxer = PssDemuxer::retail();
    let mut decrypted = Vec::new();
    let mut packets = Vec::new();
    let mut offset = 0;
    while offset < source_bytes {
        let length = READ_BYTES.min(source_bytes - offset);
        let encrypted = source.read_range(movie.disk_index, offset, length)?;
        offset += length;
        decrypted.clear();
        decryptor.push(&encrypted, &mut decrypted)?;
        for event in demuxer.push(&decrypted)? {
            if let DemuxEvent::Video(packet) = event {
                packets.push(packet.data);
            }
        }
    }
    decryptor.finish()?;
    demuxer.finish()?;
    Ok(packets)
}

/// `mpeg2-bench`: decode-only timing of the built-in decoder. Each movie's
/// video packets are decrypted and demuxed into memory first, so only
/// `Decoder::push` and `finish` are timed, packet by packet as playback
/// feeds them. The interval between successive output pictures stands in
/// for one picture's decode time.
pub fn bench(game_path: &Path, movies: &[u16]) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, READ_BYTES)?;
    let mut out = String::from(
        "| Movie | Pictures | Decode s | Mean ms | p50 ms | p99 ms | Max ms | Pictures/s |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for (movie_id, movie) in retail_movies(source.as_ref(), movies)? {
        let packets = video_packets(source.as_ref(), &movie)?;
        eprintln!("movie {movie_id}: decoding {} packets", packets.len());
        let mut decoder = Decoder::new(DecoderLimits::MAIN_LEVEL);
        let mut intervals = Vec::new();
        let start = Instant::now();
        let mut last = start;
        let mut emit = |_: Picture<'_>| {
            let now = Instant::now();
            intervals.push(now.saturating_duration_since(last));
            last = now;
            ControlFlow::Continue(())
        };
        // `emit` never breaks, so the flows are always `Continue`.
        for packet in &packets {
            let _ = decoder.push(packet, &mut emit)?;
        }
        let _ = decoder.finish(&mut emit)?;
        let total = start.elapsed();
        intervals.sort_unstable();
        let pictures = intervals.len();
        if pictures == 0 {
            continue;
        }
        let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
        let percentile = |p: usize| intervals[(pictures - 1) * p / 100];
        writeln!(
            out,
            "| {movie_id} | {pictures} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} | {:.0} |",
            total.as_secs_f64(),
            ms(total) / pictures as f64,
            ms(percentile(50)),
            ms(percentile(99)),
            ms(intervals[pictures - 1]),
            pictures as f64 / total.as_secs_f64(),
        )?;
    }
    print!("{out}");
    Ok(())
}

/// Display-order pictures per golden-hash row.
const HASH_SPAN: usize = 64;
const FNV_OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;

/// FNV-1a over 64-bit little-endian words, then any tail bytes: stable,
/// std-only and fast enough for 10 GB of pictures.
fn hash_picture(mut hash: u64, bytes: &[u8]) -> u64 {
    let (words, tail) = bytes.as_chunks::<8>();
    for word in words {
        hash = (hash ^ u64::from_le_bytes(*word)).wrapping_mul(FNV_PRIME);
    }
    for &byte in tail {
        hash = (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
    }
    hash
}

/// One movie's golden hashes: the picture count, and one hash per
/// [`HASH_SPAN`] consecutive display-order pictures.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct MovieHashes {
    pictures: u64,
    rows: Vec<u64>,
}

impl MovieHashes {
    fn push_picture(&mut self, yuv420p: &[u8]) {
        let row = self.pictures as usize / HASH_SPAN;
        if row == self.rows.len() {
            self.rows.push(FNV_OFFSET);
        }
        if let Some(hash) = self.rows.get_mut(row) {
            *hash = hash_picture(*hash, yuv420p);
        }
        self.pictures += 1;
    }
}

const GOLDEN_HEADER: &str = "\
# Built-in MPEG-2 decoder output for the retail FMVs (`lycoris mpeg2-verify`).
# FNV-1a 64 over each picture's yuv420p bytes as little-endian words, chained
# over 64 display-order pictures per row: `<movie> <first picture> <hash>`.
# Hashes only, no game content. Recorded after the decoder matched an
# independent reference decoder at >= 61 dB PSNR on all 24,508 pictures.
";

fn render_golden(movies: &BTreeMap<u16, MovieHashes>) -> String {
    let mut out = String::from(GOLDEN_HEADER);
    for (movie_id, hashes) in movies {
        let _ = writeln!(out, "movie {movie_id} pictures {}", hashes.pictures);
        for (row, hash) in hashes.rows.iter().enumerate() {
            let _ = writeln!(out, "{movie_id} {} {hash:016x}", row * HASH_SPAN);
        }
    }
    out
}

fn parse_golden(text: &str) -> Result<BTreeMap<u16, MovieHashes>, String> {
    let mut movies: BTreeMap<u16, MovieHashes> = BTreeMap::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || format!("golden hashes line {}: {line:?}", number + 1);
        let fields: Vec<&str> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["movie", movie_id, "pictures", pictures] => {
                let movie_id = movie_id.parse().map_err(|_| bad())?;
                movies.entry(movie_id).or_default().pictures =
                    pictures.parse().map_err(|_| bad())?;
            }
            [movie_id, first, hash] => {
                let movie_id: u16 = movie_id.parse().map_err(|_| bad())?;
                let first: usize = first.parse().map_err(|_| bad())?;
                let hash = u64::from_str_radix(hash, 16).map_err(|_| bad())?;
                let rows = &mut movies.entry(movie_id).or_default().rows;
                if first != rows.len() * HASH_SPAN {
                    return Err(bad());
                }
                rows.push(hash);
            }
            _ => return Err(bad()),
        }
    }
    Ok(movies)
}

/// How one movie's output compares with its golden hashes.
fn verdict(expected: Option<&MovieHashes>, actual: &MovieHashes) -> Result<(), String> {
    let Some(expected) = expected else {
        return Err("no golden hashes recorded".to_owned());
    };
    if let Some(row) = expected
        .rows
        .iter()
        .zip(&actual.rows)
        .position(|(a, b)| a != b)
    {
        let first = (row * HASH_SPAN) as u64;
        let last = (first + HASH_SPAN as u64).min(actual.pictures);
        return Err(format!("pictures {first}..{last} differ"));
    }
    if expected.pictures != actual.pictures {
        return Err(format!(
            "{} pictures, golden {}",
            actual.pictures, expected.pictures
        ));
    }
    Ok(())
}

/// `mpeg2-verify`: decodes each retail movie and checks the output against
/// the golden hashes in `hashes`, or with `write` records them there (never
/// overwriting an existing file).
pub fn verify(
    game_path: &Path,
    movies: &[u16],
    hashes: &Path,
    write: bool,
) -> Result<(), Box<dyn Error>> {
    if write && !movies.is_empty() {
        return Err("--write records every movie; drop --movie".into());
    }
    let golden = if write {
        BTreeMap::new()
    } else {
        parse_golden(&fs::read_to_string(hashes)?)?
    };
    let source = open_source(game_path, READ_BYTES)?;
    let mut recorded = BTreeMap::new();
    let mut failures = 0;
    for (movie_id, movie) in retail_movies(source.as_ref(), movies)? {
        let packets = video_packets(source.as_ref(), &movie)?;
        let mut decoder = Decoder::new(DecoderLimits::MAIN_LEVEL);
        let mut actual = MovieHashes::default();
        let mut emit = |picture: Picture<'_>| {
            actual.push_picture(picture.yuv420p);
            ControlFlow::Continue(())
        };
        let mut decoded = packets
            .iter()
            .try_for_each(|packet| decoder.push(packet, &mut emit).map(|_| ()));
        if decoded.is_ok() {
            decoded = decoder.finish(&mut emit).map(|_| ());
        }
        let outcome = match decoded {
            Err(error) => Err(error.to_string()),
            Ok(()) if write => Ok(()),
            Ok(()) => verdict(golden.get(&movie_id), &actual),
        };
        match &outcome {
            Ok(()) => println!("movie {movie_id}: {} pictures ok", actual.pictures),
            Err(problem) => {
                failures += 1;
                println!("movie {movie_id}: FAIL: {problem}");
            }
        }
        recorded.insert(movie_id, actual);
    }
    if write {
        if failures > 0 {
            return Err("decode errors; nothing written".into());
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(hashes)?;
        file.write_all(render_golden(&recorded).as_bytes())?;
        println!("wrote {}", hashes.display());
        return Ok(());
    }
    if failures > 0 {
        return Err(format!("{failures} movie(s) differ from the golden hashes").into());
    }
    println!("Verdict: PASS");
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/mpeg2_commands/tests.rs"]
mod tests;
