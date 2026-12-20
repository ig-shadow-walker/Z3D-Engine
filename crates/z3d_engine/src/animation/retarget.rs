//! Retargeting: a clip made for one skeleton (a Mixamo file, say) played on a model with
//! another. Bones pair up by name (`mixamorig:LeftArm` and `LeftArm` match; `[retarget]
//! bones` pairs the rest), and each bone's turn from its rest pose is carried over in world
//! terms, so bones pointing different ways in the two rigs still move alike. The hips' (the
//! highest paired bone's) movement is scaled to the model's size. Both skeletons' rest poses
//! should be alike (both T-poses, say).

use std::collections::BTreeMap;

use bevy::animation::animation_curves::{AnimatableCurve, AnimatableKeyframeCurve};
use bevy::animation::{AnimationClip, AnimationTargetId, animated_field};
use bevy::gltf::{Gltf, GltfNode};
use bevy::prelude::*;

use super::model::Bone;

/// A source skeleton, from a glTF file's nodes.
pub struct SourceBone {
    pub name: String,
    pub target: AnimationTargetId,
    pub rest: Transform,
    pub parent_rotation: Quat,
    pub depth: usize,
}

pub fn skeleton_of(gltf: &Gltf, nodes: &Assets<GltfNode>) -> Vec<SourceBone> {
    let mut out = Vec::new();
    // Nodes that are some node's child aren't roots.
    let children: std::collections::HashSet<usize> =
        gltf.nodes.iter().filter_map(|h| nodes.get(h)).flat_map(|n| n.children.iter().filter_map(|c| nodes.get(c)).map(|c| c.index)).collect();
    let all: Vec<&GltfNode> = gltf.nodes.iter().filter_map(|h| nodes.get(h)).collect();
    let mut roots: Vec<&GltfNode> = all.iter().copied().filter(|n| n.is_animation_root).collect();
    if roots.is_empty() {
        roots = all.iter().copied().filter(|n| !children.contains(&n.index)).collect();
    }
    for root in roots {
        walk(root, nodes, &mut Vec::new(), Quat::IDENTITY, 0, &mut out);
    }
    out
}

fn walk(node: &GltfNode, nodes: &Assets<GltfNode>, path: &mut Vec<Name>, parent_rotation: Quat, depth: usize, out: &mut Vec<SourceBone>) {
    path.push(Name::new(node.name.clone()));
    out.push(SourceBone { name: node.name.clone(), target: AnimationTargetId::from_names(path.iter()), rest: node.transform, parent_rotation, depth });
    let turn = if is_placing(&node.name) { Quat::IDENTITY } else { node.transform.rotation };
    for child in &node.children {
        if let Some(child) = nodes.get(child) {
            walk(child, nodes, path, parent_rotation * turn, depth + 1, out);
        }
    }
    path.pop();
}

/// Whether a node is the one `z3d zetta import` wraps a model in (`<name> (z3d import)`): it only
/// places the model (sizes, grounds and turns it), so retargeting measures bones from below it.
pub fn is_placing(name: &str) -> bool {
    name.ends_with(" (z3d import)")
}

/// A bone name without its rig's prefix, case or punctuation: `mixamorig:LeftArm` → `leftarm`.
fn plain(name: &str) -> String {
    let name = name.rsplit(':').next().unwrap_or(name);
    let name = name.strip_prefix("mixamorig").unwrap_or(name);
    name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// The clip, for the target skeleton.
pub fn retarget(clip: &AnimationClip, source: &[SourceBone], target: &[Bone], map: &BTreeMap<String, String>) -> Result<AnimationClip, String> {
    let pairs: Vec<(&SourceBone, &Bone)> = target
        .iter()
        .filter_map(|t| {
            let by_map = source.iter().find(|s| map.get(&s.name) == Some(&t.name));
            let by_name = || source.iter().find(|s| !map.contains_key(&s.name) && plain(&s.name) == plain(&t.name));
            by_map.or_else(by_name).map(|s| (s, t))
        })
        .collect();
    if pairs.len() < 2 {
        let theirs: Vec<&str> = source.iter().take(12).map(|s| s.name.as_str()).collect();
        return Err(format!(
            "its bones don't match the model's, so it can't be retargeted: pair them in [retarget] bones (its bones: {}{})",
            theirs.join(", "),
            if source.len() > 12 { ", ..." } else { "" }
        ));
    }
    let duration = clip.duration();
    let steps = ((duration * 60.0).ceil() as usize).max(1);
    let times: Vec<f32> = (0..=steps).map(|i| duration * i as f32 / steps as f32).collect();
    let mut out = AnimationClip::default();

    // The hips: the highest paired bone that moves.
    let hips = pairs
        .iter()
        .filter(|(s, _)| clip.sample_clamped(animated_field!(Transform::translation), s.target, 0.0).is_some())
        .min_by_key(|(s, _)| s.depth)
        .map(|(s, _)| s.target);

    for (s, t) in &pairs {
        let (pa, ra, pb, rb) = (s.parent_rotation, s.rest.rotation, t.parent_rotation, t.rest.rotation);
        if clip.sample_clamped(animated_field!(Transform::rotation), s.target, 0.0).is_some() {
            let samples = times.iter().map(|&time| {
                let qa = clip.sample_clamped(animated_field!(Transform::rotation), s.target, time).unwrap_or(ra);
                // Its turn from rest in world terms, applied to the other bone's rest.
                let turn = pa * qa * ra.inverse() * pa.inverse();
                (time, (pb.inverse() * turn * pb * rb).normalize())
            });
            if let Ok(curve) = AnimatableKeyframeCurve::new(samples) {
                out.add_curve_to_target(t.target, AnimatableCurve::new(animated_field!(Transform::rotation), curve));
            }
        }
        if Some(s.target) == hips {
            let scale = if s.rest.translation.length() > 1e-6 { t.rest.translation.length() / s.rest.translation.length() } else { 1.0 };
            let samples = times.iter().map(|&time| {
                let ta = clip.sample_clamped(animated_field!(Transform::translation), s.target, time).unwrap_or(s.rest.translation);
                (time, t.rest.translation + pb.inverse() * (pa * (ta - s.rest.translation)) * scale)
            });
            if let Ok(curve) = AnimatableKeyframeCurve::new(samples) {
                out.add_curve_to_target(t.target, AnimatableCurve::new(animated_field!(Transform::translation), curve));
            }
        }
    }
    out.set_duration(duration);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_pair_without_prefixes() {
        assert_eq!(plain("mixamorig:LeftArm"), plain("LeftArm"));
        assert_eq!(plain("mixamorigLeft_Arm"), "leftarm");
        assert_ne!(plain("LeftArm"), plain("RightArm"));
    }

    #[test]
    fn turns_carry_over_between_rigs_pointing_differently() {
        // The source's arm bone points along +X at rest; the target's along +Y (its rest
        // turned 90° about Z). Raising the arm 90° about world Z must raise both alike.
        let up = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let src_target = AnimationTargetId::from_name(&Name::new("Arm"));
        let mut clip = AnimationClip::default();
        let curve = AnimatableKeyframeCurve::new([(0.0, Quat::IDENTITY), (1.0, up)]).unwrap();
        clip.add_curve_to_target(src_target, AnimatableCurve::new(animated_field!(Transform::rotation), curve));
        let curve = AnimatableKeyframeCurve::new([(0.0, Quat::IDENTITY), (1.0, Quat::IDENTITY)]).unwrap();
        let other = AnimationTargetId::from_name(&Name::new("Hand"));
        clip.add_curve_to_target(other, AnimatableCurve::new(animated_field!(Transform::rotation), curve));
        let source = vec![
            SourceBone { name: "mixamorig:Arm".into(), target: src_target, rest: Transform::IDENTITY, parent_rotation: Quat::IDENTITY, depth: 1 },
            SourceBone { name: "Hand".into(), target: other, rest: Transform::IDENTITY, parent_rotation: Quat::IDENTITY, depth: 2 },
        ];
        let rest_b = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let dst_target = AnimationTargetId::from_name(&Name::new("arm_b"));
        let target = vec![
            Bone { entity: Entity::PLACEHOLDER, name: "Arm".into(), target: dst_target, rest: Transform::from_rotation(rest_b), parent_rotation: Quat::IDENTITY },
            Bone { entity: Entity::PLACEHOLDER, name: "hand".into(), target: AnimationTargetId::from_name(&Name::new("h")), rest: Transform::IDENTITY, parent_rotation: Quat::IDENTITY },
        ];
        let out = retarget(&clip, &source, &target, &BTreeMap::new()).unwrap();
        let end = out.sample_clamped(animated_field!(Transform::rotation), dst_target, 1.0).unwrap();
        // World direction of the bone: rest_b * Y for the target, up * X for the source.
        let source_dir = up * Vec3::X;
        let target_dir = end * (rest_b.inverse() * Vec3::X).normalize();
        assert!(source_dir.distance(target_dir) < 1e-4, "{source_dir} vs {target_dir}");
    }
}
