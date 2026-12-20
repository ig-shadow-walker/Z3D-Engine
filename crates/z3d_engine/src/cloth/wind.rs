//! The game's wind, and how air pushes cloth.
//!
//! Both are plain arithmetic on purpose: the three.js runtime and the GPU solver compute the
//! same numbers from the same definitions (see `Wind::at` and `push`).

use bevy::prelude::*;
use serde::Deserialize;

/// Kilograms in a cubic metre of air.
const AIR: f32 = 1.2;

/// The wind, everywhere in the game: z3d.toml's `[wind]`, changed any time by the game.
///
/// ```toml
/// [wind]
/// direction = [1, 0, 0]   # where it blows to
/// speed = 4.0             # metres a second (2 a breeze, 8 a strong wind, 20 a storm)
/// gusts = 0.5             # 0 steady ... 1 rising and falling by its whole speed
/// gust_seconds = 3.0      # about how long a gust lasts
/// turbulence = 0.2        # swirls that differ from place to place, as a share of its speed
/// drift = 0.08            # metres a second the air stirs at even with no wind
/// ```
#[derive(Resource, Reflect, Deserialize, Debug, Clone, PartialEq)]
#[reflect(Resource, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Wind {
    pub direction: Vec3,
    pub speed: f32,
    pub gusts: f32,
    pub gust_seconds: f32,
    pub turbulence: f32,
    /// Metres a second the air stirs at even when no wind blows. Too little to see on cloth
    /// that hangs; enough to tip a sheet balanced on its edge, so a flag with no wind droops.
    /// At 0 the air is perfectly still, and such a flag stands out like a board.
    pub drift: f32,
}

impl Default for Wind {
    fn default() -> Self {
        Wind { direction: Vec3::X, speed: 0.0, gusts: 0.5, gust_seconds: 3.0, turbulence: 0.2, drift: 0.08 }
    }
}

impl Wind {
    /// Reads z3d.toml's `[wind]` table.
    pub fn from_table(table: &toml::Table) -> Result<Wind, String> {
        let wind: Wind = table.clone().try_into().map_err(|e: toml::de::Error| format!("[wind]: {}", e.message()))?;
        wind.check().map_err(|e| format!("[wind] {e}"))?;
        Ok(wind)
    }

    /// Whether every value is one the wind can have.
    pub fn check(&self) -> Result<(), String> {
        if !self.direction.is_finite() || self.direction.length_squared() < 1.0e-6 {
            return Err("direction: it needs a direction to blow to, such as [1, 0, 0]".into());
        }
        if !(0.0..=200.0).contains(&self.speed) {
            return Err(format!("speed = {}: it goes from 0 to 200 metres a second", self.speed));
        }
        if !(0.0..=1.0).contains(&self.gusts) {
            return Err(format!("gusts = {}: it goes from 0 to 1", self.gusts));
        }
        if !(self.gust_seconds >= 0.1) {
            return Err(format!("gust_seconds = {}: at least 0.1", self.gust_seconds));
        }
        if !(0.0..=2.0).contains(&self.turbulence) {
            return Err(format!("turbulence = {}: it goes from 0 to 2", self.turbulence));
        }
        if !(0.0..=1.0).contains(&self.drift) {
            return Err(format!("drift = {}: it goes from 0 to 1 (metres a second)", self.drift));
        }
        Ok(())
    }

    /// The wind's velocity at a place, `time` seconds into the game.
    ///
    /// Gusts are a slow wave that travels downwind at the wind's own speed; turbulence is a
    /// field of swirls drifting through the world, which `drift` keeps stirring with no wind. (This exact formula is also in the three.js
    /// runtime's cloth/wind.ts and in cloth.wesl.)
    pub fn at(&self, place: Vec3, time: f32) -> Vec3 {
        let q = place * 0.35 + Vec3::new(time * 0.9, time * 0.7, time * 1.1);
        let swirl = Vec3::new((q.y * 1.7 + q.z * 1.3).sin(), (q.z * 1.9 + q.x * 1.1).sin(), (q.x * 1.5 + q.y * 2.3).sin());
        if self.speed <= 0.0 {
            return swirl * self.drift;
        }
        let direction = self.direction.normalize_or_zero();
        let seconds = self.gust_seconds.max(0.1);
        let phase = time / seconds - place.dot(direction) / (self.speed.max(0.1) * seconds);
        let tau = std::f32::consts::TAU;
        let gust = (tau * phase).sin() * 0.6 + (tau * phase * 2.31 + 1.7).sin() * 0.4;
        let speed = self.speed * (1.0 + self.gusts * gust);
        direction * speed + swirl * (self.turbulence * self.speed + self.drift)
    }
}

/// Air pushing a cloth for one step of `dt` seconds: changes `velocities`.
///
/// For each triangle, the air's velocity against it (the wind there, less the triangle's own)
/// pushes it two ways. Drag pushes along the air's motion, in proportion to how squarely the
/// triangle faces it. Lift pushes across the air's motion, towards the side the triangle
/// leans to, and is strongest at 45 degrees. Both grow with the square of the speed, as in
/// real air. Each corner takes a third of the push; a push never takes a corner past the
/// air's own speed (that keeps light cloth steady in strong wind).
#[allow(clippy::too_many_arguments)]
pub fn push(
    wind: &Wind,
    time: f32,
    dt: f32,
    drag: f32,
    lift: f32,
    faces: &[[u32; 3]],
    inv_mass: &[f32],
    positions: &[[f32; 3]],
    velocities: &mut [[f32; 3]],
) {
    if drag <= 0.0 && lift <= 0.0 {
        return;
    }
    for face in faces {
        let corners = face.map(|i| Vec3::from_array(positions[i as usize]));
        let own = face.iter().map(|&i| Vec3::from_array(velocities[i as usize])).sum::<Vec3>() / 3.0;
        let Some(pushed) = FacePush::of(wind, time, drag, lift, corners, own) else { continue };
        for &i in face {
            let change = pushed.on_corner(dt, inv_mass[i as usize]);
            let v = &mut velocities[i as usize];
            v[0] += change.x;
            v[1] += change.y;
            v[2] += change.z;
        }
    }
}

/// The air's push on one triangle.
#[derive(Debug, Clone, Copy)]
pub struct FacePush {
    /// The way the air moves against the triangle, and how fast.
    along: Vec3,
    speed: f32,
    /// The way lift pushes.
    across: Vec3,
    /// Newtons, before each corner's share.
    drag_force: f32,
    lift_force: f32,
}

impl FacePush {
    /// The push on a triangle with these corners (in the world) moving at `own` metres a
    /// second; none on a triangle with no area or in air that doesn't move against it.
    pub fn of(wind: &Wind, time: f32, drag: f32, lift: f32, [a, b, c]: [Vec3; 3], own: Vec3) -> Option<FacePush> {
        let cross = (b - a).cross(c - a);
        let double_area = cross.length();
        if double_area < 1.0e-12 {
            return None;
        }
        let area = double_area * 0.5;
        let mut normal = cross / double_area;
        let air = wind.at((a + b + c) / 3.0, time) - own;
        let speed = air.length();
        if speed < 1.0e-4 {
            return None;
        }
        let along = air / speed;
        let mut facing = normal.dot(along);
        if facing < 0.0 {
            normal = -normal;
            facing = -facing;
        }
        let pressure = 0.5 * AIR * area * speed * speed;
        let across = (normal - along * facing).normalize_or_zero();
        let leaning = (1.0 - facing * facing).max(0.0).sqrt();
        Some(FacePush { along, speed, across, drag_force: pressure * drag * facing, lift_force: pressure * lift * facing * leaning })
    }

    /// How it changes the velocity of one corner (of `inv_mass`) over `dt` seconds.
    pub fn on_corner(&self, dt: f32, inv_mass: f32) -> Vec3 {
        if inv_mass <= 0.0 {
            return Vec3::ZERO;
        }
        let change = dt * inv_mass / 3.0;
        self.along * (self.drag_force * change).min(self.speed * 0.9) + self.across * (self.lift_force * change).min(self.speed * 0.5)
    }
}

/// Metres a second under which cloth's own friction slows it.
pub const SETTLE_SPEED: f32 = 0.5;

/// Cloth's own friction for one step of `dt` seconds: changes `velocities`.
///
/// A vertex moving slowly against its wearer loses `rate` of that movement a second; the
/// loss fades to nothing as its speed nears [`SETTLE_SPEED`], so cloth that swings or flaps
/// is left alone and cloth that barely moves comes to rest. (Air drag grows with the square
/// of the speed, so it does next to nothing to slow movement; a solver that holds a hanging
/// cloth up with a few passes keeps stirring it a little.)
pub fn settle(rate: f32, dt: f32, wearer: Vec3, inv_mass: &[f32], velocities: &mut [[f32; 3]]) {
    for (velocity, weight) in velocities.iter_mut().zip(inv_mass) {
        if *weight <= 0.0 {
            continue;
        }
        let against = Vec3::from_array(*velocity) - wearer;
        let speed = against.length();
        if speed >= SETTLE_SPEED {
            continue;
        }
        let keep = (1.0 - rate * dt * (1.0 - speed / SETTLE_SPEED)).max(0.0);
        *velocity = (wearer + against * keep).to_array();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_air_barely_stirs_and_wind_blows_its_way() {
        let mut wind = Wind::default();
        // With no wind the air stirs at its drift, a different way from place to place.
        let here = wind.at(Vec3::new(1.0, 2.0, 3.0), 4.0);
        assert!(here.length() > 0.0 && here.abs().max_element() <= wind.drift, "{here}");
        assert_ne!(here, wind.at(Vec3::new(3.0, 2.0, 1.0), 4.0));
        wind.drift = 0.0;
        assert_eq!(wind.at(Vec3::new(1.0, 2.0, 3.0), 4.0), Vec3::ZERO);
        wind.speed = 5.0;
        wind.gusts = 0.0;
        wind.turbulence = 0.0;
        assert!((wind.at(Vec3::new(1.0, 2.0, 3.0), 4.0) - Vec3::X * 5.0).length() < 1e-5);
        // Gusts keep it between nothing and twice its speed; the average is its speed.
        wind.gusts = 1.0;
        let speeds: Vec<f32> = (0..3000).map(|i| wind.at(Vec3::ZERO, i as f32 * 0.01).x).collect();
        assert!(speeds.iter().all(|s| (-0.01..=10.01).contains(s)));
        let mean = speeds.iter().sum::<f32>() / speeds.len() as f32;
        assert!((mean - 5.0).abs() < 0.3, "{mean}");
    }

    #[test]
    fn slow_cloth_settles_and_fast_cloth_is_left_alone() {
        let wearer = Vec3::new(3.0, 0.0, 0.0);
        let mut velocities = [[3.1, 0.0, 0.0], [3.0, 0.25, 0.0], [5.0, 0.0, 0.0], [3.1, 0.0, 0.0]];
        settle(6.0, 0.1, wearer, &[1.0, 1.0, 1.0, 0.0], &mut velocities);
        // 0.1 m/s against its wearer: loses 6 * 0.1 * (1 - 0.2) = 48% of that.
        assert!((velocities[0][0] - 3.052).abs() < 1e-5, "{:?}", velocities[0]);
        // 0.25 m/s: half way to the limit, so half the rate.
        assert!((velocities[1][1] - 0.175).abs() < 1e-5, "{:?}", velocities[1]);
        assert_eq!(velocities[2], [5.0, 0.0, 0.0], "fast: untouched");
        assert_eq!(velocities[3], [3.1, 0.0, 0.0], "held: untouched");
    }

    #[test]
    fn the_settings_table_reads_and_checks() {
        let table: toml::Table = toml::from_str("direction = [0, 0, -1]\nspeed = 6").unwrap();
        let wind = Wind::from_table(&table).unwrap();
        assert_eq!((wind.direction, wind.speed, wind.gusts), (Vec3::NEG_Z, 6.0, 0.5));
        let bad: toml::Table = toml::from_str("speed = -1").unwrap();
        assert!(Wind::from_table(&bad).unwrap_err().contains("speed"));
        let bad: toml::Table = toml::from_str("strength = 1").unwrap();
        assert!(Wind::from_table(&bad).unwrap_err().contains("strength"));
        let bad: toml::Table = toml::from_str("direction = [0, 0, 0]").unwrap();
        assert!(Wind::from_table(&bad).unwrap_err().contains("direction"));
    }

    #[test]
    fn air_pushes_a_facing_triangle_and_slides_past_an_edge_on_one() {
        let wind = Wind { speed: 10.0, gusts: 0.0, turbulence: 0.0, drift: 0.0, ..default() };
        let faces = [[0, 1, 2]];
        let inv_mass = [10.0, 10.0, 0.0];
        // Facing the wind (it blows along +X; the triangle lies in the YZ plane).
        let facing = [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let mut velocities = [[0.0; 3]; 3];
        push(&wind, 0.0, 1.0 / 60.0, 1.0, 0.0, &faces, &inv_mass, &facing, &mut velocities);
        // 0.5 * 1.2 * 0.5 m² * 100 = 30 N; a third to a 0.1 kg corner for 1/60 s: 1.67 m/s.
        assert!((velocities[0][0] - 30.0 / 3.0 * 10.0 / 60.0).abs() < 1e-3, "{:?}", velocities[0]);
        assert_eq!(velocities[0], velocities[1]);
        assert_eq!(velocities[2], [0.0; 3], "held corners stay");
        // Edge on: nothing.
        let edge_on = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let mut velocities = [[0.0; 3]; 3];
        push(&wind, 0.0, 1.0 / 60.0, 1.0, 1.0, &faces, &inv_mass, &edge_on, &mut velocities);
        assert!(velocities[0].iter().all(|v| v.abs() < 1e-5), "{:?}", velocities[0]);
        // Leaning at 45 degrees: lift pushes it across the wind, to the side it leans.
        let leaning = [[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let mut velocities = [[0.0; 3]; 3];
        push(&wind, 0.0, 1.0 / 60.0, 0.0, 1.0, &faces, &inv_mass, &leaning, &mut velocities);
        assert!(velocities[0][1].abs() > 0.5 && velocities[0][0].abs() < 1e-4, "{:?}", velocities[0]);
        // Cloth moving through still air slows down, never past stopping.
        let still = Wind { drift: 0.0, ..default() };
        let mut velocities = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]];
        velocities[0] = [-300.0, 0.0, 0.0];
        velocities[1] = [-300.0, 0.0, 0.0];
        velocities[2] = [-300.0, 0.0, 0.0];
        push(&still, 0.0, 1.0 / 60.0, 5.0, 0.0, &faces, &[1000.0, 1000.0, 1000.0], &facing, &mut velocities);
        assert!(velocities[0][0] > -300.0 && velocities[0][0] <= -29.9, "{:?}", velocities[0]);
    }
}
