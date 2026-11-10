//! USA CComThinkNavigatorSefaid (0x3E0130..0x3E0BCC).
use super::*;
use crate::camera_runtime::{ControlPoint, Controller, calc_tangent_vector, r5900};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct AiSefaidNavigator {
    controller: Controller,
    pub active: bool,
    mode: u8,
    distance: f32,
    flags: u32,
    target: Option<ActorId>,
    destination: i32,
    current: i32,
    negative: bool,
}
/// _LoadStart 3E09AC..3E09C0 and 3E0A64..3E0A7C: `sub.s`, `mul.s` z then x,
/// `add.s` x + z, `sqrt.s`.
fn distance_xz(a: [f32; 3], b: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    let x = ee::sub(a[0], b[0]);
    let z = ee::sub(a[2], b[2]);
    ee::sqrt(ee::add(ee::mul(x, x), ee::mul(z, z)))
}
/// The console's exponent-255 magnitudes have no IEEE value; the port's finite
/// maximum stands in for them where a register result returns to `f32` code.
fn finite_register(value: f32) -> f32 {
    if value.to_bits() & 0x7f80_0000 == 0x7f80_0000 {
        f32::MAX.copysign(value)
    } else {
        value
    }
}
/// Controller NormalizeFrameNumber 0x1D3C00..1D3C74 with repeat modes 2/2
/// (neither nibble of +52 is 3, so 0x1D3CA0 is skipped). The console never
/// refuses: `div.s` by a zero span is +/-Fmax by the sign product, `cvt.w.s`
/// saturates the loop number, and the frame keeps `time - loop * span`.
fn normalize_frame_number(time: f32, first: f32, total: f32) -> f32 {
    let mut quotient = r5900::div_register(r5900::add_register(time, -first), total);
    if time < first {
        quotient = r5900::add_register(quotient, -1.0);
    }
    let loop_number = r5900::cvt_w_s(quotient);
    if loop_number == 0 {
        return time;
    }
    let looped = r5900::mul_register(r5900::cvt_s_w(loop_number), total);
    finite_register(r5900::add_register(time, -looped))
}
/// _Process 0x3E0580..3E0590: `add.s`, `div.s`, `mul.s` with no test. Standing
/// on both keys divides 0 by 0, which the console reads as +Fmax; the span
/// between two such keys is 0, so the product is 0.
fn route_partial(shorter: f32, dc: f32, dn: f32) -> f32 {
    let ratio = r5900::div_register(dc, r5900::add_register(dc, dn));
    finite_register(r5900::mul_register(shorter, ratio))
}
impl AiSefaidNavigator {
    pub(super) fn new(stands: Vec<Option<[f32; 3]>>) -> io::Result<Self> {
        let mut keys = Vec::new();
        let mut previous = None;
        let mut time = 0.0;
        for (index, point) in stands.into_iter().enumerate() {
            let Some(point) = point else {
                continue;
            };
            if point.into_iter().any(|value| !value.is_finite()) {
                return Err(invalid("Sefaid STAND has a nonfinite position"));
            }
            // 0x3E0994 tests the authored STAND index, rather than key count.
            // If STAND160 is absent, the first later key reads uninitialized
            // stack coordinates. That source state is not a normal zero route.
            // 3E09C4 accumulates with `add.s`.
            if index != 0 {
                let step = distance_xz(
                    previous.ok_or_else(|| {
                        invalid("Sefaid STAND160 absent: native previous position is uninitialized")
                    })?,
                    point,
                );
                time = crate::fall_control::ee::add(time, step);
            }
            keys.push(ControlPoint::new(time, point));
            previous = Some(point);
        }
        if let Some(first) = keys.first().copied() {
            let step = distance_xz(
                previous.ok_or_else(|| invalid("Sefaid loop has no previous source position"))?,
                first.value,
            );
            time = crate::fall_control::ee::add(time, step);
            keys.push(ControlPoint::new(time, first.value));
        }
        calc_tangent_vector(&mut keys, true, true);
        Ok(Self {
            controller: Controller::new(false, 3, keys)?,
            active: false,
            mode: 0,
            distance: 1.0,
            flags: 0,
            target: None,
            destination: -1,
            current: 0,
            negative: false,
        })
    }
    pub(super) fn retained_bytes(&self) -> usize {
        std::mem::size_of_val(self.controller.points())
    }
    pub(super) fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            u32::from(self.active),
            u32::from(self.mode),
            self.distance.to_bits(),
            self.flags,
            self.destination as u32,
            self.current as u32,
            u32::from(self.negative),
        ] {
            fold(value);
        }
        fold(u32::from(self.target.is_some()));
        if let Some(target) = self.target {
            fold(u32::from(target.index));
            fold(target.generation);
        }
        fold(self.controller.points().len() as u32);
        for key in self.controller.points() {
            fold(key.frame.to_bits());
            for value in key
                .value
                .into_iter()
                .chain(key.tangent_in)
                .chain(key.tangent_out)
            {
                fold(value.to_bits());
            }
        }
    }
    fn count(&self) -> io::Result<i32> {
        i32::try_from(self.controller.points().len().saturating_sub(1))
            .map_err(|_| invalid("Sefaid route exceeds native signed key count"))
    }
    fn key(&self, index: i32) -> io::Result<ControlPoint> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.controller.points().get(index))
            .copied()
            .ok_or_else(|| {
                invalid(format!(
                    "Sefaid native key index {index} exceeds prepared route"
                ))
            })
    }
    /// GetNearPointIndex 3E0270: VU0 `vsub` key - position, `vmul`, then
    /// (x + y) + z through ACC (`vadday`/`vmaddz`), `vsqrt`, `c.lt.s`.
    fn nearest(&self, position: [f32; 3]) -> io::Result<i32> {
        use crate::fall_control::ee;
        let mut nearest = -1;
        let mut best = f32::MAX;
        for index in 0..self.count()? {
            let point = self.key(index)?.value;
            let distance = crate::vu0::distance(point, position);
            if ee::lt(distance, best) {
                nearest = index;
                best = distance;
            }
        }
        Ok(nearest)
    }
    fn calc_negative(&mut self) -> io::Result<()> {
        let current = self.key(self.current)?.frame;
        let destination = self.key(self.destination)?.frame;
        let total = self.controller.last_frame();
        let (forward, backward) = if current < destination {
            (destination - current, current + (total - destination))
        } else {
            (destination + (total - current), current - destination)
        };
        self.negative = backward < forward;
        Ok(())
    }
    pub(super) fn start(
        &mut self,
        host: &mut BattleAiHost<'_>,
        actor: ActorId,
        mode: u8,
        distance: f32,
        flags: u32,
    ) -> io::Result<()> {
        self.mode = mode;
        self.distance = distance;
        self.flags = flags;
        self.target = host.character(actor)?.target;
        self.current = self.nearest(host.character(actor)?.position)?;
        if let Some(target) = self.target {
            self.destination = self.nearest(host.character(target)?.position)?;
        } else {
            let offset = 2 + host.runtime.random().draw_modulo(3) as i32;
            let forward = host.runtime.random().draw() & 1 != 0;
            let count = self.count()?;
            // Retail 0x3E0810/0x3E0880 uses the OLD destination, initially -1,
            // rather than the newly computed current index.
            if forward {
                self.destination = self.destination.wrapping_add(offset);
                if self.destination >= count {
                    self.destination = self.destination.wrapping_sub(count);
                }
            } else {
                self.destination = self.destination.wrapping_sub(offset);
                if self.destination < 0 {
                    self.destination = self.destination.wrapping_add(count);
                }
            }
        }
        if self.current != self.destination {
            self.calc_negative()?;
            self.active = true;
        }
        Ok(())
    }
    fn wrapped_value(&self, time: f32) -> io::Result<[f32; 3]> {
        let first = self
            .controller
            .points()
            .first()
            .ok_or_else(|| invalid("Sefaid route has no control points"))?
            .frame;
        // Controller+44 is last - first (AttachControlPoints 0x1D3F9C..1D3FAC).
        let total = r5900::add_register(self.controller.last_frame(), -first);
        let normalized = normalize_frame_number(time, first, total);
        Ok(self.controller.value(normalized))
    }
    pub(super) fn process(
        &mut self,
        host: &mut BattleAiHost<'_>,
        actor: ActorId,
    ) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        if self.current == self.destination {
            host.world.battle_stop_movement(actor)?;
            self.active = false;
            return Ok(());
        }
        let position = host.character(actor)?.position;
        let current = self.key(self.current)?;
        let count = self.count()?;
        let mut next = if self.negative {
            self.current - 1
        } else {
            self.current + 1
        };
        if next < 0 {
            next += count;
        } else if next >= count {
            next -= count;
        }
        let next_key = self.key(next)?;
        let dc = distance_xz(position, current.value);
        let dn = distance_xz(position, next_key.value);
        // _Process 3E0538..3E05C4: `abs.s` of the `sub.s` frame span,
        // `min.s` with |span - total|, then current -/+ (`add.s` 200 + partial).
        use crate::fall_control::ee;
        let abs = |value: f32| f32::from_bits(value.to_bits() & 0x7fff_ffff);
        let total = self.controller.last_frame();
        let difference = abs(ee::sub(current.frame, next_key.frame));
        let around = abs(ee::sub(difference, total));
        let shorter = if ee::lt(difference, around) {
            difference
        } else {
            around
        };
        let partial = route_partial(shorter, dc, dn);
        let time = if self.negative {
            ee::sub(current.frame, ee::add(200.0, partial))
        } else {
            ee::add(current.frame, ee::add(200.0, partial))
        };
        let point = self.wrapped_value(time)?;
        host.stop_rotate(actor)?;
        host.world.battle_start_movement(
            actor,
            MovementRequest::Point {
                point,
                mode: i32::from(self.mode),
                magnitude: self.distance,
                angle_offset: 0.0,
                flags: self.flags,
            },
        )?;
        // 3E0610..3E06B8: the next key's frame `add.s`/`sub.s` the total
        // when the route wraps, compared with `c.le.s`.
        let next_time = if self.negative {
            if self.current < next {
                ee::sub(next_key.frame, total)
            } else {
                next_key.frame
            }
        } else if next < self.current {
            ee::add(next_key.frame, total)
        } else {
            next_key.frame
        };
        if if self.negative {
            ee::le(time, next_time)
        } else {
            ee::le(next_time, time)
        } {
            self.current = next;
            if let Some(target) = self.target {
                if let Ok(character) = host.character(target) {
                    self.destination = self.nearest(character.position)?;
                } else {
                    self.target = None;
                }
            }
            self.calc_negative()?;
        }
        Ok(())
    }
    pub(super) fn character_deleted(&mut self, actor: ActorId) {
        if self.target == Some(actor) {
            self.target = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_route_has_xz_times_and_full_xyz_nearest() {
        let navigator = AiSefaidNavigator::new(vec![
            Some([0.0, 100.0, 0.0]),
            Some([300.0, 0.0, 0.0]),
            Some([300.0, 0.0, 400.0]),
        ])
        .unwrap();
        let keys = navigator.controller.points();
        assert_eq!(
            keys.iter().map(|key| key.frame).collect::<Vec<_>>(),
            [0.0, 300.0, 700.0, 1200.0]
        );
        assert_eq!(navigator.nearest([0.0, 0.0, 0.0]).unwrap(), 0);
        assert_eq!(navigator.nearest([0.0, 1000.0, 0.0]).unwrap(), 0);
        assert_eq!(navigator.wrapped_value(1500.0).unwrap(), keys[1].value);
        assert_eq!(navigator.wrapped_value(-900.0).unwrap(), keys[1].value);
        assert!(AiSefaidNavigator::new(vec![None, Some([1.0; 3])]).is_err());
    }
    /// 3E09C0 `sqrt.s` rounds to nearest (ee-division-rounding.md case C):
    /// sqrt(5) is 0x400F1BBD, where a truncated root is 0x400F1BBC.
    #[test]
    fn route_lengths_use_the_nearest_ee_root() {
        assert_eq!(
            distance_xz([0.0; 3], [1.0, 0.0, 2.0]).to_bits(),
            0x400f_1bbd
        );
        let navigator =
            AiSefaidNavigator::new(vec![Some([0.0; 3]), Some([1.0, 0.0, 2.0])]).unwrap();
        assert_eq!(
            navigator.controller.points()[1].frame.to_bits(),
            0x400f_1bbd
        );
    }
    #[test]
    fn strict_route_direction_and_invalid_indices_remain_explicit() {
        let mut navigator =
            AiSefaidNavigator::new(vec![Some([0.0; 3]), Some([500.0, 0.0, 0.0])]).unwrap();
        navigator.current = 0;
        navigator.destination = 1;
        navigator.calc_negative().unwrap();
        assert!(!navigator.negative);
        navigator.destination = -1;
        assert!(navigator.calc_negative().is_err());
        let empty = AiSefaidNavigator::new(vec![None; 20]).unwrap();
        assert_eq!(empty.nearest([0.0; 3]).unwrap(), -1);
        assert!(empty.wrapped_value(1.0).is_err());
    }
    /// NormalizeFrameNumber 0x1D3C10 and _Process 0x3E0584 divide untested:
    /// a zero span gives +/-Fmax, a saturated loop number and `time - loop * 0`.
    #[test]
    fn zero_length_route_keeps_the_console_arithmetic() {
        assert_eq!(normalize_frame_number(1500.0, 0.0, 1200.0), 300.0);
        assert_eq!(normalize_frame_number(-900.0, 0.0, 1200.0), 300.0);
        assert_eq!(normalize_frame_number(200.0, 0.0, 0.0), 200.0);
        assert_eq!(normalize_frame_number(-200.0, 0.0, 0.0), -200.0);
        assert_eq!(normalize_frame_number(0.0, 0.0, 0.0), 0.0);
        assert_eq!(route_partial(300.0, 100.0, 300.0), 75.0);
        assert_eq!(route_partial(0.0, 0.0, 0.0), 0.0);
        assert_eq!(route_partial(5.0, 0.0, 0.0), f32::MAX);
        let stacked =
            AiSefaidNavigator::new(vec![Some([7.0, 0.0, 9.0]), Some([7.0, 50.0, 9.0])]).unwrap();
        assert_eq!(stacked.controller.last_frame(), 0.0);
        assert_eq!(stacked.wrapped_value(200.0).unwrap(), [7.0, 0.0, 9.0]);
        assert_eq!(stacked.wrapped_value(-200.0).unwrap(), [7.0, 0.0, 9.0]);
    }
}
