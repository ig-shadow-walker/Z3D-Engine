//! The character's skin: which bones carry each point of its surface, and how much of it (its skin
//! weights). Read from the model, changed point by point, and written back into the model's file.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use super::joints::Joints;
use super::pose::Pose;
use super::rig::Rig;
use super::scene::Scene;

/// Less than this is nothing.
const NOTHING: f32 = 1e-4;

/// What carries one point: up to four bones (nodes of the scene) and their shares, which add up to one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub bones: [u16; 4],
    pub shares: [f32; 4],
}

impl Held {
    pub fn iter(self) -> impl Iterator<Item = (usize, f32)> {
        (0..4).filter(move |k| self.shares[*k] > 0.0).map(move |k| (self.bones[k] as usize, self.shares[k]))
    }

    pub fn by(self, bone: usize) -> f32 {
        self.iter().filter(|h| h.0 == bone).map(|h| h.1).sum()
    }

    /// Whether two are the same but for a file's rounding.
    pub fn like(self, other: Held) -> bool {
        self.iter().all(|(b, w)| (other.by(b) - w).abs() < 0.012) && other.iter().all(|(b, w)| (self.by(b) - w).abs() < 0.012)
    }
}

/// Shares of bones being added up.
#[derive(Clone, Debug, Default)]
pub struct Mix(pub Vec<(usize, f32)>);

impl Mix {
    pub fn add(&mut self, bone: usize, share: f32) {
        match self.0.iter_mut().find(|m| m.0 == bone) {
            Some(m) => m.1 += share,
            None => self.0.push((bone, share)),
        }
    }

    pub fn add_all(&mut self, held: Held, times: f32) {
        held.iter().for_each(|(b, w)| self.add(b, w * times));
    }

    pub fn total(&self) -> f32 {
        self.0.iter().map(|m| m.1).sum()
    }

    /// The four largest, made to add up to one. None when there's nothing.
    pub fn settle(mut self) -> Option<Held> {
        self.0.retain(|m| m.1 > NOTHING);
        self.0.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        self.0.truncate(4);
        let total = self.total();
        let mut out = Held::default();
        for (k, (b, w)) in self.0.iter().enumerate() {
            (out.bones[k], out.shares[k]) = (*b as u16, w / total);
        }
        (total > NOTHING).then_some(out)
    }
}

/// A run of points in the file. Primitives that share their points are one block.
struct Block {
    mesh: usize,
    primitives: Vec<usize>,
    skin: usize,
    start: usize,
    count: usize,
}

/// A part of the character by name: a coat, a head.
pub struct Part {
    pub name: String,
    pub mesh: usize,
    pub primitive: usize,
    /// Its first point here, and how many the file has for it.
    pub start: usize,
    pub count: usize,
}

/// The points each point is joined to. Points on the same spot (the two sides of a seam) are joined too.
pub struct Links {
    start: Vec<u32>,
    list: Vec<u32>,
}

impl Links {
    fn new(faces: &[[u32; 3]], twin: &[u32]) -> Links {
        let mut pairs: Vec<u64> = Vec::with_capacity(faces.len() * 6);
        let mut join = |a: u32, b: u32| {
            if a != b {
                pairs.push((a as u64) << 32 | b as u64);
                pairs.push((b as u64) << 32 | a as u64);
            }
        };
        for f in faces {
            join(f[0], f[1]);
            join(f[1], f[2]);
            join(f[2], f[0]);
        }
        twin.iter().enumerate().for_each(|(v, t)| join(v as u32, *t));
        pairs.sort_unstable();
        pairs.dedup();
        let mut start = vec![0u32; twin.len() + 1];
        pairs.iter().for_each(|p| start[(p >> 32) as usize + 1] += 1);
        (0..twin.len()).for_each(|v| start[v + 1] += start[v]);
        Links { start, list: pairs.into_iter().map(|p| p as u32).collect() }
    }

    pub fn of(&self, v: usize) -> &[u32] {
        &self.list[self.start[v] as usize..self.start[v + 1] as usize]
    }
}

pub struct Skin {
    blocks: Vec<Block>,
    pub parts: Vec<Part>,
    /// Each point's part.
    pub part_of: Vec<u16>,
    pub faces: Vec<[u32; 3]>,
    pub links: Links,
    /// The first point on the same spot.
    pub twin: Vec<u32>,
    /// The joined-up piece of surface each point is in, and the points of each.
    pub piece: Vec<u32>,
    pub pieces: Vec<Vec<u32>>,
    /// Where each point is in the scene when the character rests.
    pub rest: Vec<Vec3>,
    pub held: Vec<Held>,
    /// The limb each point is worn round, once it was looked for ([`Skin::worn`]).
    worn: std::sync::OnceLock<Vec<Option<usize>>>,
    /// What the shape says of the limbs, once it was read ([`Skin::shaped`]).
    shaped: std::sync::OnceLock<Option<super::limbs::Shape>>,
    /// The weights the model's file has.
    pub saved: Vec<Held>,
    bound: Vec<Vec3>,
    /// The bones each skin has, and what takes a point from the file to each bone.
    skins: Vec<HashMap<usize, (u16, Mat4)>>,
}

/// One point's weights before and after a change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub point: u32,
    pub was: Held,
    pub now: Held,
}

impl Skin {
    pub fn read(scene: &Scene, rig: &Rig) -> Result<Skin, String> {
        let skins: Vec<HashMap<usize, (u16, Mat4)>> = scene.skins.iter().map(|s| s.joints.iter().zip(&s.inverse).enumerate().map(|(k, (j, i))| (*j, (k as u16, i.as_mat4()))).collect()).collect();
        let mut blocks: Vec<Block> = Vec::new();
        let (mut parts, mut part_of, mut faces, mut bound, mut held): (Vec<Part>, Vec<u16>, Vec<[u32; 3]>, Vec<Vec3>, Vec<Held>) = Default::default();
        let mut met: HashMap<(usize, u64, u64), usize> = HashMap::new();
        let (mut done, mut skinned) = (Vec::new(), false);
        for n in &scene.nodes {
            let (Some(mesh), Some(skin)) = (n.mesh, n.skin.filter(|s| *s < scene.skins.len())) else { continue };
            skinned = true;
            if done.contains(&mesh) {
                continue;
            }
            done.push(mesh);
            let joints = &scene.skins[skin].joints;
            let surfaces = scene.surfaces(mesh);
            let several = surfaces.len() > 1;
            for s in surfaces {
                if s.joints.is_empty() || s.weights.is_empty() || joints.is_empty() {
                    continue;
                }
                let raw = &scene.json["meshes"][mesh]["primitives"][s.primitive];
                let number = |k: &str| raw["attributes"][k].as_u64().unwrap_or(u64::MAX);
                let key = (skin, number("POSITION"), number("WEIGHTS_0"));
                let block = *met.entry(key).or_insert_with(|| {
                    blocks.push(Block { mesh, primitives: vec![], skin, start: bound.len(), count: s.positions.len() });
                    bound.extend(s.positions.iter().map(|p| Vec3::from(*p)));
                    held.extend(s.joints.iter().zip(&s.weights).map(|(j, w)| {
                        let mut mix = Mix::default();
                        (0..4).filter(|k| w[*k] > 0.0).for_each(|k| mix.add(joints.get(j[k] as usize).copied().unwrap_or(joints[0]), w[k]));
                        // A point nothing carries goes with the first bone it names, as the engines have it.
                        mix.settle().unwrap_or(Held { bones: [joints.get(j[0] as usize).copied().unwrap_or(joints[0]) as u16, 0, 0, 0], shares: [1.0, 0.0, 0.0, 0.0] })
                    }));
                    part_of.resize(bound.len(), parts.len() as u16);
                    blocks.len() - 1
                });
                let b = &mut blocks[block];
                b.primitives.push(s.primitive);
                let material = s.material.and_then(|m| scene.json["materials"][m]["name"].as_str()).map_or_else(|| (s.primitive + 1).to_string(), str::to_string);
                let name = if several { format!("{} {material}", n.name) } else { n.name.clone() };
                let name = std::iter::once(name.clone()).chain((2..).map(|k| format!("{name} {k}"))).find(|n| parts.iter().all(|p: &Part| p.name != *n)).unwrap();
                for t in s.indices.chunks_exact(3) {
                    let f = [t[0], t[1], t[2]].map(|i| i + b.start as u32);
                    f.iter().for_each(|v| part_of[*v as usize] = parts.len() as u16);
                    faces.push(f);
                }
                parts.push(Part { name, mesh, primitive: s.primitive, start: b.start, count: b.count });
            }
        }
        if parts.is_empty() {
            return Err(if skinned { "the model's mesh is compressed, so its skin weights can't be read: save it without compression" } else { "the model has no skin: its parts aren't tied to bones, so there are no weights" }.into());
        }
        let mut skin = Skin { blocks, parts, part_of, faces, links: Links { start: vec![], list: vec![] }, twin: vec![], piece: vec![], pieces: vec![], rest: vec![], worn: Default::default(), shaped: Default::default(), saved: held.clone(), held, bound, skins };
        skin.rest = skin.posed(&Pose::rest(rig));
        let (low, high) = skin.rest.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(l, h), p| (l.min(*p), h.max(*p)));
        let step = ((high - low).max_element() * 1e-5).max(1e-9);
        let mut spots: HashMap<[i32; 3], u32> = HashMap::with_capacity(skin.rest.len());
        skin.twin = skin.rest.iter().enumerate().map(|(v, p)| *spots.entry((*p / step).round().to_array().map(|x| x as i32)).or_insert(v as u32)).collect();
        skin.links = Links::new(&skin.faces, &skin.twin);
        skin.piece = vec![u32::MAX; skin.rest.len()];
        for v in 0..skin.rest.len() {
            if skin.piece[v] != u32::MAX {
                continue;
            }
            let own = skin.pieces.len() as u32;
            skin.piece[v] = own;
            let mut points = vec![v as u32];
            let mut at = 0;
            while at < points.len() {
                for n in skin.links.of(points[at] as usize) {
                    if skin.piece[*n as usize] == u32::MAX {
                        skin.piece[*n as usize] = own;
                        points.push(*n);
                    }
                }
                at += 1;
            }
            skin.pieces.push(points);
        }
        Ok(skin)
    }

    /// Where every point is in a pose.
    pub fn posed(&self, pose: &Pose) -> Vec<Vec3> {
        let mut out = Vec::with_capacity(self.bound.len());
        let mut moves = vec![Mat4::IDENTITY; pose.world.len()];
        for b in &self.blocks {
            self.skins[b.skin].iter().for_each(|(n, (_, inverse))| moves[*n] = pose.world[*n].as_mat4() * *inverse);
            out.extend((b.start..b.start + b.count).map(|v| {
                let (h, p) = (&self.held[v], self.bound[v]);
                (0..4).filter(|k| h.shares[*k] > 0.0).fold(Vec3::ZERO, |sum, k| sum + moves[h.bones[k] as usize].transform_point3(p) * h.shares[k])
            }));
        }
        out
    }

    /// The limb each point is worn round, by its uppermost joint: a sleeve's arm, a boot's leg.
    pub fn worn(&self, joints: &Joints) -> &[Option<usize>] {
        self.worn.get_or_init(|| super::refine::wearers(self, joints))
    }

    /// Which limb each point is part of, and the weights that gives, read off the shape alone.
    pub fn shaped(&self, joints: &Joints) -> Option<&super::limbs::Shape> {
        self.shaped.get_or_init(|| super::limbs::read(self, joints)).as_ref()
    }

    /// The middle of some points in a pose.
    pub fn middle(&self, pose: &Pose, points: &[u32]) -> Vec3 {
        let at = self.posed(pose);
        points.iter().map(|v| at[*v as usize]).sum::<Vec3>() / points.len().max(1) as f32
    }

    fn block(&self, v: usize) -> &Block {
        &self.blocks[self.blocks.partition_point(|b| b.start + b.count <= v)]
    }

    /// Whether a bone can carry a point: it's in the skeleton that point's part is on.
    pub fn may(&self, v: usize, bone: usize) -> bool {
        self.skins[self.block(v).skin].contains_key(&bone)
    }

    /// Every bone that can carry something.
    pub fn bones(&self) -> Vec<usize> {
        let mut all: Vec<usize> = self.blocks.iter().flat_map(|b| self.skins[b.skin].keys().copied()).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Puts new weights on a point, from bones that can carry it. False when none of them can.
    pub fn set(&mut self, v: usize, mut mix: Mix) -> bool {
        let known = &self.skins[self.block(v).skin];
        mix.0.retain(|m| known.contains_key(&m.0));
        mix.settle().map(|h| self.held[v] = h).is_some()
    }

    pub fn part(&self, name: &str) -> Result<usize, String> {
        let want = super::names::plain(name);
        self.parts.iter().position(|p| p.name == name).or_else(|| self.parts.iter().position(|p| super::names::plain(&p.name) == want)).ok_or_else(|| {
            format!("no part is called \"{name}\": there is {}", self.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "))
        })
    }

    /// The points a list of bones carries more than nothing of, or all of a part's.
    pub fn points_of(&self, part: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.part_of.len()).filter(move |v| self.part_of[*v] as usize == part)
    }

    /// What differs from the model's file.
    pub fn changes(&self) -> Vec<Change> {
        self.held.iter().zip(&self.saved).enumerate().filter(|(_, (now, was))| now != was).map(|(v, (now, was))| Change { point: v as u32, was: *was, now: *now }).collect()
    }

    /// Puts changed points into the model.
    pub fn write(&self, scene: &mut Scene, changes: &[Change]) -> Result<(), String> {
        for b in &self.blocks {
            let own: Vec<(usize, [u16; 4], [f32; 4])> = changes
                .iter()
                .filter(|c| (b.start..b.start + b.count).contains(&(c.point as usize)))
                .map(|c| {
                    let mut joints = [0; 4];
                    c.now.iter().enumerate().for_each(|(k, (n, _))| joints[k] = self.skins[b.skin][&n].0);
                    (c.point as usize - b.start, joints, c.now.shares)
                })
                .collect();
            if !own.is_empty() {
                scene.set_weights(b.mesh, &b.primitives, &own)?;
            }
        }
        Ok(())
    }

    /// Says one state of the weights apart from another.
    pub fn mark(&self) -> String {
        mark(self.held.iter().flat_map(|h| h.iter().flat_map(|(b, w)| [b as u32, (w * 200.0).round() as u32])))
    }

    /// The same for the surface itself: another model, or the same one made again.
    pub fn shape(&self) -> String {
        mark(self.bound.iter().flat_map(|p| p.to_array().map(f32::to_bits)))
    }
}

fn mark(numbers: impl Iterator<Item = u32>) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    numbers.for_each(|n| h = (h ^ n as u64).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}")
}

/// Points in a tree, to find the nearest of them.
pub struct Near<'a> {
    points: &'a [Vec3],
    order: Vec<u32>,
}

impl<'a> Near<'a> {
    pub fn new(points: &'a [Vec3], some: impl Iterator<Item = usize>) -> Near<'a> {
        fn sort(points: &[Vec3], run: &mut [u32], axis: usize) {
            if run.len() > 1 {
                let mid = run.len() / 2;
                run.select_nth_unstable_by(mid, |a, b| points[*a as usize][axis].total_cmp(&points[*b as usize][axis]));
                let (low, high) = run.split_at_mut(mid);
                sort(points, low, (axis + 1) % 3);
                sort(points, &mut high[1..], (axis + 1) % 3);
            }
        }
        let mut order: Vec<u32> = some.map(|v| v as u32).collect();
        sort(points, &mut order, 0);
        Near { points, order }
    }

    /// The `most` nearest within `reach`: (how far, point), nearest first.
    pub fn find(&self, to: Vec3, most: usize, reach: f32) -> Vec<(f32, usize)> {
        fn look(points: &[Vec3], run: &[u32], axis: usize, to: Vec3, most: usize, reach: f32, out: &mut Vec<(f32, usize)>) {
            if run.is_empty() {
                return;
            }
            let mid = run.len() / 2;
            let v = run[mid] as usize;
            let d = points[v].distance(to);
            let limit = |out: &Vec<(f32, usize)>| if out.len() == most { out[most - 1].0 } else { reach };
            if d <= limit(out) {
                out.insert(out.partition_point(|o| o.0 <= d), (d, v));
                out.truncate(most);
            }
            let off = to[axis] - points[v][axis];
            let (own, other) = if off < 0.0 { (&run[..mid], &run[mid + 1..]) } else { (&run[mid + 1..], &run[..mid]) };
            look(points, own, (axis + 1) % 3, to, most, reach, out);
            if off.abs() <= limit(out) {
                look(points, other, (axis + 1) % 3, to, most, reach, out);
            }
        }
        let mut out = Vec::with_capacity(most + 1);
        look(self.points, &self.order, 0, to, most, reach, &mut out);
        out
    }
}
