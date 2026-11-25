//! IK, after the animation each frame:
//!
//! - [`LookAt`]: a bone (a head) turns towards a target, as far as `max_angle` from where the
//!   animation points it.
//! - [`Reach`]: an arm or leg bends so its end (a hand, a foot) reaches a target: the end
//!   bone's parent and grandparent turn, the middle joint bending towards `pole`.
//!
//! A target is an entity's name (or scene address), or a point in the world. The bone is
//! found under the entity, or else anywhere in the model the entity is part of (so several
//! can sit on child entities: one per foot).

use std::collections::HashMap;

use bevy::math::Affine3A;
use bevy::prelude::*;

/// Turns a bone to look at something.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct LookAt {
    /// The bone that turns (its name).
    pub bone: String,
    /// What it looks at: an entity's name or scene address. Empty: `point`.
    pub target: String,
    /// A point in the world to look at, when there's no `target`.
    pub point: Vec3,
    /// The bone's own direction that should point at it (rigs differ; Z by default).
    pub axis: Vec3,
    /// 0 (the animation's) to 1 (fully looking).
    pub weight: f32,
    /// How far it turns from the animation's direction, in degrees.
    pub max_angle: f32,
}

impl Default for LookAt {
    fn default() -> Self {
        LookAt { bone: String::new(), target: String::new(), point: Vec3::ZERO, axis: Vec3::Z, weight: 1.0, max_angle: 70.0 }
    }
}

/// Bends a limb so its end reaches something.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Reach {
    /// The end bone: a hand or a foot. Its parent and grandparent bend.
    pub bone: String,
    /// What it reaches: an entity's name or scene address. Empty: `point`.
    pub target: String,
    pub point: Vec3,
    /// The way the middle joint (elbow, knee) bends, in the world. Zero: as the animation bends it.
    pub pole: Vec3,
    /// 0 (the animation's) to 1 (fully reaching).
    pub weight: f32,
}

impl Default for Reach {
    fn default() -> Self {
        Reach { bone: String::new(), target: String::new(), point: Vec3::ZERO, pole: Vec3::ZERO, weight: 1.0 }
    }
}

#[derive(Default)]
pub struct Found {
    bones: HashMap<(Entity, String), Entity>,
    targets: HashMap<String, Entity>,
}

#[allow(clippy::type_complexity)]
pub fn solve(
    mut found: Local<Found>,
    solvers: Query<(Entity, Option<&LookAt>, Option<&Reach>), Or<(With<LookAt>, With<Reach>)>>,
    mut transforms: Query<&mut Transform>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    names: Query<(Entity, &Name)>,
    globals: Query<&GlobalTransform>,
) {
    if solvers.is_empty() {
        return;
    }
    for (entity, look, reach) in &solvers {
        if let Some(reach) = reach
            && reach.weight > 0.0
            && let Some(end) = bone(&mut found, entity, &reach.bone, &parents, &children, &names)
            && let Some(target) = target_point(&mut found, &reach.target, reach.point, &names, &globals)
        {
            two_bone(end, target, reach.pole, reach.weight.min(1.0), &mut transforms, &parents);
        }
        if let Some(look) = look
            && look.weight > 0.0
            && let Some(bone) = bone(&mut found, entity, &look.bone, &parents, &children, &names)
            && let Some(target) = target_point(&mut found, &look.target, look.point, &names, &globals)
        {
            look_at(bone, target, look, &mut transforms, &parents);
        }
    }
}

/// A bone by name, under the entity or else in its model.
fn bone(found: &mut Found, entity: Entity, name: &str, parents: &Query<&ChildOf>, children: &Query<&Children>, names: &Query<(Entity, &Name)>) -> Option<Entity> {
    if name.is_empty() {
        return None;
    }
    let key = (entity, name.to_string());
    if let Some(bone) = found.bones.get(&key)
        && names.get(*bone).is_ok_and(|(_, n)| n.as_str() == name)
    {
        return Some(*bone);
    }
    let search = |from: Entity| children.iter_descendants(from).find(|e| names.get(*e).is_ok_and(|(_, n)| n.as_str() == name));
    let top = parents.iter_ancestors(entity).last().unwrap_or(entity);
    let bone = search(entity).or_else(|| search(top))?;
    found.bones.insert(key, bone);
    Some(bone)
}

fn target_point(found: &mut Found, target: &str, point: Vec3, names: &Query<(Entity, &Name)>, globals: &Query<&GlobalTransform>) -> Option<Vec3> {
    if target.is_empty() {
        return Some(point);
    }
    let name = target.rsplit(['/', '#']).next().unwrap_or(target);
    let cached = found.targets.get(target).copied().filter(|e| names.get(*e).is_ok_and(|(_, n)| n.as_str() == name));
    let entity = match cached {
        Some(e) => e,
        None => {
            let e = names.iter().find(|(_, n)| n.as_str() == name).map(|(e, _)| e)?;
            found.targets.insert(target.to_string(), e);
            e
        }
    };
    globals.get(entity).ok().map(GlobalTransform::translation)
}

/// A bone's place in the world now, from the local transforms (the animation's this frame).
fn global(entity: Entity, transforms: &Query<&mut Transform>, parents: &Query<&ChildOf>) -> Affine3A {
    let mut affine = transforms.get(entity).map(|t| t.compute_affine()).unwrap_or_default();
    for ancestor in parents.iter_ancestors(entity) {
        if let Ok(t) = transforms.get(ancestor) {
            affine = t.compute_affine() * affine;
        }
    }
    affine
}

fn rotation_of(affine: Affine3A) -> Quat {
    affine.to_scale_rotation_translation().1
}

fn parent_rotation(entity: Entity, transforms: &Query<&mut Transform>, parents: &Query<&ChildOf>) -> Quat {
    parents.get(entity).map(|p| rotation_of(global(p.parent(), transforms, parents))).unwrap_or(Quat::IDENTITY)
}

fn look_at(bone: Entity, target: Vec3, look: &LookAt, transforms: &mut Query<&mut Transform>, parents: &Query<&ChildOf>) {
    let (_, rotation, position) = global(bone, transforms, parents).to_scale_rotation_translation();
    let to = target - position;
    if to.length_squared() < 1e-8 || look.axis.length_squared() < 1e-8 {
        return;
    }
    let facing = rotation * look.axis.normalize();
    let mut turn = Quat::from_rotation_arc(facing, to.normalize());
    let (axis, angle) = turn.to_axis_angle();
    let max = look.max_angle.to_radians();
    if angle > max {
        turn = Quat::from_axis_angle(axis, max);
    }
    let turn = Quat::IDENTITY.slerp(turn, look.weight.min(1.0));
    let parent = parent_rotation(bone, transforms, parents);
    if let Ok(mut t) = transforms.get_mut(bone) {
        t.rotation = (parent.inverse() * turn * rotation).normalize();
    }
}

/// Two-bone IK (after Daniel Holden's): turns the upper bone and the middle one so the end
/// lands on the target.
fn two_bone(end: Entity, target: Vec3, pole: Vec3, weight: f32, transforms: &mut Query<&mut Transform>, parents: &Query<&ChildOf>) {
    let Ok(mid) = parents.get(end).map(|p| p.parent()) else { return };
    let Ok(upper) = parents.get(mid).map(|p| p.parent()) else { return };
    let (ga, gb, gc) = (global(upper, transforms, parents), global(mid, transforms, parents), global(end, transforms, parents));
    let (a, b, c) = (Vec3::from(ga.translation), Vec3::from(gb.translation), Vec3::from(gc.translation));
    let (a_gr, b_gr) = (rotation_of(ga), rotation_of(gb));
    let eps = 1e-4;
    let lab = (b - a).length();
    let lcb = (b - c).length();
    if lab < eps || lcb < eps {
        return;
    }
    let lat = (target - a).length().clamp(eps, lab + lcb - eps);
    let angle = |x: Vec3, y: Vec3| x.normalize_or_zero().dot(y.normalize_or_zero()).clamp(-1.0, 1.0).acos();
    let ac_ab_0 = angle(c - a, b - a);
    let ba_bc_0 = angle(a - b, c - b);
    let ac_at_0 = angle(c - a, target - a);
    let ac_ab_1 = ((lcb * lcb - lab * lab - lat * lat) / (-2.0 * lab * lat)).clamp(-1.0, 1.0).acos();
    let ba_bc_1 = ((lat * lat - lab * lab - lcb * lcb) / (-2.0 * lab * lcb)).clamp(-1.0, 1.0).acos();
    let bend = if pole.length_squared() > 1e-8 { pole } else { b - a };
    let mut axis0 = (c - a).cross(bend).normalize_or_zero();
    if axis0 == Vec3::ZERO {
        axis0 = (c - a).any_orthonormal_vector();
    }
    let axis1 = (c - a).cross(target - a).normalize_or_zero();
    let r0 = Quat::from_axis_angle(a_gr.inverse() * axis0, ac_ab_1 - ac_ab_0);
    let r1 = Quat::from_axis_angle(b_gr.inverse() * axis0, ba_bc_1 - ba_bc_0);
    let r2 = if axis1 == Vec3::ZERO { Quat::IDENTITY } else { Quat::from_axis_angle(a_gr.inverse() * axis1, ac_at_0) };
    if let Ok(mut t) = transforms.get_mut(upper) {
        let to = (t.rotation * r0 * r2).normalize();
        t.rotation = t.rotation.slerp(to, weight);
    }
    if let Ok(mut t) = transforms.get_mut(mid) {
        let to = (t.rotation * r1).normalize();
        t.rotation = t.rotation.slerp(to, weight);
    }
}
