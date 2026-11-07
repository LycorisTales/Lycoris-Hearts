//! USA CComThinkNavigatorSefaid (0x3E0130..0x3E0BCC).
use super::*;
use crate::camera_runtime::{ControlPoint, Controller, calc_tangent_vector};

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
fn distance_xz(a: [f32; 3], b: [f32; 3]) -> f32 {
    let x = a[0] - b[0];
    let z = a[2] - b[2];
    (x * x + z * z).sqrt()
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
            if index != 0 {
                time += distance_xz(
                    previous.ok_or_else(|| {
                        invalid("Sefaid STAND160 absent: native previous position is uninitialized")
                    })?,
                    point,
                );
            }
            keys.push(ControlPoint::new(time, point));
            previous = Some(point);
        }
        if let Some(first) = keys.first().copied() {
            time += distance_xz(
                previous.ok_or_else(|| invalid("Sefaid loop has no previous source position"))?,
                first.value,
            );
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
    fn nearest(&self, position: [f32; 3]) -> io::Result<i32> {
        let mut nearest = -1;
        let mut best = f32::MAX;
        for index in 0..self.count()? {
            let point = self.key(index)?.value;
            let dx = position[0] - point[0];
            let dy = position[1] - point[1];
            let dz = position[2] - point[2];
            let distance = (dx * dx + dy * dy + dz * dz).sqrt();
            if distance < best {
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
        let total = self.controller.last_frame() - first;
        if total <= 0.0 || !total.is_finite() {
            return Err(invalid("Sefaid route has undefined native repeat divisor"));
        }
        // Controller NormalizeFrameNumber 0x1D3C00, repeat modes 2/2.
        let quotient = (time - first) / total - if time < first { 1.0 } else { 0.0 };
        let loop_number = checked_int(quotient)?;
        let normalized = if loop_number == 0 {
            time
        } else {
            time - loop_number as f32 * total
        };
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
        let total = self.controller.last_frame();
        let difference = (current.frame - next_key.frame).abs();
        let shorter = (difference - total).abs().min(difference);
        let partial = shorter * (dc / (dc + dn));
        if !partial.is_finite() {
            return Err(invalid(
                "Sefaid interpolation ratio is undefined for coincident native key distances",
            ));
        }
        let time = if self.negative {
            current.frame - (200.0 + partial)
        } else {
            current.frame + (200.0 + partial)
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
        let next_time = if self.negative {
            next_key.frame - if self.current < next { total } else { 0.0 }
        } else {
            next_key.frame + if next < self.current { total } else { 0.0 }
        };
        if if self.negative {
            time <= next_time
        } else {
            next_time <= time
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
}
