//! Game feel: how a hit, a landing or an explosion lands on the player. Two pieces games
//! otherwise write again and again:
//!
//! - [`Shake`] on a camera: trauma-based shake. Hits add trauma (0 to 1); the camera shakes
//!   by its square, so small hits barely move it and big ones jolt it, and it settles on its
//!   own.
//! - [`Hitstop`]: the game's clock almost stops for a few hundredths of a second on a heavy
//!   hit, so it reads as weighty.
//!
//! Both run on [`FeelClock`], the game's clock without its speed (hitstop's or slow motion's):
//! they stop while the game is paused, and keep moving through a hitstop. With z3d controlling
//! the clock (`z3d pause`, `z3d step`, playtests), each step is 1/60 of a second for them too,
//! so the same steps give the same pictures. Feedback of the game's own that should keep
//! moving through a hitstop (a screen flash fading, a field-of-view punch) reads it too.

use bevy::prelude::*;
use bevy::time::TimeSystems;
use bevy::transform::TransformSystems;

pub struct FeelPlugin;

impl Plugin for FeelPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<Shake>()
            .init_resource::<Hitstop>()
            .init_resource::<FeelClock>()
            .add_systems(First, (tick_feel_clock.after(TimeSystems), take_shake_off).chain())
            .add_systems(PostUpdate, put_shake_on.before(TransformSystems::Propagate))
            .add_systems(Last, run_hitstop);
    }
}

/// The game's time without its speed: it moves with real time while the game's clock runs
/// (not paused), whatever a [`Hitstop`] or slow motion does to the game's speed, and by 1/60
/// of a second a step while z3d controls the clock. For feedback that should keep moving
/// through a hitstop (a flash fading, a camera punch); gameplay uses `Res<Time>`.
///
/// ```ignore
/// fn fade_flash(clock: Res<FeelClock>, mut flash: ResMut<Flash>) {
///     flash.0 = (flash.0 - clock.delta_secs() * 8.0).max(0.0);
/// }
/// ```
#[derive(Resource, Default, Debug)]
pub struct FeelClock {
    elapsed: f32,
    delta: f32,
}

impl FeelClock {
    /// Seconds since the last frame (0 while the game is paused).
    pub fn delta_secs(&self) -> f32 {
        self.delta
    }

    /// Seconds it has run.
    pub fn elapsed_secs(&self) -> f32 {
        self.elapsed
    }
}

fn tick_feel_clock(mut clock: ResMut<FeelClock>, real: Res<Time<Real>>, game: Res<Time<Virtual>>) {
    clock.delta = if game.is_paused() { 0.0 } else { real.delta_secs().min(0.25) };
    clock.elapsed += clock.delta;
}

/// Shakes the camera it's on. Add trauma when something hits:
///
/// ```ignore
/// fn on_explosion(mut cameras: Query<&mut Shake>) {
///     for mut shake in &mut cameras {
///         shake.add(0.6);
///     }
/// }
/// ```
///
/// The camera moves (across its view, up and down) and turns round its view by up to
/// `distance` and `roll` times trauma², and trauma falls by `recovery` a second. The shake
/// is taken off again before the game's own systems run, so they see (and can move) the
/// camera where it really is. In a scene file: `Shake { distance: 0.3 }`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct Shake {
    /// How shaken it is now, from 0 (still) to 1 (as much as it shakes).
    pub trauma: f32,
    /// How much trauma it loses a second (1.5: a full shake settles in about 2/3 of a second).
    pub recovery: f32,
    /// The furthest it moves at full trauma, in world units: about 0.2 to 0.5 for a 3D camera,
    /// 8 to 20 for a 2D one (whose units are pixels).
    pub distance: f32,
    /// The most it turns round its view at full trauma, in radians (0.05 is about 3°).
    pub roll: f32,
    /// How quickly it shakes, in wobbles a second.
    pub speed: f32,
    /// How much of the shake to show, from 0 to 1: the players' setting for less motion (0
    /// turns shaking off and keeps the trauma's timing).
    pub strength: f32,
}

impl Default for Shake {
    fn default() -> Self {
        Shake { trauma: 0.0, recovery: 1.5, distance: 0.25, roll: 0.05, speed: 18.0, strength: 1.0 }
    }
}

impl Shake {
    /// Adds trauma (up to 1): about 0.2 for a small hit, 0.5 for a big one, 0.8 or more for an
    /// explosion next to the player.
    pub fn add(&mut self, trauma: f32) {
        self.trauma = (self.trauma + trauma.max(0.0)).min(1.0);
    }

    /// How far it's moved (across, up) and turned (radians) at `time` seconds, at its trauma.
    pub fn offset(&self, time: f32) -> (Vec2, f32) {
        let amount = self.trauma.clamp(0.0, 1.0).powi(2) * self.strength.clamp(0.0, 1.0);
        if amount == 0.0 {
            return (Vec2::ZERO, 0.0);
        }
        let t = time * self.speed;
        let across = wobble(t, 0.0) * self.distance * amount;
        let up = wobble(t, 17.0) * self.distance * amount;
        let turn = wobble(t, 41.0) * self.roll * amount;
        (Vec2::new(across, up), turn)
    }
}

/// A smooth, repeatable wobble from -1 to 1 (three waves that don't line up).
fn wobble(t: f32, seed: f32) -> f32 {
    ((t + seed).sin() * 0.5 + (t * 2.31 + seed * 1.7).sin() * 0.3 + (t * 4.73 + seed * 2.9).sin() * 0.2).clamp(-1.0, 1.0)
}

/// The shake put on a camera this frame, to take off at the start of the next.
#[derive(Component, Default)]
struct ShakeOn {
    translation: Vec3,
    roll: Quat,
}

fn take_shake_off(mut cameras: Query<(&mut Transform, &ShakeOn)>) {
    for (mut transform, on) in &mut cameras {
        transform.translation -= on.translation;
        transform.rotation *= on.roll.inverse();
    }
}

fn put_shake_on(mut commands: Commands, clock: Res<FeelClock>, mut cameras: Query<(Entity, &mut Transform, &mut Shake, Option<&mut ShakeOn>)>) {
    for (entity, mut transform, mut shake, on) in &mut cameras {
        let (moved, turned) = shake.offset(clock.elapsed);
        let translation = transform.rotation * moved.extend(0.0);
        let roll = Quat::from_rotation_z(turned);
        transform.translation += translation;
        transform.rotation *= roll;
        match on {
            Some(mut on) => *on = ShakeOn { translation, roll },
            None => {
                commands.entity(entity).insert(ShakeOn { translation, roll });
            }
        }
        if shake.trauma > 0.0 {
            shake.trauma = (shake.trauma - shake.recovery * clock.delta).max(0.0);
        }
    }
}

/// Stops (or slows) the game's clock for a moment: a hitstop, on heavy hits.
///
/// ```ignore
/// fn on_hit(mut hitstop: ResMut<Hitstop>) {
///     hitstop.start(0.08);
/// }
/// ```
///
/// Everything on the game's clock stops (movement, physics, animation, particles); the
/// picture, input, [`Shake`] and sounds go on. Hitstops that overlap last until the longest
/// ends. A speed the game set itself (slow motion) comes back after.
#[derive(Resource, Debug, Default)]
pub struct Hitstop {
    left: f32,
    speed: f32,
    /// The game's speed before the hitstop, while one is on.
    before: Option<f32>,
}

impl Hitstop {
    /// Stops the game's clock for `seconds` (about 0.05 for a light hit, 0.1 to 0.15 for a
    /// heavy one; longer starts to feel like a freeze).
    pub fn start(&mut self, seconds: f32) {
        self.start_slow(seconds, 0.0);
    }

    /// Runs the game's clock at `speed` (0: stopped, 0.1: a tenth) for `seconds`.
    pub fn start_slow(&mut self, seconds: f32, speed: f32) {
        if seconds > self.left {
            self.left = seconds;
        }
        self.speed = if self.before.is_some() { self.speed.min(speed.max(0.0)) } else { speed.max(0.0) };
    }

    /// Whether a hitstop is on.
    pub fn active(&self) -> bool {
        self.left > 0.0
    }

    /// The seconds it has left.
    pub fn left(&self) -> f32 {
        self.left.max(0.0)
    }
}

fn run_hitstop(mut hitstop: ResMut<Hitstop>, clock: Res<FeelClock>, mut game: ResMut<Time<Virtual>>) {
    if hitstop.left > 0.0 {
        if hitstop.before.is_none() {
            hitstop.before = Some(game.relative_speed());
        } else {
            // The first frame's time ran before it started; count from the next.
            hitstop.left -= clock.delta;
        }
        let speed = hitstop.speed;
        if game.relative_speed() != speed {
            game.set_relative_speed(speed);
        }
    }
    if hitstop.left <= 0.0 {
        hitstop.left = 0.0;
        if let Some(before) = hitstop.before.take() {
            game.set_relative_speed(before);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shake_grows_with_trauma_squared_and_settles() {
        let mut shake = Shake::default();
        assert_eq!(shake.offset(1.0), (Vec2::ZERO, 0.0));
        shake.add(0.5);
        let small = (0..100).map(|i| shake.offset(i as f32 * 0.01).0.length()).fold(0.0, f32::max);
        shake.add(0.5);
        let big = (0..100).map(|i| shake.offset(i as f32 * 0.01).0.length()).fold(0.0, f32::max);
        assert!(big > small * 3.0, "trauma² ({small} → {big})");
        assert!(big <= shake.distance * 1.5);
        shake.add(5.0);
        assert_eq!(shake.trauma, 1.0);
        shake.strength = 0.0;
        assert_eq!(shake.offset(0.3).0, Vec2::ZERO, "less motion: no shake");
    }

    #[test]
    fn hitstop_stops_the_clock_and_gives_back_its_speed() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_plugins(FeelPlugin);
        app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(std::time::Duration::from_secs_f32(1.0 / 60.0)));
        app.update();
        app.world_mut().resource_mut::<Time<Virtual>>().set_relative_speed(0.5);
        app.world_mut().resource_mut::<Hitstop>().start(0.1);
        app.update();
        assert_eq!(app.world().resource::<Time<Virtual>>().relative_speed(), 0.0);
        let before = app.world().resource::<Time<Virtual>>().elapsed_secs();
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(app.world().resource::<Time<Virtual>>().elapsed_secs(), before, "the game's clock stood still");
        for _ in 0..10 {
            app.update();
        }
        assert!(!app.world().resource::<Hitstop>().active());
        assert_eq!(app.world().resource::<Time<Virtual>>().relative_speed(), 0.5, "the game's own speed came back");
    }

    #[test]
    fn shake_is_taken_off_before_the_game_runs() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_plugins(FeelPlugin);
        app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(std::time::Duration::from_secs_f32(1.0 / 60.0)));
        let camera = app.world_mut().spawn((Transform::from_xyz(1.0, 2.0, 3.0), Shake { trauma: 1.0, ..default() })).id();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        app.add_systems(Update, move |cameras: Query<&Transform, With<Shake>>| {
            log.lock().unwrap().push(cameras.single().unwrap().translation);
        });
        for _ in 0..5 {
            app.update();
        }
        assert!(seen.lock().unwrap().iter().all(|t| (*t - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-4), "the game sees the real place");
        let shaken = app.world().get::<Transform>(camera).unwrap().translation;
        assert!((shaken - Vec3::new(1.0, 2.0, 3.0)).length() > 1e-4, "the picture sees the shake");
    }
}
