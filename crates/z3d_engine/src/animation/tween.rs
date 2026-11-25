//! Tweens: a field of any component taken to a value over time, in scene files or from code.
//!
//! ```text
//! #Door
//! Tween { field: "Transform.translation.y", to: TweenValue::Float(2.0), duration: 1.5, ease: EaseFunction::CubicInOut }
//! --
//! #Coin
//! Tween { field: "Transform.rotation", to: TweenValue::Angles(Vec3 { x: 0.0, y: 180.0, z: 0.0 }), duration: 2.0, repeat: TweenRepeat::Loop }
//! --
//! #Banner
//! Tweens([
//!     Tween { field: "BackgroundColor.0", to: TweenValue::Color(Color::srgba(0.0, 0.0, 0.0, 0.0)), duration: 0.5, delay: 2.0, then: TweenEnd::Despawn },
//!     Tween { field: "UiTransform.scale", to: TweenValue::Vec2(Vec2 { x: 1.2, y: 1.2 }), duration: 0.25, repeat: TweenRepeat::PingPong },
//! ])
//! ```
//!
//! `field` is a component's name and the path to a field in it. The field is a number, a
//! Vec2/3/4, a Color or a rotation (`TweenValue::Angles`, in degrees). A tween starts from the
//! field's value when it starts (or `from`), and fires [`TweenDone`] when it ends.

use bevy::color::Mix;
use bevy::curve::{Curve, EaseFunction};
use bevy::ecs::reflect::{AppTypeRegistry, ReflectComponent};
use bevy::prelude::*;
use bevy::reflect::{GetPath, PartialReflect};

/// A field taken to a value over time.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Tween {
    /// A component's name and the path to the field: `Transform.translation.y`.
    pub field: String,
    pub to: TweenValue,
    /// Where it starts from (none: the field's value when it starts).
    pub from: Option<TweenValue>,
    /// Seconds, one way.
    pub duration: f32,
    /// Seconds before it starts.
    pub delay: f32,
    pub ease: EaseFunction,
    pub repeat: TweenRepeat,
    /// For Loop and PingPong: how many times through (0: forever).
    pub times: u32,
    /// What happens when it's done.
    pub then: TweenEnd,
    /// Seconds it has run (the delay included).
    pub elapsed: f32,
    /// The value it started from.
    pub start: Option<TweenValue>,
    pub done: bool,
    /// Why it can't run: a field there isn't, or of another kind than `to`.
    pub error: Option<String>,
}

impl Default for Tween {
    fn default() -> Self {
        Tween {
            field: String::new(),
            to: TweenValue::Float(0.0),
            from: None,
            duration: 1.0,
            delay: 0.0,
            ease: EaseFunction::QuadraticInOut,
            repeat: TweenRepeat::Once,
            times: 0,
            then: TweenEnd::Stay,
            elapsed: 0.0,
            start: None,
            done: false,
            error: None,
        }
    }
}

impl Tween {
    pub fn new(field: impl Into<String>, to: TweenValue, duration: f32) -> Self {
        Tween { field: field.into(), to, duration, ..default() }
    }
}

/// Several tweens on one entity.
#[derive(Component, Reflect, Debug, Clone, PartialEq, Default)]
#[reflect(Component, Default)]
pub struct Tweens(pub Vec<Tween>);

#[derive(Reflect, Debug, Clone, Copy, PartialEq)]
pub enum TweenValue {
    Float(f32),
    Vec2(Vec2),
    Vec3(Vec3),
    Vec4(Vec4),
    Color(Color),
    /// A rotation as angles about X, Y and Z, in degrees.
    Angles(Vec3),
    Rotation(Quat),
}

#[derive(Reflect, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TweenRepeat {
    #[default]
    Once,
    /// From the start again, each time.
    Loop,
    /// There and back.
    PingPong,
}

#[derive(Reflect, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TweenEnd {
    /// The tween stays (done).
    #[default]
    Stay,
    /// The tween is removed.
    Remove,
    /// The entity goes.
    Despawn,
}

/// A tween finished.
#[derive(EntityEvent, Debug, Clone, PartialEq)]
pub struct TweenDone {
    pub entity: Entity,
    pub field: String,
}

/// Runs every tween for the frame.
pub fn run_tweens(world: &mut World) {
    let mut single = world.query_filtered::<Entity, With<Tween>>();
    let mut many = world.query_filtered::<Entity, With<Tweens>>();
    let entities: Vec<(Entity, bool)> = single.iter(world).map(|e| (e, false)).chain(many.iter(world).map(|e| (e, true))).collect();
    if entities.is_empty() {
        return;
    }
    let dt = world.resource::<Time>().delta_secs();
    for (entity, is_list) in entities {
        let mut list: Vec<Tween> = if is_list { world.get::<Tweens>(entity).unwrap().0.clone() } else { vec![world.get::<Tween>(entity).unwrap().clone()] };
        if list.iter().all(|t| t.done) {
            continue;
        }
        let mut finished = Vec::new();
        for (i, tween) in list.iter_mut().enumerate() {
            if tween.done {
                continue;
            }
            if let Err(error) = step(world, entity, tween, dt) {
                tween.error = Some(error);
                tween.done = true;
            }
            if tween.done && tween.error.is_none() {
                finished.push(i);
            }
        }
        let mut despawn = false;
        for &i in &finished {
            world.trigger(TweenDone { entity, field: list[i].field.clone() });
            despawn |= list[i].then == TweenEnd::Despawn;
        }
        if despawn {
            if let Ok(e) = world.get_entity_mut(entity) {
                e.despawn();
            }
            continue;
        }
        let removed: Vec<usize> = finished.iter().copied().filter(|i| list[*i].then == TweenEnd::Remove).collect();
        for i in removed.into_iter().rev() {
            list.remove(i);
        }
        let Ok(mut e) = world.get_entity_mut(entity) else { continue };
        if is_list {
            if let Some(mut tweens) = e.get_mut::<Tweens>() {
                tweens.0 = list;
            }
        } else if list.is_empty() {
            e.remove::<Tween>();
        } else if let Some(mut tween) = e.get_mut::<Tween>() {
            *tween = list.pop().unwrap();
        }
    }
}

fn step(world: &mut World, entity: Entity, tween: &mut Tween, dt: f32) -> Result<(), String> {
    tween.elapsed += dt;
    let active = tween.elapsed - tween.delay;
    if active < 0.0 {
        return Ok(());
    }
    if tween.start.is_none() {
        let start = match tween.from {
            Some(from) => from,
            None => with_field(world, entity, &tween.field, |f| read(f, &tween.to))??,
        };
        tween.start = Some(start);
    }
    let start = tween.start.unwrap();
    let length = tween.duration.max(1e-6);
    let cycles = active / length;
    let limit = match tween.repeat {
        TweenRepeat::Once => Some(1),
        _ => (tween.times > 0).then_some(tween.times),
    };
    let ended = limit.is_some_and(|n| cycles >= n as f32);
    let round = if ended { limit.unwrap() as f32 - 1.0 } else { cycles.floor() };
    let phase = if ended { 1.0 } else { cycles.fract() };
    let t = match tween.repeat {
        TweenRepeat::PingPong if round as u32 % 2 == 1 => 1.0 - phase,
        _ => phase,
    };
    let eased = tween.ease.sample_clamped(t);
    let value = mix(start, tween.to, eased)?;
    with_field(world, entity, &tween.field, |f| write(f, value))??;
    tween.done = ended;
    Ok(())
}

/// Runs `f` on an entity's field, given as `Component.path.to.field`.
fn with_field<R>(world: &mut World, entity: Entity, field: &str, f: impl FnOnce(&mut dyn PartialReflect) -> R) -> Result<R, String> {
    let (component, path) = field.split_once('.').unwrap_or((field, ""));
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let registration = registry
        .iter()
        .find(|r| r.type_info().type_path_table().short_path() == component && r.data::<ReflectComponent>().is_some())
        .or_else(|| registry.get_with_type_path(component))
        .ok_or_else(|| format!("there's no component `{component}`"))?;
    let reflect = registration.data::<ReflectComponent>().ok_or_else(|| format!("`{component}` isn't a component"))?.clone();
    let mut entity_mut = world.get_entity_mut(entity).map_err(|_| "the entity is gone".to_string())?;
    let mut value = reflect.reflect_mut(&mut entity_mut).ok_or_else(|| format!("the entity has no {component}"))?;
    if path.is_empty() {
        return Ok(f(value.as_partial_reflect_mut()));
    }
    let target = value.reflect_path_mut(format!(".{path}").as_str()).map_err(|e| format!("{component} has no `{path}`: {e}"))?;
    Ok(f(target))
}

fn kind(value: &TweenValue) -> &'static str {
    match value {
        TweenValue::Float(_) => "a number",
        TweenValue::Vec2(_) => "a Vec2",
        TweenValue::Vec3(_) => "a Vec3",
        TweenValue::Vec4(_) => "a Vec4",
        TweenValue::Color(_) => "a Color",
        TweenValue::Angles(_) | TweenValue::Rotation(_) => "a rotation",
    }
}

fn read(field: &mut dyn PartialReflect, like: &TweenValue) -> Result<TweenValue, String> {
    let field = field.try_as_reflect().ok_or("that field can't be read")?;
    let found = if let Some(v) = field.downcast_ref::<f32>() {
        TweenValue::Float(*v)
    } else if let Some(v) = field.downcast_ref::<Vec2>() {
        TweenValue::Vec2(*v)
    } else if let Some(v) = field.downcast_ref::<Vec3>() {
        TweenValue::Vec3(*v)
    } else if let Some(v) = field.downcast_ref::<Vec4>() {
        TweenValue::Vec4(*v)
    } else if let Some(v) = field.downcast_ref::<Color>() {
        TweenValue::Color(*v)
    } else if let Some(v) = field.downcast_ref::<Quat>() {
        TweenValue::Rotation(*v)
    } else {
        return Err(format!("that field is a {}, which tweens can't change (numbers, Vec2/3/4, Color, rotations)", field.reflect_short_type_path()));
    };
    if kind(&found) != kind(like) {
        return Err(format!("that field is {}, but `to` is {}", kind(&found), kind(like)));
    }
    Ok(found)
}

fn write(field: &mut dyn PartialReflect, value: TweenValue) -> Result<(), String> {
    let field = field.try_as_reflect_mut().ok_or("that field can't be changed")?;
    let wrong = || format!("that field isn't {}", kind(&value));
    match value {
        TweenValue::Float(v) => *field.downcast_mut::<f32>().ok_or_else(wrong)? = v,
        TweenValue::Vec2(v) => *field.downcast_mut::<Vec2>().ok_or_else(wrong)? = v,
        TweenValue::Vec3(v) => *field.downcast_mut::<Vec3>().ok_or_else(wrong)? = v,
        TweenValue::Vec4(v) => *field.downcast_mut::<Vec4>().ok_or_else(wrong)? = v,
        TweenValue::Color(v) => *field.downcast_mut::<Color>().ok_or_else(wrong)? = v,
        TweenValue::Rotation(v) => *field.downcast_mut::<Quat>().ok_or_else(wrong)? = v,
        TweenValue::Angles(v) => *field.downcast_mut::<Quat>().ok_or_else(wrong)? = angles(v),
    }
    Ok(())
}

fn angles(degrees: Vec3) -> Quat {
    Quat::from_euler(EulerRot::XYZ, degrees.x.to_radians(), degrees.y.to_radians(), degrees.z.to_radians())
}

/// Between two values, `t` of the way (colours mix in Oklab, rotations turn the short way).
pub fn mix(a: TweenValue, b: TweenValue, t: f32) -> Result<TweenValue, String> {
    use TweenValue::*;
    Ok(match (a, b) {
        (Float(a), Float(b)) => Float(a + (b - a) * t),
        (Vec2(a), Vec2(b)) => Vec2(a.lerp(b, t)),
        (Vec3(a), Vec3(b)) => Vec3(a.lerp(b, t)),
        (Vec4(a), Vec4(b)) => Vec4(a.lerp(b, t)),
        (Color(a), Color(b)) => Color(bevy::color::Oklaba::from(a).mix(&bevy::color::Oklaba::from(b), t).into()),
        (a @ (Rotation(_) | Angles(_)), b @ (Rotation(_) | Angles(_))) => {
            let q = |v: TweenValue| match v {
                Rotation(q) => q,
                Angles(d) => angles(d),
                _ => Quat::IDENTITY,
            };
            Rotation(q(a).slerp(q(b), t))
        }
        (a, b) => return Err(format!("can't go from {} to {}", kind(&a), kind(&b))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_values() {
        assert_eq!(mix(TweenValue::Float(0.0), TweenValue::Float(10.0), 0.25).unwrap(), TweenValue::Float(2.5));
        let TweenValue::Rotation(q) = mix(TweenValue::Rotation(Quat::IDENTITY), TweenValue::Angles(Vec3::new(0.0, 90.0, 0.0)), 0.5).unwrap() else { panic!() };
        assert!((q.to_euler(EulerRot::YXZ).0.to_degrees() - 45.0).abs() < 1e-3);
        assert!(mix(TweenValue::Float(0.0), TweenValue::Vec2(Vec2::ONE), 0.5).is_err());
    }
}
