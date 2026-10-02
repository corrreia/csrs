//! Jump stats from one movement sample per tick.
//!
//! Feed [`Tracker::sample`] the pawn's state every tick ([`super::game::sample`]
//! reads it); it notices take-offs (leaving the ground with an upward speed: a
//! jump, not a fall) and landings, and returns the finished [`Jump`] on
//! landing: kind, distance, take-off speed ("pre"), top speed, height
//! difference and air time. Distances follow the KZ convention: the
//! horizontal distance between take-off and landing plus the player's width
//! (edge to edge, 32 units), passed in as [`Params::offset`].
//!
//! Which jumps are worth telling (flat, long enough, not a drop) is the
//! plugin's call.

use serde::{Deserialize, Serialize};

use super::speed::horizontal;
use crate::entity::Vector;

fn horizontal_distance(a: Vector, b: Vector) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// What kind of jump it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum JumpKind {
    /// From standing or running on the ground.
    #[default]
    LongJump,
    /// Jumped again right after landing.
    Bhop,
    /// The second or later bhop in a row.
    MultiBhop,
}

impl JumpKind {
    /// "LJ" / "BH" / "MBH": the same in every language.
    pub fn short(self) -> &'static str {
        match self {
            JumpKind::LongJump => "LJ",
            JumpKind::Bhop => "BH",
            JumpKind::MultiBhop => "MBH",
        }
    }
}

/// The pawn this tick.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    /// Server tick (`ctx.tick()`).
    pub tick: i64,
    /// Standing on something (`FL_ONGROUND`).
    pub on_ground: bool,
    /// Feet position.
    pub pos: Vector,
    /// Velocity.
    pub vel: Vector,
    /// Walking (not noclip, ladder, frozen...): anything else ends the jump unmeasured.
    pub walking: bool,
}

/// A measured jump.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Jump {
    /// Long jump, bhop or multi bhop.
    pub kind: JumpKind,
    /// Edge to edge (horizontal distance + [`Params::offset`]).
    pub distance: f32,
    /// Horizontal speed at take-off.
    pub pre: f32,
    /// Highest horizontal speed in the air.
    pub max: f32,
    /// Landing height minus take-off height (0 = flat).
    pub height: f32,
    /// Ticks in the air.
    pub air_ticks: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Takeoff {
    pos: Vector,
    pre: f32,
    tick: i64,
    kind: JumpKind,
}

/// Settings of the measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// Upward speed at take-off that makes it a jump (CS2's jump impulse is ~300).
    pub min_jump_speed: f32,
    /// Landing to take-off within this many ticks is a bhop.
    pub bhop_ticks: i64,
    /// Added to the horizontal distance (player width: 32).
    pub offset: f32,
}

impl Default for Params {
    fn default() -> Params {
        Params { min_jump_speed: 100.0, bhop_ticks: 3, offset: 32.0 }
    }
}

/// One player's jump state (keep it per player between ticks).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracker {
    air: Option<Takeoff>,
    max: f32,
    /// Feet position on the last tick on the ground.
    last_ground: Option<Vector>,
    last_land_tick: Option<i64>,
    /// The last landed jump's kind (for bhop chains).
    last_kind: Option<JumpKind>,
    was_on_ground: bool,
    /// In the air after leaving the ground without a jump (a fall).
    falling: bool,
}

impl Tracker {
    /// Forgets the jump in progress (teleports, noclip, respawns).
    pub fn reset(&mut self) {
        *self = Tracker::default();
    }

    /// Whether a jump is being measured.
    pub fn in_air(&self) -> bool {
        self.air.is_some()
    }

    /// One tick. Returns the jump that just landed, if any.
    pub fn sample(&mut self, s: Sample, p: Params) -> Option<Jump> {
        if !s.walking {
            self.reset();
            return None;
        }
        let speed = horizontal(s.vel);
        let mut landed = None;
        if s.on_ground {
            if let Some(t) = self.air.take() {
                landed = Some(Jump {
                    kind: t.kind,
                    distance: horizontal_distance(t.pos, s.pos) + p.offset,
                    pre: t.pre,
                    max: self.max.max(speed),
                    height: s.pos.z - t.pos.z,
                    air_ticks: s.tick - t.tick,
                });
                self.last_kind = Some(t.kind);
                self.last_land_tick = Some(s.tick);
            } else if !self.was_on_ground {
                // Landed from a fall or a drop: not a jump, and no bhop chain.
                self.last_kind = None;
                self.last_land_tick = None;
            }
            self.falling = false;
            self.last_ground = Some(s.pos);
        } else if self.was_on_ground && self.air.is_none() && !self.falling {
            if s.vel.z >= p.min_jump_speed {
                let bhop = self.last_land_tick.is_some_and(|t| s.tick - t <= p.bhop_ticks);
                let kind = match (bhop, self.last_kind) {
                    (false, _) | (true, None) => JumpKind::LongJump,
                    (true, Some(JumpKind::LongJump)) => JumpKind::Bhop,
                    (true, Some(_)) => JumpKind::MultiBhop,
                };
                // Took off from where it last stood (this tick has already moved).
                let pos = self.last_ground.unwrap_or(s.pos);
                self.air = Some(Takeoff { pos, pre: speed, tick: s.tick, kind });
                self.max = speed;
            } else {
                self.falling = true;
            }
        } else if self.air.is_some() {
            self.max = self.max.max(speed);
        }
        self.was_on_ground = s.on_ground;
        landed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ground(tick: i64, x: f32, speed: f32) -> Sample {
        Sample { tick, on_ground: true, pos: Vector::new(x, 0.0, 0.0), vel: Vector::new(speed, 0.0, 0.0), walking: true }
    }

    fn air(tick: i64, x: f32, z: f32, speed: f32, vz: f32) -> Sample {
        Sample { tick, on_ground: false, pos: Vector::new(x, 0.0, z), vel: Vector::new(speed, 0.0, vz), walking: true }
    }

    #[test]
    fn measures_a_long_jump() {
        let p = Params::default();
        let mut t = Tracker::default();
        assert!(t.sample(ground(1, 0.0, 250.0), p).is_none());
        assert!(t.sample(ground(2, 4.0, 260.0), p).is_none());
        assert!(t.sample(air(3, 8.0, 4.0, 265.0, 290.0), p).is_none());
        assert!(t.in_air());
        assert!(t.sample(air(20, 120.0, 40.0, 280.0, 0.0), p).is_none());
        assert!(t.sample(air(40, 200.0, 2.0, 275.0, -280.0), p).is_none());
        let j = t.sample(ground(41, 214.0, 270.0), p).expect("landed");
        assert_eq!(j.kind, JumpKind::LongJump);
        assert_eq!(j.distance, 210.0 + 32.0, "from the last ground position, plus the width");
        assert_eq!((j.pre, j.max, j.height, j.air_ticks), (265.0, 280.0, 0.0, 38));
    }

    #[test]
    fn bhop_chains() {
        let p = Params::default();
        let mut t = Tracker::default();
        t.sample(ground(1, 0.0, 250.0), p);
        t.sample(air(2, 5.0, 4.0, 250.0, 290.0), p);
        assert_eq!(t.sample(ground(40, 200.0, 280.0), p).unwrap().kind, JumpKind::LongJump);
        t.sample(air(41, 205.0, 4.0, 290.0, 290.0), p);
        assert_eq!(t.sample(ground(80, 420.0, 300.0), p).unwrap().kind, JumpKind::Bhop);
        t.sample(air(82, 425.0, 4.0, 310.0, 290.0), p);
        assert_eq!(t.sample(ground(120, 640.0, 300.0), p).unwrap().kind, JumpKind::MultiBhop);
        // Too long on the ground: a long jump again.
        t.sample(ground(130, 650.0, 250.0), p);
        t.sample(air(131, 655.0, 4.0, 250.0, 290.0), p);
        assert_eq!(t.sample(ground(170, 850.0, 250.0), p).unwrap().kind, JumpKind::LongJump);
        assert_eq!(JumpKind::MultiBhop.short(), "MBH");
    }

    #[test]
    fn falls_and_interruptions_are_not_jumps() {
        let p = Params::default();
        let mut t = Tracker::default();
        t.sample(ground(1, 0.0, 250.0), p);
        // Walked off a ledge: no upward speed.
        assert!(t.sample(air(2, 5.0, -2.0, 250.0, -10.0), p).is_none());
        assert!(!t.in_air());
        assert!(t.sample(air(3, 10.0, -20.0, 250.0, -100.0), p).is_none());
        assert!(t.sample(ground(30, 100.0, 250.0), p).is_none());
        // A jump cut short by noclip / a teleport.
        t.sample(air(31, 105.0, 4.0, 250.0, 290.0), p);
        assert!(t.in_air());
        assert!(t.sample(Sample { walking: false, ..air(32, 110.0, 8.0, 250.0, 200.0) }, p).is_none());
        assert!(!t.in_air());
        assert!(t.sample(ground(40, 300.0, 0.0), p).is_none());
        // Landing higher than the take-off.
        t.sample(ground(50, 300.0, 250.0), p);
        t.sample(air(51, 305.0, 4.0, 250.0, 290.0), p);
        let j = t.sample(Sample { pos: Vector::new(400.0, 0.0, 48.0), ..ground(80, 0.0, 200.0) }, p).unwrap();
        assert_eq!(j.height, 48.0);
    }

    #[test]
    fn survives_encoding() {
        let mut t = Tracker::default();
        t.sample(ground(1, 0.0, 250.0), Params::default());
        t.sample(air(2, 5.0, 4.0, 250.0, 290.0), Params::default());
        let bytes = rmp_serde::to_vec_named(&t).unwrap();
        assert_eq!(rmp_serde::from_slice::<Tracker>(&bytes).unwrap(), t);
    }
}
