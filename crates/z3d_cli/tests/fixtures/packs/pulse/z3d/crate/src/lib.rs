//! The pulse pack: `Pulse` makes an entity breathe, its size swelling and shrinking.
//!
//! A game that lists the pack (`z3d pack add pulse`) gets [`Pack`] added for it (z3d writes
//! the game's `src/packs.rs`), so scene files can use `Pulse { speed: 2.0, amount: 0.15 }`.

use z3d_engine::prelude::*;

/// The pack's plugin. Every pack's crate has one named `Pack`.
pub struct Pack;

impl Plugin for Pack {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, pulse);
    }
}

/// Swells and shrinks the entity's size around the size it had when the pulse began.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Pulse {
    /// Pulses per second.
    pub speed: f32,
    /// How far it swells: 0.15 is 15% bigger at the top of each pulse.
    pub amount: f32,
    /// Seconds into the pulse (z3d's tools can read and set it).
    pub phase: f32,
    /// The size it pulses around: taken from the entity when it first pulses.
    #[reflect(ignore)]
    base: Option<Vec3>,
}

impl Default for Pulse {
    fn default() -> Self {
        Self { speed: 1.0, amount: 0.15, phase: 0.0, base: None }
    }
}

impl Pulse {
    /// How much bigger than its base size the entity is at this phase (0 to `amount`).
    pub fn swell(&self) -> f32 {
        let wave = 0.5 - 0.5 * (self.phase * self.speed * std::f32::consts::TAU).cos();
        self.amount * wave
    }
}

fn pulse(time: Res<Time>, mut pulsing: Query<(&mut Transform, &mut Pulse)>) {
    for (mut transform, mut pulse) in &mut pulsing {
        let base = *pulse.base.get_or_insert(transform.scale);
        pulse.phase += time.delta_secs();
        transform.scale = base * (1.0 + pulse.swell());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swells_from_nothing_to_its_amount() {
        let mut pulse = Pulse { speed: 2.0, amount: 0.2, ..default() };
        assert_eq!(pulse.swell(), 0.0);
        pulse.phase = 0.25; // half a pulse at 2 per second
        assert!((pulse.swell() - 0.2).abs() < 1e-6);
    }
}
