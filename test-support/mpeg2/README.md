# MPEG-2 decoder test data

Two kinds of frozen test data for the built-in decoder (`lycoris-mpeg2`).
Nothing in this repository runs FFmpeg or any other external decoder; the
build, the tests and playback need none.

- `corpus-hashes.txt`: golden hashes of the built-in decoder's output for
  every FMV picture on the disc, checked by `lycoris mpeg2-verify --game-path
  <iso>`. Hashes only, no game content. They were recorded on 2026-10-20,
  after the decoder's output matched FFmpeg 9.0.1 on all 24,508 pictures
  (identical picture counts and order, lowest PSNR 61.3 dB on any plane).
- The synthetic fixtures below, used by `lycoris-mpeg2`'s unit tests.

## Synthetic fixtures

Small MPEG-2 video elementary streams for the built-in decoder's tests
(`docs/builtin-mpeg2-decoder.md` §5.2). They are **synthetic, generated
data**: the picture content is FFmpeg's `testsrc2` test pattern, not game
content. FFmpeg was used only as a binary, as an encoder and as the
reference decoder. No FFmpeg code is involved.

Each `<name>.m2v` comes with `<name>.yuv`, which is FFmpeg's decode of that
stream. It uses playback's exact argument list and writes raw yuv420p
frames in display order at the display size. The reference is FFmpeg's
output, so the built-in decoder should match it **within IDCT rounding
(PSNR >= 50 dB per plane)**. It is not expected to match bit-exactly.

They were generated once with `ffmpeg version 9.0.1-full_build-www.gyan.dev`
using `-threads 1`, and are kept as fixed data. The commands further down
are recorded for provenance only; regenerating the files is not part of
any workflow.

### Fixture table

Picture types are listed in **coded (bitstream) order** as type and
temporal_reference.

| File | Size | Pictures | Coded order | Key coding tools | .m2v bytes | .yuv bytes |
|---|---|---|---|---|---|---|
| `intra-default.m2v` | 64x48 | 6 | I0 I0 I0 I0 I0 I0 (every picture is its own closed GOP) | I-only, B-14 intra VLC, zig-zag, linear q_scale, 8-bit DC, progressive, default matrices | 12225 | 27648 |
| `ipb-progressive.m2v` | 64x48 | 24 | I0 P3 B1 B2 P6 B4 B5 P9 B7 B8 \| I0 P3 B1 B2 P6 B4 B5 P9 B7 B8 \| I0 P3 B1 B2 | IPB, 2 B-frames, closed GOPs (each GOP is 10, 10 and 4 pictures, see note), progressive, frame prediction, default matrices | 9067 | 110592 |
| `ipb-corpus-tools.m2v` | 96x64 | 30 | I0 P3 B1 B2 P6 B4 B5 P9 B7 B8 P12 B10 B11 \| I2 B0 B1 P5 B3 B4 P8 B6 B7 P11 B9 B10 P14 B12 B13 \| I1 B0 | First GOP closed, later GOPs open (leading B pictures). intra_vlc_format=1, alternate_scan=1, q_scale_type=1 (non-linear), intra_dc_precision=2 (10-bit), custom non-intra matrix, interlaced frame pictures (progressive_sequence=0, frame_pred_frame_dct=0, top_field_first=1). Field prediction and skipped MBs are present. | 54658 | 276480 |
| `ipb-odd-size.m2v` | 70x42 (coded 80x48, 5x3 MBs) | 12 | I0 P3 B1 B2 P6 B4 B5 P9 B7 B8 P11 B10 | IPB, 2 B-frames, single closed GOP, progressive. Display size is not a multiple of 16 (crop) and the chroma is 35x21 (odd) | 3300 | 52920 |
| `p-only-skips.m2v` | 64x48 | 12 | I0 P1 P2 ... P11 | I + P only, low bitrate (40 kb/s), many skipped MBs, progressive | 3305 | 55296 |

Frame size of the reference yuv is `w*h + 2*ceil(w/2)*ceil(h/2)` bytes:
4608 for 64x48, 9216 for 96x64 and 4410 for 70x42. Every `.yuv` holds
exactly as many frames as the stream has coded pictures (6, 24, 30, 12
and 12).

Macroblock statistics from FFmpeg's `-debug mb_type` (approximate,
because the log lines can interleave):

- `ipb-corpus-tools`: about 111 skipped MBs and 32 field-predicted MBs
  (16x8 or field MC in frame pictures).
- `p-only-skips`: about 47 of the 132 P macroblocks are skipped.
- `ipb-progressive`: about 64 skipped MBs.
- `ipb-odd-size`: about 54 skipped MBs.

Field DCT (dct_type=1) is allowed in `ipb-corpus-tools`
(frame_pred_frame_dct=0, `+ildct`), but this debug output does not show
which macroblocks actually use it.

Note on `ipb-progressive`: with `-g 12 -bf 2 -flags +cgop`, FFmpeg 9.0.1
starts a new GOP every 10 pictures. A closed GOP cannot end on B
pictures, so this happens instead of a 12-picture GOP. The 24-picture
total and the IBBP pattern are as requested.

### Custom non-intra matrix (`ipb-corpus-tools`)

Given to `-inter_matrix` in natural (raster) order, value
`16 + 2*(row + col)`:

```
16,18,20,22,24,26,28,30,18,20,22,24,26,28,30,32,20,22,24,26,28,30,32,34,22,24,26,28,30,32,34,36,24,26,28,30,32,34,36,38,26,28,30,32,34,36,38,40,28,30,32,34,36,38,40,42,30,32,34,36,38,40,42,44
```

The sequence header carries load_non_intra_quantiser_matrix=1 and
load_intra_quantiser_matrix=0, so the default intra matrix is used.

## Provenance

How the fixtures were made, for the record. Here `$F` is the ffmpeg binary, `$C` is `-hide_banner -loglevel error -nostdin -y` and `$M` is the matrix above.

```sh
"$F" $C -f lavfi -i testsrc2=size=64x48:rate=30 -frames:v 6  -an -c:v mpeg2video -threads 1 -g 1 -f mpeg2video intra-default.m2v
"$F" $C -f lavfi -i testsrc2=size=64x48:rate=30 -frames:v 24 -an -c:v mpeg2video -threads 1 -bf 2 -g 12 -flags +cgop -sc_threshold 1000000000 -f mpeg2video ipb-progressive.m2v
"$F" $C -f lavfi -i testsrc2=size=96x64:rate=30 -frames:v 30 -an -vf setfield=tff -c:v mpeg2video -threads 1 -bf 2 -g 15 -intra_vlc 1 -alternate_scan 1 -non_linear_quant 1 -qmax 28 -intra_dc_precision 2 -inter_matrix $M -flags +ildct+ilme -b:v 300k -f mpeg2video ipb-corpus-tools.m2v
"$F" $C -f lavfi -i testsrc2=size=70x42:rate=30 -frames:v 12 -an -c:v mpeg2video -threads 1 -bf 2 -f mpeg2video ipb-odd-size.m2v
"$F" $C -f lavfi -i testsrc2=size=64x48:rate=30 -frames:v 12 -an -c:v mpeg2video -threads 1 -bf 0 -b:v 40k -f mpeg2video p-only-skips.m2v
```

Changes from the options in the plan, which FFmpeg 9.0.1 rejected or
deprecated:

- `-flags +cgop` is rejected while scene-change detection is on. It needs
  `-sc_threshold 1000000000`.
- `-top 1` is not an encoder option in this version. Top-field-first is set
  with `-vf setfield=tff` instead. The stream has top_field_first=1 in
  every picture.
- `-dc 10` is deprecated. It was replaced by the equivalent
  `-intra_dc_precision 2` (precision minus 8).
- `-non_linear_quant 1` needs `qmax <= 28`, so `-qmax 28` was added.

### Reference decode

```sh
ffmpeg -hide_banner -loglevel error -nostdin -f mpegvideo -i <name>.m2v -map 0:v:0 -an -sn -dn -fps_mode passthrough -pix_fmt yuv420p -f rawvideo <name>.yuv
```

## SHA-256

```
e120f187132aafbcb462a4b5e33a4cfff99d086961f5ffea4fdf121dd8a7d6d9  intra-default.m2v
1ca72781acc863b92353648e832a1d09eeda69dd58e3963fd8d83daabe5bccb3  ipb-progressive.m2v
01c0c50fba884d70f9aa7216e7eba07c1ba2508342d7e2cd683f59b4a533ed9c  ipb-corpus-tools.m2v
ebf86b012a3db346216024f06880182da8ab9045a465ba77d668e099c2923203  ipb-odd-size.m2v
03365c7a2d53a4582aac6f597fa15b188a7a33b8da839bec38bf3dd6ce3a2acc  p-only-skips.m2v
33128f6f67f0b2dc0413b5beda94f23bbbf5d2236fdfc814cc31f48594e5a856  intra-default.yuv
3997496d372d8550ba8ef28dfe7e6c13cd6cd9d4bf7c11179ef0f1d7ef06935e  ipb-progressive.yuv
9783a81a3243dbcd51a7de0fa4e14b6f06df95203a1dbb9a4413c30dd77d60ba  ipb-corpus-tools.yuv
715a3a0544c3a99c243afba077399f77f1aa56b29ce378584c7bf1bfc7ded75e  ipb-odd-size.yuv
1692c599e021f226f3b7a60c57dc0179cbb377a06462d4011b0175cc895d237e  p-only-skips.yuv
```
