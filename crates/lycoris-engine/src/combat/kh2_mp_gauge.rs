//! Jack's MP gauge: the packed 2D sequence that draws it (sprites placed by
//! timed animations), each gauge piece's animation clock, and the quads a
//! frame of the gauge draws.
//!
//! Units: sequence frames, one per Run; positions in the sequence's pixels.
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The label slides in with the normal look, then settles.
pub const LABEL_IN: u16 = 116;
pub const LABEL: u16 = 117;
pub const BODY: u16 = 119;
pub const FILL: u16 = 115;
pub const CAP: u16 = 120;
/// The same pieces in the MP Charge look.
pub const CHARGE_LABEL_IN: u16 = 110;
pub const CHARGE_LABEL: u16 = 111;
pub const CHARGE_BODY: u16 = 113;
pub const CHARGE_FILL: u16 = 109;
pub const CHARGE_CAP: u16 = 114;
/// The width the body and fill pieces are drawn at for a scale of 1.
pub const FULL: f32 = 100.0;

/// Animation flags.
const LINEAR: u32 = 1;
const ACTIVE: u32 = 2;
const BOUNCE_COSINE: u32 = 8;
const NO_BOUNCE: u32 = 0x10;
const START_COLOUR: u32 = 0x80;
const SPRITE_COLOUR: u32 = 0x400;
const NO_PIVOT: u32 = 0x4000;
const LAST_CUT: u32 = 0x8000;
/// Flags that, set on every animation of a group, hold it at its start
/// place.
const HELD_PLACE: u32 = 0x1010;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sprite {
    /// Left, top, right and bottom texel.
    pub uv: [i32; 4],
    /// Top-left, top-right, bottom-left and bottom-right colours.
    pub colours: [u32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    /// Left, top, right and bottom, from the animation's place.
    pub rect: [i32; 4],
    pub sprite: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Animation {
    pub flags: u32,
    pub parts: u32,
    pub frames: [i32; 2],
    /// Start and end of x, then of y.
    pub place: [[i32; 2]; 2],
    pub pivot: [[i32; 2]; 2],
    /// The two easing controls.
    pub curve: [f32; 2],
    /// Start and end bounce of x, then of y, and the bounce counts.
    pub bounce: [[f32; 2]; 2],
    pub bounces: [u16; 2],
    pub colour: [u32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    pub first: u16,
    pub count: u16,
    /// Plays before the group stops; 0 repeats it.
    pub plays: u16,
    pub loop_start: i32,
    pub loop_end: i32,
}

/// A 2D sequence and the texture size its texels refer to.
#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    pub sprites: Vec<Sprite>,
    pub parts: Vec<Part>,
    /// First part and count of each part group.
    pub part_groups: Vec<(u16, u16)>,
    pub animations: Vec<Animation>,
    pub groups: Vec<Group>,
}

fn word(b: &[u8], at: usize) -> io::Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| invalid("sequence read past its end"))
}

fn half(b: &[u8], at: usize) -> io::Result<u16> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| invalid("sequence read past its end"))
}

fn float(b: &[u8], at: usize) -> io::Result<f32> {
    word(b, at).map(f32::from_bits)
}

impl Sequence {
    pub fn parse(b: &[u8]) -> io::Result<Self> {
        if b.get(..4) != Some(b"SEQD".as_slice()) {
            return Err(invalid("not a 2D sequence"));
        }
        let table = |index: usize, size: usize| -> io::Result<Vec<usize>> {
            let count = word(b, 8 + index * 8)? as usize;
            let offset = word(b, 12 + index * 8)? as usize;
            if offset
                .checked_add(
                    count
                        .checked_mul(size)
                        .ok_or_else(|| invalid("bad count"))?,
                )
                .is_none_or(|end| end > b.len())
            {
                return Err(invalid("sequence table past its end"));
            }
            Ok((0..count).map(|k| offset + k * size).collect())
        };
        let sprites = table(0, 0x2c)?
            .into_iter()
            .map(|at| {
                Ok(Sprite {
                    uv: [
                        word(b, at + 4)? as i32,
                        word(b, at + 8)? as i32,
                        word(b, at + 12)? as i32,
                        word(b, at + 16)? as i32,
                    ],
                    colours: [
                        word(b, at + 0x1c)?,
                        word(b, at + 0x20)?,
                        word(b, at + 0x24)?,
                        word(b, at + 0x28)?,
                    ],
                })
            })
            .collect::<io::Result<_>>()?;
        let parts = table(1, 0x14)?
            .into_iter()
            .map(|at| {
                Ok(Part {
                    rect: [
                        word(b, at)? as i32,
                        word(b, at + 4)? as i32,
                        word(b, at + 8)? as i32,
                        word(b, at + 12)? as i32,
                    ],
                    sprite: word(b, at + 16)?,
                })
            })
            .collect::<io::Result<_>>()?;
        let part_groups = table(2, 4)?
            .into_iter()
            .map(|at| Ok((half(b, at)?, half(b, at + 2)?)))
            .collect::<io::Result<_>>()?;
        let int = |at: usize| word(b, at).map(|w| w as i32);
        let animations = table(3, 0x90)?
            .into_iter()
            .map(|at| {
                Ok(Animation {
                    flags: word(b, at)?,
                    parts: word(b, at + 4)?,
                    frames: [int(at + 8)?, int(at + 0xc)?],
                    place: [
                        [int(at + 0x10)?, int(at + 0x14)?],
                        [int(at + 0x18)?, int(at + 0x1c)?],
                    ],
                    pivot: [
                        [int(at + 0x20)?, int(at + 0x24)?],
                        [int(at + 0x28)?, int(at + 0x2c)?],
                    ],
                    curve: [float(b, at + 0x64)?, float(b, at + 0x6c)?],
                    bounce: [
                        [float(b, at + 0x70)?, float(b, at + 0x74)?],
                        [float(b, at + 0x78)?, float(b, at + 0x7c)?],
                    ],
                    bounces: [half(b, at + 0x80)?, half(b, at + 0x82)?],
                    colour: [word(b, at + 0x88)?, word(b, at + 0x8c)?],
                })
            })
            .collect::<io::Result<_>>()?;
        let groups = table(4, 0x24)?
            .into_iter()
            .map(|at| {
                Ok(Group {
                    first: half(b, at)?,
                    count: half(b, at + 2)?,
                    plays: half(b, at + 4)?,
                    loop_start: int(at + 8)?,
                    loop_end: int(at + 0xc)?,
                })
            })
            .collect::<io::Result<_>>()?;
        let sequence = Self {
            sprites,
            parts,
            part_groups,
            animations,
            groups,
        };
        sequence.check()?;
        Ok(sequence)
    }

    /// Every index the gauge groups reach is in range.
    fn check(&self) -> io::Result<()> {
        self.check_groups(&[
            LABEL_IN,
            LABEL,
            BODY,
            FILL,
            CAP,
            CHARGE_LABEL_IN,
            CHARGE_LABEL,
            CHARGE_BODY,
            CHARGE_FILL,
            CHARGE_CAP,
        ])
    }

    /// Every index `groups` reach is in range.
    pub fn check_groups(&self, groups: &[u16]) -> io::Result<()> {
        for &group in groups {
            for animation in self.animations_of(group)? {
                for part in self.parts_of(animation)? {
                    if self.sprites.get(part.sprite as usize).is_none() {
                        return Err(invalid("sequence part names a missing sprite"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Where group `group`'s first animation starts.
    pub fn place(&self, group: u16) -> io::Result<[i32; 2]> {
        self.animations_of(group)?
            .first()
            .map(|animation| [animation.place[0][0], animation.place[1][0]])
            .ok_or_else(|| invalid(format!("sequence group {group} has no animation")))
    }

    fn group(&self, group: u16) -> io::Result<&Group> {
        self.groups
            .get(usize::from(group))
            .ok_or_else(|| invalid(format!("sequence has no group {group}")))
    }

    fn animations_of(&self, group: u16) -> io::Result<&[Animation]> {
        let group = self.group(group)?;
        let first = usize::from(group.first);
        self.animations
            .get(first..first + usize::from(group.count))
            .ok_or_else(|| invalid("sequence group past its animations"))
    }

    fn parts_of(&self, animation: &Animation) -> io::Result<&[Part]> {
        let &(first, count) = self
            .part_groups
            .get(animation.parts as usize)
            .ok_or_else(|| invalid("sequence animation names a missing part group"))?;
        let first = usize::from(first);
        self.parts
            .get(first..first + usize::from(count))
            .ok_or_else(|| invalid("sequence part group past its parts"))
    }

    /// The group's last frame plus one: the latest animation end (one less
    /// for a cut last frame), capped by the group's loop end.
    fn end(&self, group: u16) -> io::Result<f32> {
        let mut last = 0;
        for animation in self.animations_of(group)? {
            let end = animation.frames[1];
            if last < end {
                last = if animation.flags & LAST_CUT != 0 {
                    end - 1
                } else {
                    end
                };
            }
        }
        let loop_end = self.group(group)?.loop_end;
        if loop_end != 0 && loop_end < last {
            last = loop_end;
        }
        Ok(last as f32 + 1.0)
    }
}

/// Where a group's animations are at `frame`: progress through the
/// animation, eased unless linear.
fn progress(animation: &Animation, frame: f32) -> f32 {
    let [start, end] = animation.frames.map(|f| f as f32);
    let t = if end - start == 0.0 {
        1.0
    } else {
        (frame - start) / (end - start)
    };
    if animation.flags & LINEAR != 0 {
        return t;
    }
    let u = 1.0 - t;
    let [a, b] = animation.curve;
    let rest = u * u * u + 3.0 * u * u * t * (1.0 - a) + 3.0 * u * t * t * (1.0 - b);
    1.0 - rest
}

fn lerp(range: [i32; 2], t: f32) -> i32 {
    range[0] + ((range[1] - range[0]) as f32 * t) as i32
}

/// The bounce added along x and y.
fn bounce(animation: &Animation, t: f32) -> [i32; 2] {
    if animation.flags & NO_BOUNCE != 0 {
        return [0, 0];
    }
    let angle = t * std::f32::consts::PI;
    let wave = |turns: u16| {
        let a = angle * f32::from(turns);
        if animation.flags & BOUNCE_COSINE != 0 {
            a.cos()
        } else {
            a.sin()
        }
    };
    let [x, y] = animation.bounce;
    [
        ((x[0] + (x[1] - x[0]) * t) * wave(animation.bounces[0])) as i32,
        ((y[0] + (y[1] - y[0]) * t) * wave(animation.bounces[1])) as i32,
    ]
}

fn active(animation: &Animation, frame: f32) -> bool {
    let [start, end] = animation.frames.map(|f| f as f32);
    start <= frame && frame <= end
}

/// One sprite colour channel by one animation channel: 0x80 keeps it.
fn modulate(sprite: u32, animation: u32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        let s = (sprite >> shift) & 0xff;
        let a = (animation >> shift) & 0xff;
        let c = if a == 0x80 {
            s
        } else {
            ((s * a) >> 7).min(0xff)
        };
        out |= c << shift;
    }
    out
}

fn colour_at(colour: [u32; 2], t: f32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        let s = ((colour[0] >> shift) & 0xff) as i32;
        let e = ((colour[1] >> shift) & 0xff) as i32;
        out |= ((s + ((e - s) as f32 * t) as i32) as u32 & 0xff) << shift;
    }
    out
}

/// One gauge piece's animation clock.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Clock {
    pub group: u16,
    pub time: f32,
    pub end: f32,
    pub loop_start: f32,
    pub plays: u16,
    /// 0 unset, 1 just set, 2 playing, 3 stopped.
    pub state: u8,
    /// The group to play once this one stops.
    pub next: Option<u16>,
}

impl Clock {
    pub fn set(&mut self, sequence: &Sequence, group: u16) -> io::Result<()> {
        let data = sequence.group(group)?;
        *self = Self {
            group,
            time: 0.0,
            end: sequence.end(group)?,
            loop_start: data.loop_start as f32,
            plays: data.plays,
            state: 1,
            next: None,
        };
        Ok(())
    }

    fn advance(&mut self, dt: f32) {
        match self.state {
            1 => {
                self.state = 2;
                self.time = 0.0;
            }
            2 => {
                self.time += dt;
                if self.end <= self.time {
                    self.time = self.loop_start;
                    if self.plays != 0 {
                        self.plays -= 1;
                        if self.plays == 0 {
                            self.state = 3;
                            self.time = self.end - 1.0;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// One Run: advance; a stopped group hands over to its next one, which
    /// shows its first frame.
    pub fn step(&mut self, sequence: &Sequence, dt: f32) -> io::Result<()> {
        self.advance(dt);
        if sequence.group(self.group)?.plays == 0 || matches!(self.state, 1 | 2) {
            return Ok(());
        }
        if let Some(next) = self.next.take() {
            self.set(sequence, next)?;
            self.advance(dt);
        }
        Ok(())
    }

    fn frame(&self) -> f32 {
        self.time.trunc()
    }

    /// The place children of this piece follow: the active animation's
    /// place, bounce and pivot.
    fn active_place(&self, sequence: &Sequence, last: [i32; 2]) -> io::Result<[i32; 2]> {
        let frame = self.frame();
        let mut place = last;
        for animation in sequence.animations_of(self.group)? {
            if animation.flags & ACTIVE == 0 || !active(animation, frame) {
                continue;
            }
            let t = progress(animation, frame);
            let [bx, by] = bounce(animation, t);
            place = [
                lerp(animation.place[0], t) + bx + lerp(animation.pivot[0], t),
                lerp(animation.place[1], t) + by + lerp(animation.pivot[1], t),
            ];
        }
        Ok(place)
    }

    /// The quads the piece draws at `origin`, its parts scaled along x by
    /// `scale_x`.
    pub(crate) fn quads(
        &self,
        sequence: &Sequence,
        origin: [f32; 2],
        scale_x: f32,
        out: &mut Vec<Quad>,
    ) -> io::Result<()> {
        let frame = self.frame();
        let animations = sequence.animations_of(self.group)?;
        let held = animations
            .iter()
            .all(|animation| animation.flags & HELD_PLACE == HELD_PLACE);
        for animation in animations {
            if !active(animation, frame)
                || (frame == animation.frames[1] as f32 && animation.flags & LAST_CUT != 0)
            {
                continue;
            }
            let t = progress(animation, frame);
            let colour = if animation.flags & SPRITE_COLOUR != 0 {
                None
            } else if animation.flags & START_COLOUR != 0 {
                Some(animation.colour[0])
            } else {
                Some(colour_at(animation.colour, t))
            };
            let place = if held {
                [animation.place[0][0], animation.place[1][0]]
            } else {
                let [bx, by] = bounce(animation, t);
                [
                    lerp(animation.place[0], t) + bx,
                    lerp(animation.place[1], t) + by,
                ]
            };
            let pivot = if animation.flags & NO_PIVOT != 0 {
                [0, 0]
            } else {
                [lerp(animation.pivot[0], t), lerp(animation.pivot[1], t)]
            };
            for part in sequence.parts_of(animation)? {
                let sprite = sequence
                    .sprites
                    .get(part.sprite as usize)
                    .ok_or_else(|| invalid("sequence part names a missing sprite"))?;
                let colours = match colour {
                    Some(colour) => sprite.colours.map(|c| modulate(c, colour)),
                    None => sprite.colours,
                };
                if colours.iter().all(|c| c >> 24 == 0) {
                    continue;
                }
                let x = |at: i32| origin[0] + place[0] as f32 + (at + pivot[0]) as f32 * scale_x;
                let y = |at: i32| origin[1] + place[1] as f32 + (at + pivot[1]) as f32;
                out.push(Quad {
                    rect: [
                        x(part.rect[0]),
                        y(part.rect[1]),
                        x(part.rect[2]),
                        y(part.rect[3]),
                    ],
                    uv: sprite.uv,
                    colours,
                });
            }
        }
        Ok(())
    }
}

/// One drawn quad, in the sequence's pixels from the gauge's place.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Quad {
    /// Left, top, right and bottom.
    pub rect: [f32; 4],
    /// Left, top, right and bottom texel; each edge samples the texel's
    /// centre.
    pub uv: [i32; 4],
    /// Top-left, top-right, bottom-left and bottom-right; 0x80 is full.
    pub colours: [u32; 4],
}

/// What the HUD draws of the gauge: its quads in drawing order, from the
/// label's settled place.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Frame {
    pub quads: Vec<Quad>,
    /// The first of the end cap's quads, which come before the label's.
    pub cap: usize,
    /// The first of the label's quads, which come last.
    pub label: usize,
    /// Left and right of the settled gauge in its normal look, from the
    /// label's settled place.
    pub span: [f32; 2],
}

/// The gauge's pieces and the MP Charge state they last showed.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Gauge {
    pub open: bool,
    pub charging: bool,
    pub label: Clock,
    pub body: Clock,
    pub fill: Clock,
    pub cap: Clock,
}

impl Gauge {
    /// One Run with MP Charge running or not. The gauge opens with its label
    /// settled; a change of state slides the label back in with the new look.
    pub fn step(&mut self, sequence: &Sequence, charging: bool) -> io::Result<()> {
        if !self.open {
            self.label
                .set(sequence, if charging { CHARGE_LABEL } else { LABEL })?;
            self.body.set(sequence, BODY)?;
            self.fill.set(sequence, FILL)?;
            self.cap.set(sequence, CAP)?;
            self.open = true;
        }
        if charging != self.charging {
            self.charging = charging;
            let [label_in, label, body, fill, cap] = if charging {
                [
                    CHARGE_LABEL_IN,
                    CHARGE_LABEL,
                    CHARGE_BODY,
                    CHARGE_FILL,
                    CHARGE_CAP,
                ]
            } else {
                [LABEL_IN, LABEL, BODY, FILL, CAP]
            };
            self.label.set(sequence, label_in)?;
            self.label.next = Some(label);
            self.body.set(sequence, body)?;
            self.fill.set(sequence, fill)?;
            self.cap.set(sequence, cap)?;
        }
        for clock in [
            &mut self.label,
            &mut self.body,
            &mut self.fill,
            &mut self.cap,
        ] {
            clock.step(sequence, 1.0)?;
        }
        Ok(())
    }

    /// The gauge for `mp` of `max`, or the MP Charge left of its length.
    /// Normally the body spans `max` and the fill `mp`; during MP Charge the
    /// body spans the full width and the fill the charge left.
    pub fn frame(&self, sequence: &Sequence, mp: super::kh2_magic::Mp) -> io::Result<Frame> {
        if !self.open {
            return Ok(Frame::default());
        }
        let (body, fill, cap) = if mp.charging() {
            (1.0, mp.charge / mp.charge_total, -(FULL as i32))
        } else {
            (mp.max as f32 / FULL, mp.mp as f32 / FULL, -mp.max)
        };
        let settled = sequence
            .animations_of(LABEL)?
            .first()
            .map_or([0, 0], |animation| {
                [animation.place[0][0], animation.place[1][0]]
            });
        let place = self.label.active_place(sequence, settled)?;
        let child = [
            (place[0] - settled[0]) as f32,
            (place[1] - settled[1]) as f32,
        ];
        let label = [-settled[0] as f32, -settled[1] as f32];
        let mut quads = Vec::new();
        self.body.quads(sequence, child, body, &mut quads)?;
        self.fill.quads(sequence, child, fill, &mut quads)?;
        let cap_from = quads.len();
        self.cap
            .quads(sequence, [child[0] + cap as f32, child[1]], 1.0, &mut quads)?;
        let label_from = quads.len();
        self.label.quads(sequence, label, 1.0, &mut quads)?;
        let span = settled_span(sequence, mp.max, label)?;
        Ok(Frame {
            quads,
            cap: cap_from,
            label: label_from,
            span,
        })
    }
}

/// Left and right of the normal look's label, body and cap at rest.
fn settled_span(sequence: &Sequence, max: i32, label: [f32; 2]) -> io::Result<[f32; 2]> {
    let mut quads = Vec::new();
    for (group, origin, scale) in [
        (LABEL, label, 1.0),
        (BODY, [0.0; 2], max as f32 / FULL),
        (CAP, [-max as f32, 0.0], 1.0),
    ] {
        let mut clock = Clock::default();
        clock.set(sequence, group)?;
        clock.quads(sequence, origin, scale, &mut quads)?;
    }
    Ok(quads.iter().fold([f32::MAX, f32::MIN], |[l, r], quad| {
        [
            l.min(quad.rect[0].min(quad.rect[2])),
            r.max(quad.rect[0].max(quad.rect[2])),
        ]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::kh2_magic::Mp;

    const HELD: u32 = 0x77ff6;

    fn animation(parts: u32, frames: [i32; 2], place: [i32; 2], flags: u32) -> Animation {
        Animation {
            flags,
            parts,
            frames,
            place: [[place[0]; 2], [place[1]; 2]],
            pivot: [[0; 2]; 2],
            curve: [0.0; 2],
            bounce: [[0.0; 2]; 2],
            bounces: [0; 2],
            colour: [0x8080_8080; 2],
        }
    }

    /// Body, fill and cap pieces 100 wide; a label that slides in from
    /// +200 over 10 frames then settles at (-40, 31) for good.
    fn sequence() -> Sequence {
        let sprite = Sprite {
            uv: [0, 0, 2, 2],
            colours: [0x8080_8080; 4],
        };
        let mut animations = vec![
            animation(0, [0, 100], [0, 0], HELD),
            animation(1, [0, 10], [-40, 31], 0x47b77),
            animation(2, [0, 100], [0, 0], HELD),
        ];
        let mut slide = animation(1, [0, 10], [-40, 31], 0x43be7);
        slide.pivot = [[200, 0], [0, 0]];
        animations.push(slide);
        let group = |first: u16, plays: u16, loop_start: i32| Group {
            first,
            count: 1,
            plays,
            loop_start,
            loop_end: 0,
        };
        let mut groups = vec![group(0, 0, 0); 121];
        groups[usize::from(LABEL)] = group(1, 0, 10);
        groups[usize::from(CHARGE_LABEL)] = group(1, 0, 10);
        groups[usize::from(LABEL_IN)] = group(3, 1, 0);
        groups[usize::from(CHARGE_LABEL_IN)] = group(3, 1, 0);
        groups[usize::from(CAP)] = group(2, 0, 0);
        groups[usize::from(CHARGE_CAP)] = group(2, 0, 0);
        Sequence {
            sprites: vec![sprite],
            parts: vec![
                Part {
                    rect: [-100, -6, 0, 6],
                    sprite: 0,
                },
                Part {
                    rect: [0, -6, 24, 6],
                    sprite: 0,
                },
                Part {
                    rect: [-2, -6, 1, 6],
                    sprite: 0,
                },
            ],
            part_groups: vec![(0, 1), (1, 1), (2, 1)],
            animations,
            groups,
        }
    }

    #[test]
    fn kh2_mp_gauge_clock_hands_over_and_loops() -> io::Result<()> {
        let sequence = sequence();
        let mut clock = Clock::default();
        clock.set(&sequence, LABEL_IN)?;
        clock.next = Some(LABEL);
        clock.step(&sequence, 1.0)?;
        assert_eq!((clock.group, clock.time), (LABEL_IN, 0.0));
        for _ in 0..10 {
            clock.step(&sequence, 1.0)?;
        }
        assert_eq!((clock.group, clock.time), (LABEL_IN, 10.0));
        clock.step(&sequence, 1.0)?;
        assert_eq!((clock.group, clock.time, clock.state), (LABEL, 0.0, 2));
        for _ in 0..11 {
            clock.step(&sequence, 1.0)?;
        }
        // Past its last frame the label holds at its loop start.
        assert_eq!((clock.group, clock.time), (LABEL, 10.0));
        Ok(())
    }

    #[test]
    fn kh2_mp_gauge_spans_mp_and_charge() -> io::Result<()> {
        let sequence = sequence();
        let mut gauge = Gauge::default();
        gauge.step(&sequence, false)?;
        let mut mp = Mp::full(120);
        mp.mp = 30;
        let frame = gauge.frame(&sequence, mp)?;
        let rounded = |rect: [f32; 4]| rect.map(|v| (v * 1000.0).round() / 1000.0);
        let rects: Vec<_> = frame.quads.iter().map(|q| rounded(q.rect)).collect();
        assert_eq!(
            rects,
            vec![
                [-120.0, -6.0, 0.0, 6.0],
                [-30.0, -6.0, 0.0, 6.0],
                [-122.0, -6.0, -119.0, 6.0],
                [0.0, -6.0, 24.0, 6.0],
            ]
        );
        mp.charge = 750.0;
        mp.charge_total = 3000.0;
        gauge.step(&sequence, true)?;
        let frame = gauge.frame(&sequence, mp)?;
        // The slide's first frame: everything 200 to the right.
        assert_eq!(rounded(frame.quads[0].rect), [100.0, -6.0, 200.0, 6.0]);
        assert_eq!(rounded(frame.quads[1].rect), [175.0, -6.0, 200.0, 6.0]);
        assert_eq!(rounded(frame.quads[3].rect), [200.0, -6.0, 224.0, 6.0]);
        Ok(())
    }
}
