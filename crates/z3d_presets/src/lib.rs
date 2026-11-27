//! Z3D's render presets, on two separate axes that never mix:
//!
//! - The **look**, one per game (and switchable while it runs): how it's drawn. Four are built
//!   in ([`Look`]: pixel, hd2d, toon, realistic), and a game can have its own, as files in
//!   `assets/looks/` (see [`looks`]): render settings, image effects ([`effects`]) and surface
//!   lighting, with their own shaders ([`shader`]). Raytracing is a setting apart from the look
//!   (`raytracing = true`); 3D looks with standard lighting draw it (see [`Look::raytraces`]).
//! - The **budget**, one per platform: [`Level::Mobile`], [`Level::Handheld`],
//!   [`Level::Desktop`] and [`Level::High`]. It's a ceiling: while the game runs, it picks the
//!   level within it that holds its frame rate.
//!
//! Every quality setting has a name (see [`SETTINGS`]), and presets are only starting values.
//! The settings in effect come from these layers, each on top of the one before:
//!
//! 1. the look's values (over its base look's, see [`looks`]),
//! 2. the look's values for the level the game runs at,
//! 3. the game's own, for every level (`[render]` in `z3d.toml`),
//! 4. the game's own for that level (`[render.mobile]` and so on),
//! 5. changes made while the game runs (by its code, an agent, or a player's graphics menu).
//!
//! ```toml
//! [render]
//! look = "realistic"               # a built-in look, or one in assets/looks/
//! budgets = { windows = "high" }   # default: phones "mobile", computers "desktop"
//! bloom = 0                        # changed for every level
//!
//! [render.mobile]
//! shadows.map_size = 2048          # changed for the mobile level only
//! ```
//!
//! Settings the game fixed itself (layers 3 to 5) are never changed by the runtime
//! adjustment; [`Resolved::source`] says where each value came from.
//!
//! Quality and frame rate, three ways (see [`FrameRate`]):
//!
//! ```toml
//! [render]
//! # Adaptive (the default): the best quality that holds the screen's refresh rate.
//! target_fps = "display"
//!
//! # Fixed quality, as fast as the device can:
//! level = "high"
//! target_fps = "max"
//!
//! # Fixed quality, capped:
//! level = "high"
//! target_fps = 144
//! vsync = false
//! ```

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer};

pub mod effects;
pub mod looks;
pub mod shader;

pub use effects::{EffectSetup, Shading, Stage};
pub use looks::{LookDef, Looks};

// ---------------------------------------------------------------------------------------
// Looks, levels, platforms

/// The built-in looks (a game's own are files: see [`looks`]).
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Pixel art: a low resolution scaled up by whole pixels, nearest-pixel textures.
    Pixel,
    /// Smooth 2D: linear textures and anti-aliasing.
    Hd2d,
    /// Cel-shaded 3D: lighting in bands, outlines.
    Toon,
    /// Physically based 3D: shadows, ambient occlusion, bloom, temporal anti-aliasing; with
    /// `raytracing = true`, real-time ray-traced lighting where the GPU can.
    #[default]
    Realistic,
}

impl Look {
    pub const ALL: [Look; 4] = [Look::Pixel, Look::Hd2d, Look::Toon, Look::Realistic];

    pub fn key(self) -> &'static str {
        match self {
            Look::Pixel => "pixel",
            Look::Hd2d => "hd2d",
            Look::Toon => "toon",
            Look::Realistic => "realistic",
        }
    }

    pub fn parse(text: &str) -> Option<Look> {
        Look::ALL.into_iter().find(|l| l.key() == text)
    }

    /// Whether the look is 2D (a game made with it has 2D cameras).
    pub fn is_2d(self) -> bool {
        matches!(self, Look::Pixel | Look::Hd2d)
    }

    /// Whether the look draws raytraced lighting when `raytracing = true`. Raytracing is a
    /// setting of its own, allowed with every look; the 2D looks have no 3D lighting to
    /// raytrace, and the toon look shades in its own bands, so they draw without it (the
    /// game warns once). A game's own look draws it when it's 3D with standard lighting
    /// ([`RenderConfig::look_raytraces`]).
    pub fn raytraces(self) -> bool {
        self == Look::Realistic
    }
}

/// A quality level, from the cheapest. A platform's budget is the highest level its games
/// use.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Mobile,
    Handheld,
    Desktop,
    High,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Mobile, Level::Handheld, Level::Desktop, Level::High];

    pub fn key(self) -> &'static str {
        match self {
            Level::Mobile => "mobile",
            Level::Handheld => "handheld",
            Level::Desktop => "desktop",
            Level::High => "high",
        }
    }

    pub fn parse(text: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.key() == text)
    }

    /// The level below, if any.
    pub fn lower(self) -> Option<Level> {
        Level::ALL.into_iter().rev().find(|l| *l < self)
    }

    /// The level above, if any.
    pub fn higher(self) -> Option<Level> {
        Level::ALL.into_iter().find(|l| *l > self)
    }
}

/// The platforms games export to.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Macos,
    Windows,
    Linux,
    Ios,
    Android,
}

impl Platform {
    pub const ALL: [Platform; 5] = [Platform::Macos, Platform::Windows, Platform::Linux, Platform::Ios, Platform::Android];

    pub fn key(self) -> &'static str {
        match self {
            Platform::Macos => "macos",
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Ios => "ios",
            Platform::Android => "android",
        }
    }

    /// The platform this program was built for.
    pub fn current() -> Platform {
        if cfg!(target_os = "ios") {
            Platform::Ios
        } else if cfg!(target_os = "android") {
            Platform::Android
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else {
            Platform::Macos
        }
    }

    /// Its budget unless the game says otherwise: phones mobile, computers desktop.
    pub fn default_budget(self) -> Level {
        match self {
            Platform::Ios | Platform::Android => Level::Mobile,
            _ => Level::Desktop,
        }
    }
}

// ---------------------------------------------------------------------------------------
// The settings

/// Every render setting, as the layers resolve them. Their names in `z3d.toml` are the field
/// names (`shadows.map_size` for a nested one); [`SETTINGS`] describes each.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RenderSettings {
    pub anti_aliasing: AntiAliasing,
    pub tonemapping: Tonemapping,
    pub hdr: bool,
    pub bloom: f32,
    pub ambient_occlusion: Quality,
    pub shadows: Shadows,
    pub render_scale: RenderScale,
    pub target_fps: FrameRate,
    pub vsync: bool,
    pub raytracing: bool,
    pub canvas: Canvas,
    pub textures: Textures,
    /// How meshes are lit: "standard", "toon", "unlit" or a .wgsl file (see [`effects::shading`]).
    pub shading: String,
    /// A surface shader file's values (`params.<name>` in it).
    pub surface: toml::Table,
    /// The image effects, in the order they run (see [`effects::effects`]).
    pub effects: Vec<String>,
    /// Each effect's values, by its name in `effects`.
    pub effect: BTreeMap<String, toml::Table>,
    pub pixel: Pixel,
    pub toon: Toon,
    pub particles: Particles,
    pub light_2d: Light2d,
}

/// What the game's cameras draw into (`canvas`).
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Canvas {
    /// The screen, at `render_scale` of its resolution.
    Screen,
    /// A small picture, `pixel.width` × `pixel.height`, scaled up by whole pixels (pixel art).
    Pixel,
}

/// How textures are sampled (`textures`).
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Textures {
    /// Blended between texels.
    Smooth,
    /// Nearest texel: every texel a sharp square (pixel art).
    Sharp,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AntiAliasing {
    None,
    Fxaa,
    Smaa,
    Taa,
    Msaa2,
    Msaa4,
    Msaa8,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Tonemapping {
    None,
    Agx,
    TonyMcMapface,
    Aces,
    Reinhard,
    KhronosNeutral,
    BlenderFilmic,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Off,
    Low,
    Medium,
    High,
    Ultra,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Shadows {
    pub enabled: bool,
    pub map_size: u32,
    pub cascades: u32,
    pub distance: f32,
    pub filtering: ShadowFiltering,
    pub contact: bool,
    /// The most point and spot lights casting shadows at once; the nearest to the camera
    /// keep theirs.
    pub max_lights: u32,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShadowFiltering {
    Hard,
    Soft,
    Temporal,
}

/// The frame rate a game aims for (`target_fps`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRate {
    /// The screen's refresh rate (60, 120, 144, ...): the runtime adjustment keeps quality
    /// as high as holds it. Written `"display"`.
    Display,
    /// As fast as the device can: no waiting for the screen, and quality stays as set (the
    /// runtime adjustment has nothing to keep to). Written `"max"`. Phones still show no more
    /// frames than their screen's refresh rate.
    Max,
    /// This many frames a second, at most: the runtime adjustment keeps to it, and the game
    /// waits out the rest of each frame. Above the screen's refresh rate only with
    /// `vsync = false`.
    Fps(u32),
}

impl FrameRate {
    /// As written in `z3d.toml`.
    pub fn key(self) -> String {
        match self {
            FrameRate::Display => "display".into(),
            FrameRate::Max => "max".into(),
            FrameRate::Fps(fps) => fps.to_string(),
        }
    }
}

impl<'de> Deserialize<'de> for FrameRate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u32),
            Text(String),
        }
        match Written::deserialize(deserializer)? {
            Written::Number(fps) => Ok(FrameRate::Fps(fps)),
            Written::Text(text) if text == "display" => Ok(FrameRate::Display),
            Written::Text(text) if text == "max" => Ok(FrameRate::Max),
            Written::Text(text) => Err(serde::de::Error::custom(format!(
                "target_fps = \"{text}\" isn't a frame rate: it's a number, \"display\" (the screen's refresh rate) or \"max\" (as fast as the device can)"
            ))),
        }
    }
}

/// The share of the screen's resolution the 3D scene is drawn at: from `min` to `max`, the
/// runtime adjustment moves it between them (a single number fixes it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderScale {
    pub min: f32,
    pub max: f32,
}

impl<'de> Deserialize<'de> for RenderScale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Fixed(f32),
            Range {
                min: f32,
                max: f32,
            },
        }
        Ok(match Written::deserialize(deserializer)? {
            Written::Fixed(scale) => RenderScale { min: scale, max: scale },
            Written::Range { min, max } => RenderScale { min, max },
        })
    }
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pixel {
    pub width: u32,
    pub height: u32,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Toon {
    pub bands: u32,
}

/// 2D lighting: the light map's detail and how many lights it takes.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Light2d {
    /// The light map's share of the picture's resolution (0.125 to 1).
    pub resolution: f32,
    /// The most lights at once (the brightest near the camera are kept; up to 64).
    pub max_lights: u32,
}

/// How many particles can be alive at once, across every effect: past it, effects emit fewer.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Particles {
    /// Simulated on the CPU (the default kind).
    pub cpu: u32,
    /// Computed on the GPU (effects with `gpu = true`).
    pub gpu: u32,
}

/// Every setting's name, and what it does.
pub const SETTINGS: [(&str, &str); 29] = [
    ("anti_aliasing", "Smoothing of jagged edges: none, fxaa, smaa, taa (temporal), msaa2, msaa4 or msaa8."),
    ("tonemapping", "How bright light is fitted to the screen: none, agx, tony_mc_mapface, aces, reinhard, khronos_neutral or blender_filmic."),
    ("hdr", "Drawing in high dynamic range (needed for bloom)."),
    ("bloom", "Glow around bright light: its strength, 0 for none."),
    ("ambient_occlusion", "Soft shadow in corners and creases: off, low, medium, high or ultra."),
    ("shadows.enabled", "Whether lights cast shadows."),
    ("shadows.map_size", "The detail of shadows, in pixels per side of each shadow map (256 to 8192, a power of two)."),
    ("shadows.cascades", "How many steps of shadow detail the sun's shadows use from near to far (1 to 4)."),
    ("shadows.distance", "How far from the camera the sun's shadows reach, in length units."),
    ("shadows.filtering", "Shadow edges: hard, soft or temporal."),
    ("shadows.contact", "Fine shadows where objects meet."),
    ("shadows.max_lights", "The most point and spot lights casting shadows at once; the nearest to the camera keep theirs, the others still light the scene. Each point light's shadows cost about as much as six spot lights' (on an M4 Pro, about 0.7 ms of each frame on the CPU)."),
    ("render_scale", "The share of the screen's resolution the 3D scene is drawn at: a number, or { min, max } for the runtime adjustment to move between."),
    ("target_fps", "The frame rate: \"display\" (the screen's, quality adapting to hold it), \"max\" (as fast as the device can, quality as set) or a number (a cap, quality adapting to hold it)."),
    ("vsync", "Waiting for the screen between frames (no tearing; caps the frame rate at the screen's)."),
    ("raytracing", "Real-time ray-traced lighting, at the desktop and high levels. Any look may set it; 3D looks with standard lighting (shading = \"standard\", such as realistic) draw it. Where the look or the GPU can't, the game warns once and draws without it."),
    ("canvas", "What the cameras draw into: \"screen\" (at render_scale of its resolution) or \"pixel\" (pixel.width × pixel.height, scaled up by whole pixels)."),
    ("textures", "Texture sampling: \"smooth\" (blended) or \"sharp\" (nearest texel, for pixel art)."),
    ("shading", "How meshes are lit: \"standard\" (physically based), \"toon\" (bands), \"unlit\", or a .wgsl surface shader in assets/ (its values in surface.<name>)."),
    ("effects", "The image effects, in the order they run: built-in ones (outline, color_grade, vignette, film_grain, chromatic_aberration, posterize, palette, pixelate, crt, sharpen) or your own; each one's values are effect.<name>.<value>."),
    ("effect", "Each image effect's values, as effect.<name>.<value> (and kind, shader, stage, enabled); `z3d look effects` lists the built-in ones'."),
    ("pixel.width", "Pixel art (canvas = \"pixel\"): the game's own width in pixels, scaled up by whole pixels."),
    ("pixel.height", "Pixel art (canvas = \"pixel\"): the game's own height in pixels."),
    ("toon.bands", "Toon shading: how many bands of light and shade (2 to 8)."),
    ("surface", "A surface shader file's values (shading = \"<file>.wgsl\"), as surface.<name>."),
    ("particles.cpu", "The most particles simulated on the CPU at once, across every effect; past it, effects emit fewer."),
    ("particles.gpu", "The most particles computed on the GPU at once (effects with gpu = true)."),
    ("light_2d.resolution", "2D lighting: the light map's share of the picture's resolution (0.125 to 1); lower is softer and cheaper."),
    ("light_2d.max_lights", "2D lighting: the most lights at once (up to 64); the brightest near the camera are kept."),
];

// ---------------------------------------------------------------------------------------
// The presets

/// The settings every look starts from.
const BASE: &str = r#"
anti_aliasing = "taa"
tonemapping = "agx"
hdr = true
bloom = 0.15
ambient_occlusion = "high"
render_scale = { min = 0.7, max = 1.0 }
target_fps = "display"
vsync = true
raytracing = false
canvas = "screen"
textures = "smooth"
shading = "standard"
surface = {}
effects = []
effect = {}
pixel = { width = 320, height = 180 }
toon = { bands = 3 }
particles = { cpu = 100000, gpu = 2000000 }
light_2d = { resolution = 0.5, max_lights = 48 }

[shadows]
enabled = true
map_size = 2048
cascades = 4
distance = 150.0
filtering = "soft"
contact = false
max_lights = 4
"#;

/// Every look's values for each level, under the look's own: what a level can afford whatever
/// the look (particles, 2D lights, shadowed lights; phones keep to 60 frames a second, which
/// saves battery and heat, unless the game asks for the screen's own rate).
fn base_level_table(level: Level) -> &'static str {
    match level {
        Level::Mobile => {
            "particles = { cpu = 20000, gpu = 300000 }\nlight_2d = { resolution = 0.25, max_lights = 16 }\nshadows = { max_lights = 1 }\ntarget_fps = 60\n"
        }
        Level::Handheld => "particles = { cpu = 40000, gpu = 800000 }\nlight_2d = { resolution = 0.35, max_lights = 32 }\nshadows = { max_lights = 2 }\n",
        Level::Desktop => "",
        Level::High => "particles = { cpu = 200000, gpu = 5000000 }\nlight_2d = { resolution = 1.0, max_lights = 64 }\nshadows = { max_lights = 8 }\n",
    }
}

// ---------------------------------------------------------------------------------------
// Layers

/// Where a setting's value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Look,
    Level,
    Game,
    GameAtLevel,
    Runtime,
}

impl Source {
    /// Whether the game fixed it itself (the runtime adjustment leaves those alone).
    pub fn is_fixed(self) -> bool {
        matches!(self, Source::Game | Source::GameAtLevel | Source::Runtime)
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Source::Look => "the look",
            Source::Level => "the level",
            Source::Game => "z3d.toml",
            Source::GameAtLevel => "z3d.toml, for this level",
            Source::Runtime => "changed while running",
        })
    }
}

/// A game's render settings from `z3d.toml`: its look, budgets and its own values.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderConfig {
    /// The look's name: a built-in look, or a file in `assets/looks/`.
    pub look: String,
    pub budgets: BTreeMap<Platform, Level>,
    /// The level the game always runs at (`level = "high"`), no higher than the budget; `None`
    /// lets the runtime adjustment pick.
    pub level: Option<Level>,
    /// `3d = false`: the game is 2D, and 3D drawing (lit 3D materials, 3D lights, glTF
    /// models) isn't built into it, which makes it smaller. 3D is in unless the game says so.
    pub without_3d: bool,
    game: toml::Table,
    per_level: BTreeMap<Level, toml::Table>,
    /// The look and the looks it builds on, the first base first. Empty while a game's own
    /// look file hasn't been read yet (the settings are then the base ones).
    chain: Vec<LookDef>,
}

impl Default for RenderConfig {
    fn default() -> Self {
        RenderConfig::new(Look::Realistic)
    }
}

/// The settings in effect, and where each came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub settings: RenderSettings,
    pub sources: BTreeMap<String, Source>,
    /// The settings as written in `z3d.toml`, merged.
    pub values: toml::Table,
    /// The image effects that run, in order.
    pub effects: Vec<EffectSetup>,
    /// How meshes are lit.
    pub shading: Shading,
}

impl Resolved {
    pub fn source(&self, path: &str) -> Option<Source> {
        self.sources.get(path).copied()
    }

    /// A setting's value, as written in `z3d.toml` (`shadows.map_size` → `2048`).
    pub fn value(&self, path: &str) -> Option<&toml::Value> {
        let mut parts = path.split('.');
        let mut value = self.values.get(parts.next()?)?;
        for part in parts {
            value = value.as_table()?.get(part)?;
        }
        Some(value)
    }

    /// Whether the game fixed this setting (or a part of it) itself.
    pub fn is_fixed(&self, path: &str) -> bool {
        self.sources.iter().any(|(p, s)| (p == path || p.starts_with(&format!("{path}."))) && s.is_fixed())
    }
}

fn parse_table(text: &str) -> toml::Table {
    toml::from_str(text).expect("z3d's own presets are valid TOML")
}

/// Puts `over` on top of `base`, noting the source of every value it sets.
fn merge(base: &mut toml::Table, over: &toml::Table, source: Source, prefix: &str, sources: &mut BTreeMap<String, Source>) {
    for (key, value) in over {
        let path = if prefix.is_empty() { key.clone() } else { format!("{prefix}.{key}") };
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(inner)), toml::Value::Table(more)) => merge(inner, more, source, &path, sources),
            _ => {
                note(&path, value, source, sources);
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

fn note(path: &str, value: &toml::Value, source: Source, sources: &mut BTreeMap<String, Source>) {
    sources.retain(|p, _| p != path && !p.starts_with(&format!("{path}.")));
    match value {
        toml::Value::Table(table) => {
            for (key, inner) in table {
                note(&format!("{path}.{key}"), inner, source, sources);
            }
        }
        _ => {
            sources.insert(path.to_string(), source);
        }
    }
}

impl RenderConfig {
    /// A built-in look with no settings of the game's own.
    pub fn new(look: Look) -> Self {
        RenderConfig {
            look: look.key().to_string(),
            budgets: BTreeMap::new(),
            level: None,
            without_3d: false,
            game: toml::Table::new(),
            per_level: BTreeMap::new(),
            chain: Looks::presets().chain(look.key()).expect("built-in looks build on built-in ones"),
        }
    }

    /// Reads `z3d.toml`'s `[render]` table, with the looks the game has, checking every
    /// level's settings.
    pub fn from_table(table: &toml::Table, looks: &Looks) -> Result<Self, String> {
        let mut config = RenderConfig::read(table)?;
        config.use_looks(looks)?;
        Ok(config)
    }

    /// Reads `z3d.toml`'s `[render]` table. A built-in look is checked at every level at once;
    /// a game's own look once its file is read ([`RenderConfig::use_looks`]).
    pub fn read(table: &toml::Table) -> Result<Self, String> {
        let mut config = RenderConfig { chain: Vec::new(), ..RenderConfig::default() };
        for (key, value) in table {
            match key.as_str() {
                "look" => {
                    let text = value.as_str().ok_or("[render] look is a name, such as \"realistic\"")?;
                    looks::check_key(text).map_err(|e| format!("[render] look: {e}"))?;
                    config.look = text.to_string();
                }
                "budgets" => {
                    let budgets = value.as_table().ok_or("[render] budgets is a table, such as { windows = \"high\" }")?;
                    for (platform, level) in budgets {
                        let platform = Platform::ALL.into_iter().find(|p| p.key() == platform).ok_or_else(|| {
                            format!("[render] budgets: `{platform}` isn't a platform; they're {}", Platform::ALL.map(Platform::key).join(", "))
                        })?;
                        let level = level.as_str().and_then(Level::parse).ok_or_else(|| {
                            format!("[render] budgets: {} is a level: {}", platform.key(), Level::ALL.map(Level::key).join(", "))
                        })?;
                        config.budgets.insert(platform, level);
                    }
                }
                "level" => {
                    let text = value.as_str().ok_or("[render] level is a name, such as \"high\"")?;
                    config.level = match text {
                        "auto" => None,
                        _ => Some(Level::parse(text).ok_or_else(|| {
                            format!("[render] level = \"{text}\" isn't a level; the levels are {}, or \"auto\"", Level::ALL.map(Level::key).join(", "))
                        })?),
                    };
                }
                "3d" => {
                    config.without_3d = !value.as_bool().ok_or("[render] 3d is true or false")?;
                }
                key if Level::parse(key).is_some() => {
                    let level = Level::parse(key).expect("checked");
                    let values = value.as_table().ok_or_else(|| format!("[render.{key}] is a table of settings"))?;
                    config.per_level.insert(level, values.clone());
                }
                _ => {
                    config.game.insert(key.clone(), value.clone());
                }
            }
        }
        if Look::parse(&config.look).is_some() {
            config.use_looks(&Looks::presets())?;
        }
        Ok(config)
    }

    /// Finds the look (and the looks it builds on) among `looks`, and checks the settings at
    /// every level with it.
    pub fn use_looks(&mut self, looks: &Looks) -> Result<(), String> {
        let chain = looks.chain(&self.look).map_err(|e| format!("[render] look = \"{}\": {e}", self.look))?;
        let mut checked = self.clone();
        checked.chain = chain;
        if checked.without_3d && checked.dimensions() == 3 {
            return Err(format!(
                "[render] 3d = false leaves out 3D drawing, which the {} look needs; 2D games use a 2D look (\"pixel\", \"hd2d\", or one with dimensions = 2)",
                self.look
            ));
        }
        for level in Level::ALL {
            checked.resolve(level, &toml::Table::new()).map_err(|e| format!("[render] with the {} look, at the {} level: {e}", self.look, level.key()))?;
        }
        *self = checked;
        Ok(())
    }

    /// Switches to another look (from `looks`), keeping the game's own settings. Nothing
    /// changes when the settings don't work with it.
    pub fn switch_look(&mut self, key: &str, looks: &Looks) -> Result<(), String> {
        let mut switched = self.clone();
        switched.look = key.to_string();
        switched.use_looks(looks)?;
        *self = switched;
        Ok(())
    }

    /// Whether the look's file has been read (always, for a built-in look).
    pub fn has_look(&self) -> bool {
        !self.chain.is_empty()
    }

    /// The look and the looks it builds on, the first base first.
    pub fn look_chain(&self) -> &[LookDef] {
        &self.chain
    }

    /// The look: its own file's definition, once read.
    pub fn look_def(&self) -> Option<&LookDef> {
        self.chain.last()
    }

    /// 2 for a 2D look, else 3.
    pub fn dimensions(&self) -> u8 {
        self.chain.iter().rev().find_map(|l| l.dimensions).unwrap_or(3)
    }

    /// Whether the game raytraces at any level: `raytracing = true` in `[render]`, one of its
    /// level tables or the look's file, with a look that draws it ([`Look::raytraces`]). z3d builds
    /// raytracing into the game only then (the engine's `raytraced` feature); where the GPU
    /// can't raytrace, the game draws without it.
    pub fn raytracing(&self) -> bool {
        Level::ALL.into_iter().any(|level| self.resolve(level, &toml::Table::new()).is_ok_and(|r| r.settings.raytracing))
    }

    /// Whether `z3d.toml` (or the look's file) turns raytracing on anywhere, whatever the
    /// look: when the look doesn't draw it, the game says so once.
    pub fn raytracing_asked(&self) -> bool {
        let on = |table: &toml::Table| table.get("raytracing").and_then(toml::Value::as_bool) == Some(true);
        on(&self.game) || self.per_level.values().any(on) || self.chain.iter().any(|l| on(&l.values) || l.per_level.values().any(on))
    }

    /// Whether the look draws raytraced lighting when it's on: a 3D look with standard
    /// lighting (built-in: realistic).
    pub fn look_raytraces(&self) -> bool {
        self.dimensions() == 3 && self.resolve(Level::High, &toml::Table::new()).is_ok_and(|r| r.settings.shading == "standard")
    }

    /// The budget for a platform: the game's, or the platform's default.
    pub fn budget(&self, platform: Platform) -> Level {
        self.budgets.get(&platform).copied().unwrap_or(platform.default_budget())
    }

    /// The settings at `level`, with changes made while running on top.
    pub fn resolve(&self, level: Level, runtime: &toml::Table) -> Result<Resolved, String> {
        let mut sources = BTreeMap::new();
        let mut table = toml::Table::new();
        merge(&mut table, &parse_table(BASE), Source::Look, "", &mut sources);
        merge(&mut table, &parse_table(base_level_table(level)), Source::Level, "", &mut sources);
        for look in &self.chain {
            merge(&mut table, &look.values, Source::Look, "", &mut sources);
            if let Some(values) = look.per_level.get(&level) {
                merge(&mut table, values, Source::Level, "", &mut sources);
            }
        }
        merge(&mut table, &self.game, Source::Game, "", &mut sources);
        // Raytracing is too much for phones and handhelds: `raytracing = true` in [render] is
        // for the desktop and high levels. A game that wants it on a handheld too says so in
        // [render.handheld].
        if level <= Level::Handheld && table.get("raytracing").and_then(toml::Value::as_bool) == Some(true) {
            merge(&mut table, &parse_table("raytracing = false\n"), Source::Level, "", &mut sources);
        }
        if let Some(values) = self.per_level.get(&level) {
            merge(&mut table, values, Source::GameAtLevel, "", &mut sources);
        }
        merge(&mut table, runtime, Source::Runtime, "", &mut sources);
        // Raytracing is set apart from the look, but only 3D looks with standard lighting draw
        // it: on the others it's off, and the settings say the look turned it off (the game
        // warns once).
        let draws = self.dimensions() == 3 && table.get("shading").and_then(toml::Value::as_str) == Some("standard");
        if !draws && table.get("raytracing").and_then(toml::Value::as_bool) == Some(true) {
            merge(&mut table, &parse_table("raytracing = false\n"), Source::Look, "", &mut sources);
        }
        let settings: RenderSettings = toml::Value::Table(table.clone()).try_into().map_err(|e: toml::de::Error| clean(e.message()))?;
        check(&settings)?;
        let effects = effects::effects(&settings)?;
        let shading = effects::shading(&settings)?;
        Ok(Resolved { settings, sources, values: table, effects, shading })
    }
}

fn clean(message: &str) -> String {
    message.trim().replace("unknown field", "there's no setting").to_string()
}

fn check(s: &RenderSettings) -> Result<(), String> {
    let sh = &s.shadows;
    if !(256..=8192).contains(&sh.map_size) || !sh.map_size.is_power_of_two() {
        return Err(format!("shadows.map_size is {}; it's a power of two from 256 to 8192", sh.map_size));
    }
    if !(1..=4).contains(&sh.cascades) {
        return Err(format!("shadows.cascades is {}; it's from 1 to 4", sh.cascades));
    }
    if sh.distance <= 0.0 {
        return Err("shadows.distance must be more than 0".into());
    }
    let r = s.render_scale;
    if !(0.25..=1.0).contains(&r.min) || !(0.25..=1.0).contains(&r.max) || r.min > r.max {
        return Err(format!("render_scale is from {} to {}; it's between 0.25 and 1.0, min no more than max", r.min, r.max));
    }
    if let FrameRate::Fps(fps) = s.target_fps
        && !(15..=1000).contains(&fps)
    {
        return Err(format!("target_fps is {fps}; it's from 15 to 1000, \"display\" or \"max\""));
    }
    if s.bloom < 0.0 {
        return Err("bloom is 0 or more".into());
    }
    if s.pixel.width == 0 || s.pixel.height == 0 {
        return Err("pixel.width and pixel.height are more than 0".into());
    }
    if !(0.125..=1.0).contains(&s.light_2d.resolution) {
        return Err(format!("light_2d.resolution is {}; it's from 0.125 to 1", s.light_2d.resolution));
    }
    if s.light_2d.max_lights > 64 {
        return Err(format!("light_2d.max_lights is {}; it's at most 64", s.light_2d.max_lights));
    }
    if !(2..=8).contains(&s.toon.bands) {
        return Err(format!("toon.bands is {}; it's from 2 to 8", s.toon.bands));
    }
    Ok(())
}

/// A value written as in `z3d.toml` (`2048`, `"taa"`, `{ min = 0.5, max = 1.0 }`); a bare
/// word is taken as text, so `taa` works too.
pub fn parse_value(text: &str) -> toml::Value {
    toml::from_str::<toml::Table>(&format!("value = {text}"))
        .ok()
        .and_then(|mut t| t.remove("value"))
        .unwrap_or_else(|| toml::Value::String(text.to_string()))
}

/// Sets `path` (such as `shadows.map_size`) in a table of changes.
pub fn set_path(table: &mut toml::Table, path: &str, value: toml::Value) {
    let mut parts: Vec<&str> = path.split('.').collect();
    let last = parts.pop().unwrap_or(path);
    let mut current = table;
    for part in parts {
        let entry = current.entry(part.to_string()).or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if !entry.is_table() {
            *entry = toml::Value::Table(toml::Table::new());
        }
        current = entry.as_table_mut().expect("made a table");
    }
    current.insert(last.to_string(), value);
}

/// Removes `path` from a table of changes (back to the presets' value). Returns whether it was
/// there.
pub fn remove_path(table: &mut toml::Table, path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('.').collect();
    let last = parts.pop().unwrap_or(path);
    let mut current = table;
    for part in parts {
        match current.get_mut(part).and_then(toml::Value::as_table_mut) {
            Some(inner) => current = inner,
            None => return false,
        }
    }
    current.remove(last).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Result<RenderConfig, String> {
        let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        RenderConfig::from_table(table.get("render").and_then(toml::Value::as_table).unwrap_or(&toml::Table::new()), &Looks::presets())
    }

    #[test]
    fn every_look_resolves_at_every_level() {
        for look in Look::ALL {
            for level in Level::ALL {
                RenderConfig::new(look).resolve(level, &toml::Table::new()).unwrap_or_else(|e| panic!("{look:?} at {level:?}: {e}"));
            }
        }
    }

    #[test]
    fn frame_rates_and_a_pinned_level() {
        let read = |text: &str| RenderConfig::from_table(&text.parse().unwrap(), &Looks::presets());
        let at = |config: &RenderConfig, level| config.resolve(level, &toml::Table::new()).unwrap().settings.target_fps;
        let adaptive = read("look = \"realistic\"").unwrap();
        assert_eq!(adaptive.level, None);
        assert_eq!(at(&adaptive, Level::Desktop), FrameRate::Display, "computers follow the screen");
        assert_eq!(at(&adaptive, Level::Mobile), FrameRate::Fps(60), "phones keep to 60");

        let fastest = read("level = \"high\"\ntarget_fps = \"max\"").unwrap();
        assert_eq!((fastest.level, at(&fastest, Level::Mobile)), (Some(Level::High), FrameRate::Max), "the game's choice wins on phones too");
        assert_eq!(at(&read("target_fps = 144").unwrap(), Level::High), FrameRate::Fps(144));

        assert!(read("target_fps = \"fast\"").unwrap_err().contains("isn't a frame rate"));
        assert!(read("target_fps = 5").unwrap_err().contains("from 15 to 1000"));
        assert!(read("level = \"ultra\"").unwrap_err().contains("isn't a level"));
        assert_eq!(read("level = \"auto\"").unwrap().level, None);
    }

    #[test]
    fn raytracing_is_one_setting_for_desktop_and_high() {
        // Off unless the game turns it on; then on at the desktop and high levels only.
        let realistic = RenderConfig::new(Look::Realistic);
        assert!(!realistic.raytracing());
        assert!(!realistic.resolve(Level::High, &toml::Table::new()).unwrap().settings.raytracing);
        let raytraced = config("[render]\nlook = \"realistic\"\nraytracing = true\n").unwrap();
        assert!(raytraced.raytracing(), "z3d builds raytracing in");
        let at = |level| raytraced.resolve(level, &toml::Table::new()).unwrap();
        assert!(at(Level::Desktop).settings.raytracing && at(Level::High).settings.raytracing);
        assert!(!at(Level::Mobile).settings.raytracing && !at(Level::Handheld).settings.raytracing);
        assert_eq!(at(Level::Handheld).source("raytracing"), Some(Source::Level), "the level turned it off");
        // Realistic is the default look, so the setting alone is enough.
        assert!(config("[render]\nraytracing = true\n").unwrap().raytracing());
        // A game can ask for it on handhelds too, or only at the high level.
        let handheld = config("[render]\nraytracing = true\n[render.handheld]\nraytracing = true\n").unwrap();
        assert!(handheld.resolve(Level::Handheld, &toml::Table::new()).unwrap().settings.raytracing);
        let high_only = config("[render]\n[render.high]\nraytracing = true\n").unwrap();
        assert!(high_only.raytracing() && !high_only.resolve(Level::Desktop, &toml::Table::new()).unwrap().settings.raytracing);
        // The look named after it is gone.
        assert!(config("[render]\nlook = \"raytraced\"\n").unwrap_err().contains("isn't a look"));
    }

    #[test]
    fn a_game_look_raytraces_when_it_is_3d_with_standard_lighting() {
        let mut looks = Looks::presets();
        looks.add_file("film", "base = \"realistic\"\nraytracing = true\neffects = [\"film_grain\"]").unwrap();
        looks.add_file("inked", "base = \"realistic\"\nshading = \"toon\"\nraytracing = true").unwrap();
        let with = |look: &str| RenderConfig::from_table(&format!("look = \"{look}\"").parse().unwrap(), &looks).unwrap();
        let film = with("film");
        assert!(film.raytracing() && film.raytracing_asked() && film.look_raytraces(), "the look file turns it on");
        assert!(!film.resolve(Level::Handheld, &toml::Table::new()).unwrap().settings.raytracing, "desktop and high only");
        let inked = with("inked");
        assert!(inked.raytracing_asked() && !inked.look_raytraces() && !inked.raytracing(), "its own lighting doesn't raytrace");
    }

    #[test]
    fn raytracing_is_set_apart_from_the_look() {
        // Every look takes raytracing = true or false; looks that don't draw it fall back,
        // and the settings say the look turned it off.
        for look in Look::ALL {
            for on in [true, false] {
                let config = config(&format!("[render]\nlook = \"{}\"\nraytracing = {on}\n", look.key())).unwrap();
                assert_eq!(config.raytracing_asked(), on);
                assert_eq!(config.raytracing(), on && look.raytraces(), "{look:?} {on}");
                let high = config.resolve(Level::High, &toml::Table::new()).unwrap();
                assert_eq!(high.settings.raytracing, on && look.raytraces());
                if on && !look.raytraces() {
                    assert_eq!(high.source("raytracing"), Some(Source::Look), "the look turned it off");
                }
            }
        }
        // For one level, or changed while running: the same.
        assert!(config("[render]\nlook = \"toon\"\n[render.high]\nraytracing = true\n").unwrap().raytracing_asked());
        let mut on = toml::Table::new();
        on.insert("raytracing".into(), toml::Value::Boolean(true));
        assert!(!RenderConfig::new(Look::Toon).resolve(Level::High, &on).unwrap().settings.raytracing);
        assert!(RenderConfig::new(Look::Realistic).resolve(Level::High, &on).unwrap().settings.raytracing);
    }

    #[test]
    fn levels_scale_the_look_and_the_game_changes_any_setting() {
        let realistic = RenderConfig::new(Look::Realistic);
        let phone = realistic.resolve(Level::Mobile, &toml::Table::new()).unwrap();
        let pc = realistic.resolve(Level::High, &toml::Table::new()).unwrap();
        assert_eq!((phone.settings.shadows.map_size, pc.settings.shadows.map_size), (1024, 4096));
        assert_eq!(phone.source("shadows.map_size"), Some(Source::Level));
        assert_eq!(phone.source("hdr"), Some(Source::Look));

        let game = config("[render]\nlook = \"realistic\"\nbloom = 0\nbudgets = { windows = \"high\" }\n[render.mobile]\nshadows.map_size = 2048\n").unwrap();
        assert_eq!(game.budget(Platform::Windows), Level::High);
        assert_eq!(game.budget(Platform::Android), Level::Mobile);
        let phone = game.resolve(Level::Mobile, &toml::Table::new()).unwrap();
        assert_eq!(phone.settings.shadows.map_size, 2048);
        assert_eq!(phone.settings.bloom, 0.0);
        assert!(phone.is_fixed("shadows.map_size") && phone.is_fixed("bloom") && !phone.is_fixed("anti_aliasing"));
        assert_eq!(game.resolve(Level::Desktop, &toml::Table::new()).unwrap().settings.shadows.map_size, 2048, "the desktop level's own");

        let mut runtime = toml::Table::new();
        set_path(&mut runtime, "shadows.cascades", parse_value("2"));
        set_path(&mut runtime, "anti_aliasing", parse_value("smaa"));
        let changed = game.resolve(Level::Desktop, &runtime).unwrap();
        assert_eq!((changed.settings.shadows.cascades, changed.settings.anti_aliasing), (2, AntiAliasing::Smaa));
        assert_eq!(changed.source("shadows.cascades"), Some(Source::Runtime));
        assert!(remove_path(&mut runtime, "shadows.cascades"));
        assert_eq!(game.resolve(Level::Desktop, &runtime).unwrap().settings.shadows.cascades, 4);
    }

    #[test]
    fn two_d_games_can_leave_out_3d() {
        assert!(!config("[render]\nlook = \"realistic\"").unwrap().without_3d, "3D is in unless the game says");
        assert!(config("[render]\nlook = \"pixel\"\n3d = false").unwrap().without_3d);
        assert!(!config("[render]\nlook = \"hd2d\"\n3d = true").unwrap().without_3d);
        assert!(config("[render]\nlook = \"toon\"\n3d = false").unwrap_err().contains("toon look needs"));
        assert!(config("[render]\nlook = \"pixel\"\n3d = \"no\"").unwrap_err().contains("true or false"));
    }

    #[test]
    fn mistakes_name_the_setting() {
        assert!(config("[render]\nlook = \"cartoon\"\n").unwrap_err().contains("toon"));
        assert!(config("[render]\nshadow = 1\n").unwrap_err().contains("shadow"));
        assert!(config("[render]\nshadows.map_size = 1000\n").unwrap_err().contains("power of two"));
        assert!(config("[render.mobile]\nrender_scale = 2.0\n").unwrap_err().contains("render_scale"));
        assert!(config("[render]\nbudgets = { switch = \"mobile\" }\n").unwrap_err().contains("platform"));
        assert!(config("[render]\nanti_aliasing = \"sharp\"\n").is_err());
        assert_eq!(config("").unwrap(), RenderConfig::default());
    }

    #[test]
    fn a_game_look_builds_on_a_built_in_one() {
        let mut looks = Looks::presets();
        looks
            .add_file(
                "noir",
                "base = \"toon\"\nbloom = 0.0\neffects = [\"outline\", \"grade\"]\n[effect.grade]\nkind = \"color_grade\"\nsaturation = 0.0\n[mobile]\neffect.grade.enabled = false\ntoon = { bands = 2 }\n",
            )
            .unwrap();
        let game = RenderConfig::from_table(&"look = \"noir\"\n[effect.outline]\nwidth = 4.0".parse().unwrap(), &looks).unwrap();
        assert_eq!(game.dimensions(), 3, "from toon");
        let desktop = game.resolve(Level::Desktop, &toml::Table::new()).unwrap();
        assert_eq!(desktop.shading, Shading::Shader(effects::ShaderSource::Builtin("toon", effects::surface_kind("toon").unwrap().source)));
        assert_eq!(desktop.effects.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["outline", "grade"]);
        assert_eq!(desktop.effects[0].stage, Stage::Scene);
        assert_eq!(desktop.effects[0].values.get("width"), Some(&toml::Value::Float(4.0)), "z3d.toml's value over the look's");
        assert_eq!(desktop.source("effect.outline.width"), Some(Source::Game));
        assert_eq!(desktop.settings.anti_aliasing, AntiAliasing::Fxaa, "toon's");
        let phone = game.resolve(Level::Mobile, &toml::Table::new()).unwrap();
        assert_eq!(phone.effects.len(), 1, "the grade is off on phones");
        assert_eq!(phone.settings.toon.bands, 2);
        assert_eq!(phone.settings.shadows.map_size, 1024, "toon's mobile values");

        // Unknown effects and values are named.
        let bad = |text: &str| RenderConfig::from_table(&text.parse().unwrap(), &looks).unwrap_err();
        assert!(bad("effects = [\"bloomy\"]").contains("isn't a built-in effect"));
        assert!(bad("effects = [\"vignette\"]\neffect.vignette.strenght = 1").contains("takes strength"));
        assert!(bad("shading = \"cartoon\"").contains("\"toon\""));
        assert!(bad("look = \"nope\"").contains("assets/looks/nope.look.toml"));
        assert!(bad("look = \"noir\"\n3d = false").contains("3D"));
        let own_shader = RenderConfig::from_table(&"effects = [\"ink\"]\neffect.ink = { shader = \"looks/ink.wgsl\", spread = 2 }".parse().unwrap(), &looks).unwrap();
        let ink = &own_shader.resolve(Level::High, &toml::Table::new()).unwrap().effects[0];
        assert_eq!((ink.shader.clone(), ink.stage), (effects::ShaderSource::File("looks/ink.wgsl".into()), Stage::Screen));
    }

    #[test]
    fn the_built_in_looks_keep_their_old_values() {
        let at = |look: Look, level| RenderConfig::new(look).resolve(level, &toml::Table::new()).unwrap().settings;
        let toon = at(Look::Toon, Level::Desktop);
        assert_eq!((toon.anti_aliasing, toon.hdr, toon.shading.as_str(), toon.effects.clone()), (AntiAliasing::Fxaa, false, "toon", vec!["outline".to_string()]));
        assert_eq!(at(Look::Toon, Level::High).anti_aliasing, AntiAliasing::Msaa4);
        let pixel = at(Look::Pixel, Level::Desktop);
        assert_eq!((pixel.canvas, pixel.textures, pixel.anti_aliasing), (Canvas::Pixel, Textures::Sharp, AntiAliasing::None));
        assert_eq!(at(Look::Hd2d, Level::Mobile).anti_aliasing, AntiAliasing::Fxaa);
        assert_eq!(at(Look::Realistic, Level::High).shadows.map_size, 4096, "the realistic look's high values");
        assert_eq!(at(Look::Realistic, Level::Mobile).target_fps, FrameRate::Fps(60));
        assert_eq!(RenderConfig::new(Look::Pixel).dimensions(), 2);
    }
}

/// The starter particle effects, as effect files (z3d_engine reads them).
pub const PARTICLE_PRESETS: &[(&str, &str)] = &[
    (
        "fire",
        r##"
[emit]
rate = 70
shape = "cone"
radius = 0.15
angle = 8
[start]
speed = [0.8, 1.4]
lifetime = [0.5, 0.9]
size = [0.3, 0.45]
rotation = [0, 360]
spin = [-60, 60]
color = ["#ffb347", "#ff7a1a"]
[forces]
gravity = [0, 3.0, 0]
drag = 1.2
turbulence = { strength = 0.8, scale = 2.0, speed = 1.0 }
[over_life]
size = [0.7, 1.0, 0.15]
color = [[0.0, "#ffffff"], [0.4, "#ff9a3c"], [1.0, "#6b1a0000"]]
[look]
texture = "smoke"
blend = "add"
glow = 2.0
soft = 0.2
"##,
    ),
    (
        "smoke",
        r##"
[emit]
rate = 15
shape = "cone"
radius = 0.2
angle = 15
[start]
speed = [0.5, 0.9]
lifetime = [2.5, 3.5]
size = [0.4, 0.6]
rotation = [0, 360]
spin = [-20, 20]
color = ["#5a5a5a", "#7a7a7a"]
[forces]
gravity = [0, 0.3, 0]
drag = 0.6
wind = [0.3, 0, 0]
turbulence = { strength = 0.4, scale = 1.0, speed = 0.3 }
[over_life]
size = [0.5, 1.6, 2.4]
color = [[0.0, "#ffffff00"], [0.15, "#ffffffaa"], [1.0, "#ffffff00"]]
[look]
texture = "smoke"
blend = "alpha"
soft = 0.4
"##,
    ),
    (
        "sparks",
        r##"
[emit]
rate = 80
shape = "point"
direction = [0, 1, 0]
spread = 50
[start]
speed = [3, 6]
lifetime = [0.4, 0.9]
size = [0.03, 0.05]
color = ["#ffe08a", "#ffb030"]
[forces]
gravity = [0, -9.81, 0]
drag = 0.4
[over_life]
color = [[0.0, "#ffffff"], [0.7, "#ffffff"], [1.0, "#ff400000"]]
[look]
texture = "spark"
blend = "add"
glow = 4.0
facing = "velocity"
stretch = 0.06
"##,
    ),
    (
        "explosion",
        r##"
duration = 1.5
looping = false
[emit]
rate = 0
bursts = [{ at = 0.0, count = 60 }]
shape = "sphere"
radius = 0.3
[start]
speed = [2.5, 5]
lifetime = [0.4, 0.8]
size = [0.25, 0.45]
rotation = [0, 360]
spin = [-120, 120]
color = ["#ffd27a", "#ff7a2a"]
[forces]
drag = 4.0
gravity = [0, 1.5, 0]
[over_life]
size = [0.5, 1.3, 1.6]
color = [[0.0, "#ffffff"], [0.3, "#ffb050"], [0.7, "#c0401a80"], [1.0, "#30100000"]]
[look]
texture = "smoke"
blend = "add"
glow = 2.5
soft = 0.3
"##,
    ),
    (
        "dust",
        r##"
[emit]
rate = 20
shape = "box"
size = [4, 2, 4]
direction = [0, 1, 0]
spread = 180
[start]
speed = [0.02, 0.1]
lifetime = [3, 6]
size = [0.01, 0.025]
color = "#fff3d6"
[forces]
turbulence = { strength = 0.2, scale = 0.5, speed = 0.2 }
[over_life]
color = [[0.0, "#ffffff00"], [0.3, "#ffffffaa"], [0.7, "#ffffffaa"], [1.0, "#ffffff00"]]
[look]
texture = "circle"
blend = "add"
glow = 1.5
"##,
    ),
    (
        "rain",
        r##"
[emit]
rate = 600
shape = "box"
size = [20, 0, 20]
direction = [0.1, -1, 0]
[start]
speed = [12, 15]
lifetime = [0.9, 1.1]
size = [0.015, 0.02]
color = "#b9c9dcaa"
[look]
texture = "square"
blend = "alpha"
facing = "velocity"
stretch = 0.035
"##,
    ),
    (
        "snow",
        r##"
[emit]
rate = 150
shape = "box"
size = [20, 0, 20]
direction = [0, -1, 0]
[start]
speed = [0.6, 1.0]
lifetime = [6, 9]
size = [0.03, 0.06]
rotation = [0, 360]
spin = [-45, 45]
color = "#ffffff"
[forces]
turbulence = { strength = 0.5, scale = 0.6, speed = 0.3 }
[over_life]
color = [[0.0, "#ffffff00"], [0.1, "#ffffff"], [0.9, "#ffffff"], [1.0, "#ffffff00"]]
[look]
texture = "circle"
blend = "alpha"
"##,
    ),
    (
        "magic",
        r##"
[emit]
rate = 40
shape = "sphere"
radius = 0.5
surface = true
[start]
speed = [0.1, 0.4]
lifetime = [1.0, 1.8]
size = [0.06, 0.12]
rotation = [0, 360]
spin = [-180, 180]
color = ["#8a7bff", "#5ad0ff"]
[forces]
gravity = [0, 0.6, 0]
turbulence = { strength = 1.0, scale = 1.5, speed = 0.8 }
[over_life]
size = [0.2, 1.0, 0.0]
color = [[0.0, "#ffffff00"], [0.2, "#ffffff"], [1.0, "#ffffff00"]]
[look]
texture = "star"
blend = "add"
glow = 3.0
"##,
    ),
    (
        "hit",
        r##"
duration = 0.4
looping = false
[emit]
rate = 0
bursts = [{ at = 0.0, count = 16 }]
shape = "point"
spread = 180
[start]
speed = [2, 5]
lifetime = [0.15, 0.35]
size = [0.04, 0.07]
color = "#fff2c0"
[forces]
drag = 4.0
[over_life]
color = [[0.0, "#ffffff"], [1.0, "#ffaa5500"]]
[look]
texture = "spark"
blend = "add"
glow = 4.0
facing = "velocity"
stretch = 0.08
"##,
    ),
];

