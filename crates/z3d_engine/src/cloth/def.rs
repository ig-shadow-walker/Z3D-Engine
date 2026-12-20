//! Cloth files: `assets/cloth/<name>.cloth.toml`.
//!
//! ```toml
//! weight = 0.25          # kilograms a square metre (silk 0.08, cotton 0.2, wool 0.4, leather 0.9)
//! stretch = 0.005        # how much longer a hanging metre of it gets under its own weight (0.005 = half a percent)
//! shear = 0.01           # the same, across its weave (leave out: as stretch)
//! bend = 0.5             # 0 stiff as card ... 1 folds freely
//! keep_folds = false     # true: it springs back to the folds it was modelled with
//! damping = 0.3          # how fast it stops swinging (per second)
//! settle = 2.0           # how fast slow movement dies away, as cloth's own friction does (per second; 0 for never)
//! friction = 0.2         # against what it touches
//! thickness = 0.02       # metres it keeps from what it touches
//! gravity = 1.0          # 0 floats, 1 falls as everything does
//! iterations = 6         # solver passes a step: more stretches less and costs more
//! tether = "along"       # stops it stretching in fast moves: "along" the cloth, "straight", "none"
//! inherit_motion = 0.0   # 0 trails behind its wearer ... 1 is carried along with them
//! solver = "auto"        # what simulates it: "cpu", "gpu" or "auto" (see `Solver`)
//! sleep_distance = 0.0   # metres from the camera past which it isn't simulated (0: always is)
//!
//! [pin]                  # which vertices stay where the animation (or the entity) puts them
//! bones = ["Spine2"]     # those these bones move ...
//! bone_weight = 0.5      # ... by at least this share
//! edge = "top"           # and/or a side of the mesh: top, bottom, left, right, front, back ...
//! amount = 0.05          # ... this share of its size
//! color = "red"          # and/or painted in its vertex colours: 0 held ... 1 free
//! reach = 0.0            # metres free cloth may go from where the animation puts it (0: anywhere)
//! falloff = 0.3          # metres of cloth from held to the full reach
//! drive = 0.0            # how hard painted cloth (colour between 0 and 1) is drawn back to where
//!                        # the animation puts it, per second at half freedom (0: not at all;
//!                        # Jolt's cloth has none, so a cloth with a drive runs on z3d's own)
//! loose = true           # pieces of the mesh with nothing held on them go with the body whole
//!
//! [collide]
//! world = true           # the game's physics bodies
//! body = true            # shapes fitted to its wearer's skeleton, made when it starts
//! backstop = 0.0         # metres it may go behind where the animation puts it (0: off)
//! self = false           # true: it keeps off itself (see `CollideDef::itself` for what that costs)
//! self_distance = 0.05   # metres its vertices then keep from each other (leave out: its triangles' average side)
//!
//! [[collider]]           # a shape of your own (`z3d cloth colliders` writes the fitted ones here)
//! bone = "Hips"          # the bone it follows (leave out: the cloth's own entity)
//! shape = "capsule"      # sphere, capsule or box
//! radius = 0.14
//! length = 0.3           # a capsule's, between the centres of its round ends (along its Y)
//! size = [0.3, 0.2, 0.1] # a box's
//! offset = [0, 0, 0]     # from the bone, in metres
//! rotation = [0, 0, 0]   # degrees around X, Y and Z
//!
//! [wind]
//! drag = 1.0             # how hard air pushes it (the wind, and its own moving through air)
//! lift = 0.3             # how much it rides the air sideways (flags flutter with more)
//! ```

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use serde::Deserialize;

/// A loaded `.cloth.toml`.
#[derive(Asset, TypePath, Debug, Clone)]
pub struct ClothFile {
    pub def: ClothDef,
}

/// What simulates a cloth.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default, Reflect)]
#[serde(rename_all = "lowercase")]
pub enum Solver {
    /// `gpu` for a cloth of 3,000 vertices or more that gives nothing up by it (its file has
    /// `[collide] world = false`, or the game's physics engine isn't Jolt), and for one of
    /// 1,000 or more that keeps off itself (`[collide] self`); `cpu` for the rest.
    #[default]
    Auto,
    /// In a game on Jolt, Jolt's own cloth: it meets the game's physics bodies and pushes
    /// the ones that move. In other games, and for a cloth that keeps off itself (Jolt's
    /// can't), z3d's solver (the one `gpu` runs) on the CPU. Its cost grows with the cloth:
    /// about 0.05 ms a step for 300 vertices, 2 ms for 10,000.
    Cpu,
    /// z3d's solver on the graphics card: a step costs about the same for 300 vertices as
    /// for 10,000 (0.2 ms). It meets only its own shapes (those fitted to its wearer and its
    /// `[[collider]]`s, 64 at most), pushes nothing, and is drawn a frame or two behind its
    /// simulation. Where there's no graphics card that can compute, and in runs without a
    /// window (playtests, shots), the same solver runs on the CPU, with the same limits.
    Gpu,
}

/// What stops a cloth stretching in fast moves: each free vertex stays within its rest
/// distance of the nearest held one.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tether {
    /// The distance along the cloth.
    #[default]
    Along,
    /// The straight-line distance.
    Straight,
    None,
}

/// Everything a cloth file says.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ClothDef {
    pub weight: f32,
    pub stretch: f32,
    pub shear: Option<f32>,
    pub bend: f32,
    pub keep_folds: bool,
    pub damping: f32,
    pub settle: f32,
    pub friction: f32,
    pub thickness: f32,
    pub gravity: f32,
    pub iterations: u32,
    pub tether: Tether,
    pub inherit_motion: f32,
    pub solver: Solver,
    /// Metres from the nearest camera past which the cloth isn't simulated: it follows its
    /// animation as the rest of its model does and costs nothing but that, and starts again
    /// at rest on its animation when a camera comes within nine tenths of this. 0: always
    /// simulated. Whether a cloth is asleep is in its `ClothStatus`.
    pub sleep_distance: f32,
    pub pin: PinDef,
    pub collide: CollideDef,
    #[serde(rename = "collider")]
    pub colliders: Vec<ColliderDef>,
    pub wind: WindDef,
}

impl Default for ClothDef {
    fn default() -> Self {
        ClothDef {
            weight: 0.25,
            stretch: 0.005,
            shear: None,
            bend: 0.5,
            keep_folds: false,
            damping: 0.3,
            settle: 2.0,
            friction: 0.2,
            thickness: 0.02,
            gravity: 1.0,
            iterations: 6,
            tether: Tether::Along,
            inherit_motion: 0.0,
            sleep_distance: 0.0,
            solver: Solver::Auto,
            pin: PinDef::default(),
            collide: CollideDef::default(),
            colliders: Vec::new(),
            wind: WindDef::default(),
        }
    }
}

/// Which vertices are held.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct PinDef {
    pub bones: Vec<String>,
    pub bone_weight: f32,
    pub edge: Option<Edge>,
    pub amount: f32,
    pub color: Option<Channel>,
    pub reach: f32,
    pub falloff: f32,
    pub drive: f32,
    pub loose: bool,
}

impl Default for PinDef {
    fn default() -> Self {
        PinDef { bones: Vec::new(), bone_weight: 0.5, edge: None, amount: 0.05, color: None, reach: 0.0, falloff: 0.3, drive: 0.0, loose: true }
    }
}

/// A side of the mesh, in its own space (at rest).
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    #[serde(rename = "top", alias = "+y")]
    Top,
    #[serde(rename = "bottom", alias = "-y")]
    Bottom,
    #[serde(rename = "left", alias = "-x")]
    Left,
    #[serde(rename = "right", alias = "+x")]
    Right,
    #[serde(rename = "front", alias = "+z")]
    Front,
    #[serde(rename = "back", alias = "-z")]
    Back,
}

impl Edge {
    /// The axis it's on (0 X, 1 Y, 2 Z) and whether it's that axis' high end.
    pub fn axis(self) -> (usize, bool) {
        match self {
            Edge::Top => (1, true),
            Edge::Bottom => (1, false),
            Edge::Left => (0, false),
            Edge::Right => (0, true),
            Edge::Front => (2, true),
            Edge::Back => (2, false),
        }
    }
}

/// A channel of the mesh's vertex colours.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Red,
    Green,
    Blue,
    Alpha,
}

impl Channel {
    pub fn index(self) -> usize {
        self as usize
    }
}

/// What a cloth collides with.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CollideDef {
    pub world: bool,
    pub body: bool,
    pub backstop: f32,
    /// The cloth keeps off itself: its folds and layers lie on each other and don't pass
    /// through. Only z3d's solver does this, so such a cloth runs on it in every game: in a
    /// game on Jolt it then doesn't meet the game's physics bodies, only its own shapes.
    /// A step costs about two and a half times as much on the CPU (1,000 vertices: 0.5 ms
    /// instead of 0.2) and one and a half times on the graphics card (0.27 ms instead of
    /// 0.18). Vertices nearer each other than `self_distance` in the mesh itself never push
    /// each other, and each vertex goes by the 24 others nearest it at most.
    #[serde(rename = "self")]
    pub itself: bool,
    /// Metres its vertices keep from each other when it keeps off itself. Left out, its
    /// triangles' average side: the least that stops a vertex slipping between its
    /// neighbours. Less lets layers lie closer, and through each other sooner; the cloth
    /// lies this thick on itself either way.
    pub self_distance: Option<f32>,
}

impl Default for CollideDef {
    fn default() -> Self {
        CollideDef { world: true, body: true, backstop: 0.0, itself: false, self_distance: None }
    }
}

/// The shape of a cloth collider.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColliderShape {
    Sphere,
    #[default]
    Capsule,
    Box,
}

/// A shape only this cloth collides with, following a bone.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ColliderDef {
    pub bone: Option<String>,
    pub shape: ColliderShape,
    pub radius: f32,
    pub length: f32,
    pub size: [f32; 3],
    pub offset: [f32; 3],
    pub rotation: [f32; 3],
}

impl Default for ColliderDef {
    fn default() -> Self {
        ColliderDef { bone: None, shape: ColliderShape::Capsule, radius: 0.1, length: 0.2, size: [0.2; 3], offset: [0.0; 3], rotation: [0.0; 3] }
    }
}

impl ColliderDef {
    /// As lines of a cloth file.
    pub fn to_toml(&self) -> String {
        let n = |v: f32| {
            let rounded = (v * 1000.0).round() / 1000.0;
            if rounded == 0.0 { "0".to_string() } else { format!("{rounded}") }
        };
        let list = |v: [f32; 3]| format!("[{}, {}, {}]", n(v[0]), n(v[1]), n(v[2]));
        let mut out = String::from("[[collider]]\n");
        if let Some(bone) = &self.bone {
            out += &format!("bone = {}\n", toml::Value::String(bone.clone()));
        }
        match self.shape {
            ColliderShape::Sphere => out += &format!("shape = \"sphere\"\nradius = {}\n", n(self.radius)),
            ColliderShape::Capsule => out += &format!("shape = \"capsule\"\nradius = {}\nlength = {}\n", n(self.radius), n(self.length)),
            ColliderShape::Box => out += &format!("shape = \"box\"\nsize = {}\n", list(self.size)),
        }
        out += &format!("offset = {}\n", list(self.offset));
        if self.rotation != [0.0; 3] {
            out += &format!("rotation = {}\n", list(self.rotation));
        }
        out
    }
}

/// How air moves a cloth.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WindDef {
    pub drag: f32,
    pub lift: f32,
}

impl Default for WindDef {
    fn default() -> Self {
        WindDef { drag: 1.0, lift: 0.3 }
    }
}

impl ClothDef {
    /// Reads a cloth file's text, checking every value.
    pub fn parse(text: &str) -> Result<ClothDef, String> {
        let def: ClothDef = toml::from_str(text).map_err(|e| e.message().to_string())?;
        def.check()?;
        Ok(def)
    }

    fn check(&self) -> Result<(), String> {
        let within = |name: &str, value: f32, low: f32, high: f32| {
            if value.is_finite() && value >= low && value <= high { Ok(()) } else { Err(format!("{name} = {value}: it goes from {low} to {high}")) }
        };
        within("weight", self.weight, 0.01, 50.0)?;
        within("stretch", self.stretch, 0.0, 1.0)?;
        if let Some(shear) = self.shear {
            within("shear", shear, 0.0, 1.0)?;
        }
        within("bend", self.bend, 0.0, 1.0)?;
        within("damping", self.damping, 0.0, 20.0)?;
        within("settle", self.settle, 0.0, 20.0)?;
        within("friction", self.friction, 0.0, 2.0)?;
        within("thickness", self.thickness, 0.0, 0.5)?;
        within("gravity", self.gravity, -5.0, 5.0)?;
        within("inherit_motion", self.inherit_motion, 0.0, 1.0)?;
        within("sleep_distance", self.sleep_distance, 0.0, 1.0e6)?;
        if !(1..=64).contains(&self.iterations) {
            return Err(format!("iterations = {}: it goes from 1 to 64", self.iterations));
        }
        within("[pin] bone_weight", self.pin.bone_weight, 0.01, 1.0)?;
        within("[pin] amount", self.pin.amount, 0.0, 1.0)?;
        within("[pin] reach", self.pin.reach, 0.0, 100.0)?;
        within("[pin] falloff", self.pin.falloff, 0.0, 100.0)?;
        within("[pin] drive", self.pin.drive, 0.0, 1000.0)?;
        within("[collide] backstop", self.collide.backstop, 0.0, 10.0)?;
        if let Some(distance) = self.collide.self_distance {
            within("[collide] self_distance", distance, 0.001, 10.0)?;
        }
        within("[wind] drag", self.wind.drag, 0.0, 20.0)?;
        within("[wind] lift", self.wind.lift, 0.0, 20.0)?;
        for (i, collider) in self.colliders.iter().enumerate() {
            let at = format!("[[collider]] {}", i + 1);
            match collider.shape {
                ColliderShape::Sphere => within(&format!("{at}: radius"), collider.radius, 0.001, 100.0)?,
                ColliderShape::Capsule => {
                    within(&format!("{at}: radius"), collider.radius, 0.001, 100.0)?;
                    within(&format!("{at}: length"), collider.length, 0.0, 100.0)?;
                }
                ColliderShape::Box => {
                    for v in collider.size {
                        within(&format!("{at}: size"), v, 0.001, 100.0)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether anything in `[pin]` holds vertices.
    pub fn pins_something(&self) -> bool {
        !self.pin.bones.is_empty() || self.pin.edge.is_some() || self.pin.color.is_some()
    }
}

/// Loads `.cloth.toml` files.
#[derive(Default, TypePath)]
pub struct ClothFileLoader;

impl AssetLoader for ClothFileLoader {
    type Asset = ClothFile;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), context: &mut LoadContext<'_>) -> Result<ClothFile, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = String::from_utf8(bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
        let path = context.path().to_string();
        let def = ClothDef::parse(&text).map_err(|e| std::io::Error::other(format!("{path}: {e}")))?;
        Ok(ClothFile { def })
    }

    fn extensions(&self) -> &[&str] {
        &["cloth.toml"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_file_is_a_plain_cloth() {
        assert_eq!(ClothDef::parse("").unwrap(), ClothDef::default());
    }

    #[test]
    fn a_full_file_reads() {
        let def = ClothDef::parse(
            r#"
            weight = 0.4
            stretch = 0.05
            bend = 0.8
            tether = "straight"
            solver = "cpu"
            [pin]
            bones = ["Spine2", "Neck"]
            edge = "top"
            color = "red"
            reach = 0.5
            [collide]
            world = false
            backstop = 0.05
            [[collider]]
            bone = "Hips"
            shape = "sphere"
            radius = 0.2
            [[collider]]
            shape = "box"
            size = [1, 2, 3]
            [wind]
            lift = 0.6
            "#,
        )
        .unwrap();
        assert_eq!(def.tether, Tether::Straight);
        assert_eq!(def.solver, Solver::Cpu);
        assert_eq!(def.pin.edge, Some(Edge::Top));
        assert_eq!(def.pin.color, Some(Channel::Red));
        assert_eq!(def.colliders.len(), 2);
        assert_eq!(def.colliders[0].shape, ColliderShape::Sphere);
        assert!(!def.collide.world);
        assert_eq!(def.wind.lift, 0.6);
    }

    #[test]
    fn mistakes_are_named() {
        assert!(ClothDef::parse("wieght = 1").unwrap_err().contains("wieght"));
        assert!(ClothDef::parse("weight = 0").unwrap_err().contains("weight"));
        assert!(ClothDef::parse("iterations = 0").unwrap_err().contains("iterations"));
        assert!(ClothDef::parse("[collide]\nbackstop = -1").unwrap_err().contains("backstop"));
        assert!(ClothDef::parse("[collide]\nself_distance = 0").unwrap_err().contains("self_distance"));
        let own = ClothDef::parse("[collide]\nself = true\nself_distance = 0.03").unwrap();
        assert_eq!((own.collide.itself, own.collide.self_distance), (true, Some(0.03)));
        assert!(!ClothDef::default().collide.itself);
        assert!(ClothDef::parse("[pin]\nedge = \"up\"").is_err());
    }

    #[test]
    fn a_collider_writes_back_as_it_reads() {
        let collider = ColliderDef { bone: Some("Left Arm".into()), radius: 0.0712, length: 0.25, offset: [0.0, 0.1234, -0.5], rotation: [0.0, 0.0, 90.0], ..default() };
        let text = collider.to_toml();
        let def = ClothDef::parse(&text).unwrap();
        assert_eq!(def.colliders[0].bone.as_deref(), Some("Left Arm"));
        assert_eq!(def.colliders[0].radius, 0.071);
        assert_eq!(def.colliders[0].offset, [0.0, 0.123, -0.5]);
        assert_eq!(def.colliders[0].rotation, [0.0, 0.0, 90.0]);
    }
}
