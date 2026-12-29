//! Models' skeletal animation: the model's clips (and other files', retargeted when their
//! skeleton differs) in one Bevy animation graph, with a node per layer, shown as the state
//! machine says; and root motion.

use std::collections::{HashMap, HashSet};

use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex, AnimationNodeType};
use bevy::animation::{AnimatedBy, AnimationClip, AnimationPlayer, AnimationTargetId, RepeatAnimation, animated_field};
use bevy::asset::LoadState;
use bevy::gltf::{Gltf, GltfAssetLabel, GltfNode};
use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use bevy::world_serialization::{WorldAssetRoot, WorldInstance, WorldInstanceSpawner};

use super::def::{AnimDef, LayerMode, RootApply};
use super::machine::{ClipTiming, LayerPose};
use super::retarget;
use super::{AnimatorRun, AnimatorStatus, Rig, RootMotion};

pub struct ModelRig {
    pub player: Entity,
    pub graph: Handle<AnimationGraph>,
    /// Each layer's clip nodes.
    clip_nodes: Vec<HashMap<String, AnimationNodeIndex>>,
    /// Each layer above the base: its node, and the node under it its weight is taken from.
    layer_nodes: Vec<Option<(AnimationNodeIndex, Option<AnimationNodeIndex>)>>,
    weights: Vec<f32>,
    pub clips: HashMap<String, Handle<AnimationClip>>,
    /// The model's bones by name (for `z3d anim`).
    #[cfg_attr(not(feature = "agent"), allow(dead_code))]
    pub bones: HashMap<String, Entity>,
    root: Option<RootBone>,
}

struct RootBone {
    entity: Entity,
    target: AnimationTargetId,
    rest: Vec3,
    apply: RootApply,
}

type Prepared = Option<(Rig, HashMap<String, ClipTiming>, Vec<String>)>;

pub fn prepare(world: &mut World, entity: Entity, def: &AnimDef) -> Result<Prepared, String> {
    let model = def.model.clone().unwrap_or_default();
    let assets = world.resource::<AssetServer>().clone();
    // The model's look, unless the entity (or one under it) has it already.
    if !has_below::<WorldAssetRoot>(world, entity) {
        let scene = assets.load(GltfAssetLabel::Scene(0).from_asset(model.clone()));
        world.entity_mut(entity).insert(WorldAssetRoot(scene));
    }
    // Its file and the others' clips: asked for once. Asking again for a file that failed starts
    // over, and its error would never be seen.
    let mut run = world.get_mut::<AnimatorRun>(entity).unwrap();
    if run.loading.is_empty() {
        run.loading = std::iter::once(&model).chain(&def.clip_files).map(|f| assets.load::<Gltf>(f.clone()).untyped()).collect();
    }
    let mut files = run.loading.iter().map(|h| h.clone().typed::<Gltf>());
    let gltf = files.next().unwrap();
    let extra: Vec<(String, Handle<Gltf>)> = def.clip_files.iter().cloned().zip(files).collect();
    for (file, handle) in std::iter::once((&model, &gltf)).chain(extra.iter().map(|(f, h)| (f, h))) {
        if let Some(LoadState::Failed(error)) = assets.get_load_state(handle) {
            return Err(format!("{file} didn't load: {error}"));
        }
        if !assets.is_loaded_with_dependencies(handle) {
            return Ok(None);
        }
    }
    let gltfs = world.resource::<Assets<Gltf>>();
    if gltfs.get(&gltf).is_some_and(|g| g.animations.is_empty()) && extra.is_empty() {
        return Err(format!("{model} has no animations"));
    }
    // The model's animation player, once its scene has spawned.
    let Some(player) = player_of(world, entity) else { return Ok(None) };

    // Its bones, at rest.
    let mut bones = Vec::new();
    collect_bones(world, player, Quat::IDENTITY, &mut bones);
    let bone_names: HashMap<String, Entity> = bones.iter().map(|b| (b.name.clone(), b.entity)).collect();
    let targets: HashSet<AnimationTargetId> = bones.iter().map(|b| b.target).collect();

    // The clips: the model's own, then other files' (retargeted when their bones differ).
    let gltfs = world.resource::<Assets<Gltf>>();
    let mut clips: HashMap<String, Handle<AnimationClip>> = HashMap::new();
    if let Some(g) = gltfs.get(&gltf) {
        for (name, handle) in &g.named_animations {
            clips.insert(name.to_string(), handle.clone());
        }
    }
    let mut to_add: Vec<(String, AnimationClip)> = Vec::new();
    let mut found: Vec<(Vec<String>, Handle<AnimationClip>)> = Vec::new();
    for (file, handle) in &extra {
        let Some(g) = gltfs.get(handle) else { continue };
        let stem = std::path::Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or(file).trim_end_matches(".glb").to_string();
        let source = retarget::skeleton_of(g, world.resource::<Assets<GltfNode>>());
        for (name, clip_handle) in &g.named_animations {
            let Some(clip) = world.resource::<Assets<AnimationClip>>().get(clip_handle) else { continue };
            let mut names = vec![format!("{stem}/{name}")];
            if g.named_animations.len() == 1 {
                names.push(stem.clone());
            }
            names.push(name.to_string());
            let theirs: Vec<&AnimationTargetId> = clip.curves().keys().collect();
            let shared = theirs.iter().filter(|t| targets.contains(t)).count();
            if shared * 2 >= theirs.len().max(1) {
                found.push((names, clip_handle.clone()));
            } else {
                let new = retarget::retarget(clip, &source, &bones, &def.bone_map).map_err(|e| format!("{file} ({name}): {e}"))?;
                to_add.push((names.join("\u{1}"), new));
            }
        }
    }
    let mut clip_assets = world.resource_mut::<Assets<AnimationClip>>();
    for (names, clip) in to_add {
        let handle = clip_assets.add(clip);
        found.push((names.split('\u{1}').map(String::from).collect(), handle));
    }
    for (names, handle) in found {
        for name in names {
            clips.entry(name).or_insert_with(|| handle.clone());
        }
    }

    // Timings.
    let clip_assets = world.resource::<Assets<AnimationClip>>();
    let mut timings = HashMap::new();
    for (name, handle) in &clips {
        if let Some(clip) = clip_assets.get(handle) {
            let options = def.clip(name);
            timings.insert(name.clone(), ClipTiming { duration: clip.duration(), speed: options.speed, events: options.events.clone() });
        }
    }
    let names: Vec<String> = clips.keys().cloned().collect();
    for clip in def.used_clips() {
        if !clips.contains_key(clip) {
            return Ok(Some((Rig::None, timings, names)));
        }
    }

    // The graph: the base layer, override layers each over what's under it, additive
    // layers added on top. A layer for some bones masks out the rest.
    let mut graph = AnimationGraph::new();
    let additive: Vec<usize> = (1..def.layers.len()).filter(|l| def.layers[*l].mode == LayerMode::Additive).collect();
    let overrides: Vec<usize> = (1..def.layers.len()).filter(|l| def.layers[*l].mode == LayerMode::Override).collect();
    let chain_parent = if additive.is_empty() {
        graph.root
    } else {
        graph.get_mut(graph.root).unwrap().node_type = AnimationNodeType::Add;
        graph.add_blend(1.0, graph.root)
    };
    let mut layer_nodes: Vec<Option<(AnimationNodeIndex, Option<AnimationNodeIndex>)>> = vec![None; def.layers.len()];
    let mut masks = vec![0u64; def.layers.len()];
    for (l, layer) in def.layers.iter().enumerate().skip(1) {
        let Some(bone) = &layer.bones else { continue };
        if l >= 64 {
            return Err("an animation file has at most 63 layers".into());
        }
        let root = *bone_names.get(bone).ok_or_else(|| {
            let mut all: Vec<&str> = bone_names.keys().map(String::as_str).collect();
            all.sort();
            format!("layer {}: the model has no bone `{bone}` (bones: {})", layer.name, all.join(", "))
        })?;
        let inside: HashSet<Entity> = below(world, root).into_iter().collect();
        for b in &bones {
            if !inside.contains(&b.entity) {
                graph.add_target_to_mask_group(b.target, l as u32);
            }
        }
        masks[l] = 1u64 << l;
    }
    let mut parent = chain_parent;
    let mut base = None;
    for (i, &l) in overrides.iter().enumerate().rev() {
        let node = graph.add_blend_with_mask(masks[l], 0.0, parent);
        let under = graph.add_blend(1.0, parent);
        layer_nodes[l] = Some((node, Some(under)));
        parent = under;
        if i == 0 {
            base = Some(under);
        }
    }
    let base = base.unwrap_or_else(|| graph.add_blend(1.0, chain_parent));
    for &l in &additive {
        let node = graph.add_blend_with_mask(masks[l], 0.0, graph.root);
        layer_nodes[l] = Some((node, None));
    }
    let mut clip_nodes = Vec::new();
    for (l, layer) in def.layers.iter().enumerate() {
        let node = if l == 0 { base } else { layer_nodes[l].unwrap().0 };
        let mut nodes = HashMap::new();
        let mut used: Vec<&str> = layer.states.iter().flat_map(|s| s.motion.clips()).collect();
        used.sort();
        used.dedup();
        for clip in used {
            nodes.insert(clip.to_string(), graph.add_clip(clips[clip].clone(), 1.0, node));
        }
        clip_nodes.push(nodes);
    }
    let graph = world.resource_mut::<Assets<AnimationGraph>>().add(graph);
    let mut player_entity = world.entity_mut(player);
    player_entity.insert(AnimationGraphHandle(graph.clone()));
    let mut animation_player = player_entity.get_mut::<AnimationPlayer>().unwrap();
    animation_player.stop_all();
    for node in clip_nodes.iter().flat_map(|n| n.values()) {
        animation_player.play(*node).set_weight(0.0).set_repeat(RepeatAnimation::Forever).pause();
    }

    let root = match &def.root_motion {
        Some(rm) => {
            let bone = bones.iter().find(|b| b.name == rm.bone).ok_or_else(|| format!("[root_motion]: the model has no bone `{}`", rm.bone))?;
            Some(RootBone { entity: bone.entity, target: bone.target, rest: bone.rest.translation, apply: rm.apply })
        }
        None => None,
    };
    let rig = ModelRig { player, graph, clip_nodes, layer_nodes, weights: vec![-1.0; def.layers.len()], clips, bones: bone_names, root };
    Ok(Some((Rig::Model(rig), timings, names)))
}

/// Clips changed on disk while the game runs (by `z3d animate`, say) show at once: animators that
/// use the file set up again, from where they are.
pub fn changed_clips(events: Option<Res<Messages<AssetEvent<Gltf>>>>, mut cursor: Local<MessageCursor<AssetEvent<Gltf>>>, mut animators: Query<(&mut AnimatorRun, &mut AnimatorStatus)>) {
    let Some(events) = events else { return };
    for event in cursor.read(&events) {
        let (id, new) = match event {
            AssetEvent::Modified { id } => (*id, false),
            AssetEvent::Added { id } => (*id, true),
            _ => continue,
        };
        for (mut run, mut status) in &mut animators {
            // A file that's just loaded only matters to an animator that had given up on it.
            if run.loading.iter().any(|h| h.id() == id.untyped()) && (!new || status.error.is_some()) {
                run.again();
                status.error = None;
            }
        }
    }
}

/// Stops a model's animations (its animator changed or went).
pub fn stop(commands: &mut Commands, rig: &ModelRig) {
    if let Ok(mut player) = commands.get_entity(rig.player) {
        player.remove::<AnimationGraphHandle>();
    }
}

/// Shows a pose: each clip's weight and time, each layer's weight.
pub fn show(rig: &mut ModelRig, pose: &[LayerPose], players: &mut Query<&mut AnimationPlayer>, graphs: &mut Assets<AnimationGraph>) {
    let Ok(mut player) = players.get_mut(rig.player) else { return };
    for (l, nodes) in rig.clip_nodes.iter().enumerate() {
        for (clip, node) in nodes {
            let Some(active) = player.animation_mut(*node) else { continue };
            match pose.get(l).and_then(|p| p.clips.iter().find(|c| &c.clip == clip)) {
                Some(c) => {
                    active.set_weight(c.weight).set_seek_time(c.time);
                }
                None => {
                    active.set_weight(0.0);
                }
            }
        }
    }
    let changed = pose.iter().zip(&rig.weights).any(|(p, w)| (p.weight - w).abs() > 1e-4);
    if changed && let Some(mut graph) = graphs.get_mut(&rig.graph) {
        for (l, p) in pose.iter().enumerate() {
            rig.weights[l] = p.weight;
            if let Some((node, under)) = rig.layer_nodes[l] {
                graph.get_mut(node).unwrap().weight = p.weight;
                if let Some(under) = under {
                    graph.get_mut(under).unwrap().weight = 1.0 - p.weight;
                }
            }
        }
    }
}

/// Root motion: the root bone's movement over the ground, taken out of the animation and
/// given to the entity (or reported).
#[allow(clippy::type_complexity)]
pub fn root_motion(
    time: Res<Time>,
    clips: Res<Assets<AnimationClip>>,
    mut animators: Query<(&AnimatorRun, &mut RootMotion, Option<&mut Transform>, Option<&ChildOf>)>,
    mut bones: Query<(&mut Transform, &ChildOf), Without<AnimatorRun>>,
    globals: Query<&GlobalTransform>,
) {
    for (run, mut motion, transform, parent) in &mut animators {
        let Rig::Model(rig) = &run.rig else { continue };
        let Some(root) = &rig.root else { continue };
        let Some(pose) = run.last.first() else { continue };
        let Ok((mut bone, bone_parent)) = bones.get_mut(root.entity) else { continue };
        let space = globals.get(bone_parent.parent()).map(|g| g.affine()).unwrap_or_default();
        let at = |clip: &AnimationClip, t: f32| clip.sample_clamped(animated_field!(Transform::translation), root.target, t).unwrap_or(root.rest);
        let mut delta = Vec3::ZERO;
        for c in &pose.clips {
            let Some(clip) = rig.clips.get(&c.clip).and_then(|h| clips.get(h)) else { continue };
            let moved = if c.loops > 0 { at(clip, clip.duration()) - at(clip, c.before) + at(clip, c.time) - at(clip, 0.0) } else { at(clip, c.time) - at(clip, c.before) };
            delta += moved * c.weight;
        }
        // Over the ground only: the animation keeps its ups and downs.
        let mut world_delta = space.transform_vector3(delta);
        world_delta.y = 0.0;
        let mut offset = space.transform_vector3(bone.translation - root.rest);
        offset.y = 0.0;
        bone.translation -= space.inverse().transform_vector3(offset);

        let dt = time.delta_secs();
        motion.delta = world_delta;
        motion.velocity = if dt > 0.0 { world_delta / dt } else { Vec3::ZERO };
        if root.apply == RootApply::Move
            && let Some(mut transform) = transform
        {
            let local = match parent.and_then(|p| globals.get(p.parent()).ok()) {
                Some(g) => g.affine().inverse().transform_vector3(world_delta),
                None => world_delta,
            };
            transform.translation += local;
        }
    }
}

/// A bone of a model, at rest.
pub struct Bone {
    pub entity: Entity,
    pub name: String,
    pub target: AnimationTargetId,
    pub rest: Transform,
    /// Its parent's rotation at rest, from the skeleton's root.
    pub parent_rotation: Quat,
}

/// The animation player of the model under `entity`, once the model has spawned. Bevy gives one
/// only to models that have animations; others get theirs here, with their nodes named the way
/// Bevy names them, so clips from other files play on them.
fn player_of(world: &mut World, entity: Entity) -> Option<Entity> {
    let Some(model) = find_below(world, entity, |e| e.contains::<WorldInstance>()) else {
        return find_below(world, entity, |e| e.contains::<AnimationPlayer>());
    };
    let id = **world.get::<WorldInstance>(model)?;
    let spawner = world.get_resource::<WorldInstanceSpawner>()?;
    if !spawner.instance_is_ready(id) {
        return None;
    }
    let inside: HashSet<Entity> = spawner.iter_instance_entities(id).collect();
    if let Some(player) = below(world, model).into_iter().find(|e| inside.contains(e) && world.get::<AnimationPlayer>(*e).is_some()) {
        return Some(player);
    }
    // The scene, over the file's own nodes.
    let top = world.get::<Children>(model)?.iter().find(|e| inside.contains(e))?;
    let mut todo: Vec<(Entity, Vec<Name>)> = vec![(top, Vec::new())];
    let mut targets = Vec::new();
    while let Some((at, path)) = todo.pop() {
        for child in world.get::<Children>(at).into_iter().flat_map(|c| c.iter()) {
            // What a node draws is under it too, and isn't a node.
            let Some(name) = world.get::<Name>(child).filter(|_| inside.contains(&child) && world.get::<Mesh3d>(child).is_none()) else { continue };
            let path: Vec<Name> = path.iter().chain([name]).cloned().collect();
            targets.push((child, AnimationTargetId::from_names(path.iter())));
            todo.push((child, path));
        }
    }
    for (node, target) in targets {
        world.entity_mut(node).insert((target, AnimatedBy(top)));
    }
    world.entity_mut(top).insert(AnimationPlayer::default());
    Some(top)
}

fn collect_bones(world: &World, entity: Entity, parent_rotation: Quat, out: &mut Vec<Bone>) {
    let rest = world.get::<Transform>(entity).copied().unwrap_or_default();
    if let (Some(target), Some(name)) = (world.get::<AnimationTargetId>(entity), world.get::<Name>(entity)) {
        out.push(Bone { entity, name: name.to_string(), target: *target, rest, parent_rotation });
    }
    // The node `z3d zetta import` wraps a model in only places it (its facing): bones under it
    // are measured from below it, as in the file the clip came from.
    let turn = if world.get::<Name>(entity).is_some_and(|n| retarget::is_placing(n.as_str())) { Quat::IDENTITY } else { rest.rotation };
    if let Some(children) = world.get::<Children>(entity) {
        for child in children.iter().collect::<Vec<_>>() {
            collect_bones(world, child, parent_rotation * turn, out);
        }
    }
}

/// An entity and everything under it.
pub fn below(world: &World, entity: Entity) -> Vec<Entity> {
    let mut out = vec![entity];
    let mut i = 0;
    while i < out.len() {
        if let Some(children) = world.get::<Children>(out[i]) {
            out.extend(children.iter());
        }
        i += 1;
    }
    out
}

fn find_below(world: &World, entity: Entity, test: impl Fn(&EntityRef) -> bool) -> Option<Entity> {
    below(world, entity).into_iter().find(|e| world.get_entity(*e).is_ok_and(|r| test(&r)))
}

fn has_below<C: Component>(world: &World, entity: Entity) -> bool {
    find_below(world, entity, |e| e.contains::<C>()).is_some()
}
