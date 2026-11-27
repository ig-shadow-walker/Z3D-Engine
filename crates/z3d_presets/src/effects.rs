//! A look's image effects and surface lighting.
//!
//! **Image effects** run over the picture each camera draws, in the order `effects` lists
//! them. Each has its values in `[effect.<name>]`; the name is a built-in effect's (see
//! [`EFFECT_KINDS`]), or `kind` says which built-in effect it is, or `shader` names a WGSL
//! file in `assets/` (see [`crate::shader`]):
//!
//! ```toml
//! effects = ["outline", "grade", "ink"]
//!
//! [effect.outline]              # a built-in effect, by its name
//! width = 1.5
//!
//! [effect.grade]                # a built-in effect under another name
//! kind = "color_grade"
//! saturation = 0.0
//!
//! [effect.ink]                  # your own
//! shader = "looks/noir/ink.wgsl"
//! spread = 2.0
//! ```
//!
//! Every effect's table also takes `enabled = false` (to leave it out, for example at the
//! mobile level) and `stage`: `"scene"` runs it before tonemapping and anti-aliasing, on the
//! lit picture (outlines do, so they're smoothed too), `"screen"` (the default) after them, on
//! the finished picture.
//!
//! **Surface lighting** (`shading`) is how every mesh with a `StandardMaterial` is lit:
//! `"standard"` (Bevy's physically based lighting), a built-in style (see [`SURFACE_KINDS`]),
//! or a WGSL file in `assets/` whose values are in `[surface]`.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::RenderSettings;
use crate::shader::{self, Param};

/// When an image effect runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Before tonemapping and anti-aliasing, on the lit picture.
    Scene,
    /// After them, on the finished picture.
    Screen,
}

impl Stage {
    pub fn key(self) -> &'static str {
        match self {
            Stage::Scene => "scene",
            Stage::Screen => "screen",
        }
    }
}

/// A built-in image effect: its name, what it does, when it runs, and its shader (written as
/// your own would be).
#[derive(Debug)]
pub struct EffectKind {
    pub key: &'static str,
    pub about: &'static str,
    pub stage: Stage,
    pub source: &'static str,
}

/// A built-in surface lighting style.
#[derive(Debug)]
pub struct SurfaceKind {
    pub key: &'static str,
    pub about: &'static str,
    pub source: &'static str,
}

/// The keys of an effect's table that aren't its shader's values.
pub const EFFECT_KEYS: [&str; 4] = ["kind", "shader", "stage", "enabled"];

/// Where a shader's code comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ShaderSource {
    /// Built into the engine (its name and code).
    Builtin(&'static str, &'static str),
    /// A file in the game's `assets/`.
    File(String),
}

impl ShaderSource {
    /// A name for it: the file, or `built-in <name>`.
    pub fn describe(&self) -> String {
        match self {
            ShaderSource::Builtin(key, _) => format!("built-in {key}"),
            ShaderSource::File(path) => path.clone(),
        }
    }
}

/// One image effect of the settings in effect.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectSetup {
    /// Its name in `effects`.
    pub name: String,
    pub shader: ShaderSource,
    pub stage: Stage,
    /// Its table's values for the shader (without `kind`, `shader`, `stage`, `enabled`).
    pub values: toml::Table,
}

/// How meshes are lit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shading {
    /// Bevy's own physically based lighting: materials as they are.
    Standard,
    /// A built-in style or a file, whose values come from `values`.
    Shader(ShaderSource),
}

/// The image effects the settings turn on, in order.
pub fn effects(settings: &RenderSettings) -> Result<Vec<EffectSetup>, String> {
    let mut found: Vec<EffectSetup> = Vec::new();
    for name in &settings.effects {
        if found.iter().any(|e| &e.name == name) {
            return Err(format!("effects lists `{name}` twice"));
        }
        let empty = toml::Table::new();
        let table = settings.effect.get(name).unwrap_or(&empty);
        match table.get("enabled") {
            Some(toml::Value::Boolean(false)) => continue,
            Some(toml::Value::Boolean(true)) | None => {}
            Some(other) => return Err(format!("effect.{name}.enabled is {other}; it's true or false")),
        }
        let shader = match (table.get("shader"), table.get("kind")) {
            (Some(_), Some(_)) => return Err(format!("effect.{name} has both `shader` and `kind`: one or the other")),
            (Some(file), None) => {
                let file = file.as_str().ok_or_else(|| format!("effect.{name}.shader is a file in assets/, such as \"looks/mine/{name}.wgsl\""))?;
                if !file.ends_with(".wgsl") {
                    return Err(format!("effect.{name}.shader is \"{file}\"; it's a .wgsl file in assets/"));
                }
                ShaderSource::File(file.to_string())
            }
            (None, kind) => {
                let kind = match kind {
                    Some(kind) => kind.as_str().ok_or_else(|| format!("effect.{name}.kind is a built-in effect's name, such as \"film_grain\""))?,
                    None => name.as_str(),
                };
                let builtin = effect_kind(kind).ok_or_else(|| {
                    let what = if table.contains_key("kind") {
                        format!("effect.{name}.kind = \"{kind}\" isn't a built-in effect")
                    } else {
                        format!("effects lists `{name}`, which isn't a built-in effect, and [effect.{name}] has no `shader`")
                    };
                    format!("{what}; the built-in ones are {}", EFFECT_KINDS.iter().map(|k| k.key).collect::<Vec<_>>().join(", "))
                })?;
                ShaderSource::Builtin(builtin.key, builtin.source)
            }
        };
        let stage = match table.get("stage").map(|s| s.as_str()) {
            None => match &shader {
                ShaderSource::Builtin(key, _) => effect_kind(key).map_or(Stage::Screen, |k| k.stage),
                ShaderSource::File(_) => Stage::Screen,
            },
            Some(Some("scene")) => Stage::Scene,
            Some(Some("screen")) => Stage::Screen,
            Some(_) => return Err(format!("effect.{name}.stage is \"scene\" (before tonemapping and anti-aliasing) or \"screen\" (after them)")),
        };
        let values: toml::Table = table.iter().filter(|(k, _)| !EFFECT_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        // A built-in effect's values are checked here; a file's when the file is read.
        if let ShaderSource::Builtin(key, _) = &shader {
            shader::pack(builtin_params(key), &values, &format!("effect.{name}"), &[])?;
        }
        found.push(EffectSetup { name: name.clone(), shader, stage, values });
    }
    // A table for an effect that isn't listed is fine (a level can list it), but a misspelt
    // built-in name in one is likely a mistake.
    for (name, table) in &settings.effect {
        if !table.contains_key("shader") && !table.contains_key("kind") && effect_kind(name).is_none() {
            return Err(format!(
                "[effect.{name}] isn't a built-in effect and has no `shader` (or `kind`); the built-in ones are {}",
                EFFECT_KINDS.iter().map(|k| k.key).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    Ok(found)
}

/// How the settings light meshes.
pub fn shading(settings: &RenderSettings) -> Result<Shading, String> {
    let name = settings.shading.as_str();
    if name == "standard" {
        return Ok(Shading::Standard);
    }
    if let Some(kind) = surface_kind(name) {
        return Ok(Shading::Shader(ShaderSource::Builtin(kind.key, kind.source)));
    }
    if name.ends_with(".wgsl") {
        return Ok(Shading::Shader(ShaderSource::File(name.to_string())));
    }
    Err(format!(
        "shading = \"{name}\" isn't a way of lighting surfaces: \"standard\", {}, or a .wgsl file in assets/ (such as \"looks/mine/surface.wgsl\")",
        SURFACE_KINDS.iter().map(|k| format!("\"{}\"", k.key)).collect::<Vec<_>>().join(", ")
    ))
}

/// The values a surface shader gets: a built-in style's from its own settings (`toon.bands`),
/// a file's from `[surface]`.
pub fn surface_values(settings: &RenderSettings, shading: &ShaderSource) -> toml::Table {
    match shading {
        ShaderSource::Builtin("toon", _) => {
            let mut values = toml::Table::new();
            values.insert("bands".into(), toml::Value::Integer(i64::from(settings.toon.bands)));
            values
        }
        ShaderSource::Builtin(..) => toml::Table::new(),
        ShaderSource::File(_) => settings.surface.clone(),
    }
}

pub fn effect_kind(key: &str) -> Option<&'static EffectKind> {
    EFFECT_KINDS.iter().find(|k| k.key == key)
}

pub fn surface_kind(key: &str) -> Option<&'static SurfaceKind> {
    SURFACE_KINDS.iter().find(|k| k.key == key)
}

/// A built-in shader's values (read from its `struct Params` once).
pub fn builtin_params(key: &str) -> &'static [Param] {
    static PARAMS: OnceLock<HashMap<&'static str, Vec<Param>>> = OnceLock::new();
    let all = PARAMS.get_or_init(|| {
        let effects = EFFECT_KINDS.iter().map(|k| (k.key, k.source));
        let surfaces = SURFACE_KINDS.iter().map(|k| (k.key, k.source));
        effects.chain(surfaces).map(|(key, source)| (key, shader::params_of(source).expect("z3d's own shaders have valid Params"))).collect()
    });
    all.get(key).map_or(&[], Vec::as_slice)
}

/// The built-in image effects.
pub const EFFECT_KINDS: [EffectKind; 10] = [
    EffectKind {
        key: "outline",
        about: "Lines where an object's edge meets what's behind it, or its surface turns sharply (3D cameras without MSAA).",
        stage: Stage::Scene,
        source: OUTLINE,
    },
    EffectKind {
        key: "color_grade",
        about: "Exposure, contrast, saturation, warmth, tint and gamma, like a photo editor.",
        stage: Stage::Screen,
        source: COLOR_GRADE,
    },
    EffectKind { key: "vignette", about: "The picture darkens (or tints) towards its edges.", stage: Stage::Screen, source: VIGNETTE },
    EffectKind { key: "film_grain", about: "Fine noise that changes as time passes.", stage: Stage::Screen, source: FILM_GRAIN },
    EffectKind {
        key: "chromatic_aberration",
        about: "Red and blue drift apart towards the edges, as through a cheap lens.",
        stage: Stage::Screen,
        source: CHROMATIC_ABERRATION,
    },
    EffectKind { key: "posterize", about: "Each colour channel in a few flat steps.", stage: Stage::Screen, source: POSTERIZE },
    EffectKind {
        key: "palette",
        about: "Every pixel becomes the nearest of up to 8 colours, with ordered dithering between them.",
        stage: Stage::Screen,
        source: PALETTE,
    },
    EffectKind { key: "pixelate", about: "The picture in big square pixels.", stage: Stage::Screen, source: PIXELATE },
    EffectKind {
        key: "crt",
        about: "An old CRT screen: a curved picture, dark lines between rows, coloured phosphor stripes.",
        stage: Stage::Screen,
        source: CRT,
    },
    EffectKind { key: "sharpen", about: "Crisper edges and detail.", stage: Stage::Screen, source: SHARPEN },
];

/// The built-in surface lighting styles (besides `"standard"`).
pub const SURFACE_KINDS: [SurfaceKind; 2] = [
    SurfaceKind { key: "toon", about: "Cel shading: light in `toon.bands` flat bands, each at its brightest.", source: TOON },
    SurfaceKind { key: "unlit", about: "No lighting: every surface in its own colour (plus its glow).", source: UNLIT },
];

const OUTLINE: &str = r#"// Outlines: lines where an object's edge meets what's behind it (a jump in depth), or where
// its surface turns sharply (a cube's edges). Reads depth and normals, so only 3D cameras
// without MSAA draw them.
struct Params {
    width: f32,          // = 2.0  The lines' width in pixels.
    color: vec3<f32>,    // = [0.05, 0.05, 0.07]  Their colour (sRGB).
    strength: f32,       // = 1.0  How much they cover the picture, 0 to 1.
    depth_jump: f32,     // = 0.08  The jump in distance that makes an edge, as a share of the distance.
    turn: f32,           // = 0.4  How sharp a turn of the surface makes an edge: 0 (any) to 2.
}

// How much farther `far` is than `near`, as a share of the distance (0 when it isn't
// farther). Depth is 1 at the near plane and falls to 0 far away.
fn farther_by(near: f32, far: f32) -> f32 {
    if (far >= near) {
        return 0.0;
    }
    if (frame.perspective) {
        return near / max(far, 1e-7) - 1.0;
    }
    return (near - far) * 100.0;
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let color = color_at(pixel.uv);
    let here = vec2<i32>(pixel.position);
    let depth = depth_at_pixel(here);
    if (depth <= 0.0) {
        // Nothing drawn here (the sky): nothing to outline.
        return color;
    }
    let normal = normal_at_pixel(here);
    let width = max(i32(round(params.width)), 1);
    var around = array<vec2<i32>, 4>(vec2<i32>(width, 0), vec2<i32>(-width, 0), vec2<i32>(0, width), vec2<i32>(0, -width));
    var edge = 0.0;
    for (var i = 0; i < 4; i++) {
        let there = here + around[i];
        let depth_there = depth_at_pixel(there);
        // The nearer side of a depth jump draws the line, so it's `width` thick.
        if (farther_by(depth, depth_there) > params.depth_jump) {
            edge = 1.0;
        }
        // A sharp turn of the surface: towards two sides only, so it's `width` thick too.
        if (i % 2 == 0 && depth_there > 0.0 && 1.0 - dot(normal, normal_at_pixel(there)) > params.turn) {
            edge = 1.0;
        }
    }
    return vec4<f32>(mix(color.rgb, to_linear(params.color), edge * params.strength), color.a);
}
"#;

const COLOR_GRADE: &str = r#"// Colour grading, like a photo editor's.
struct Params {
    exposure: f32,       // = 0.0  Brighter (above 0) or darker (below), in stops.
    contrast: f32,       // = 1.0  Above 1 more contrast, below 1 less.
    saturation: f32,     // = 1.0  0 is black and white; above 1 more colourful.
    temperature: f32,    // = 0.0  Warmer (above 0) or cooler (below 0), about -1 to 1.
    tint: vec3<f32>,     // = [1.0, 1.0, 1.0]  Multiplies every colour (sRGB).
    gamma: f32,          // = 1.0  Above 1 brightens the darks, below 1 darkens them.
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let here = color_at(pixel.uv);
    var c = to_srgb(here.rgb * exp2(params.exposure));
    c = (c - 0.5) * params.contrast + 0.5;
    c = mix(vec3<f32>(luminance(c)), c, params.saturation);
    c = c + vec3<f32>(params.temperature, 0.0, -params.temperature) * 0.1;
    c = c * params.tint;
    c = pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / max(params.gamma, 0.01)));
    return vec4<f32>(to_linear(c), here.a);
}
"#;

const VIGNETTE: &str = r#"// A vignette: the picture darkens (or takes a colour) towards its edges.
struct Params {
    strength: f32,       // = 0.35  How far the edges go towards the colour, 0 to 1.
    radius: f32,         // = 0.6  Where it starts: 0 is the centre, 1 the corners.
    softness: f32,       // = 0.5  How gradually it comes in.
    color: vec3<f32>,    // = [0.0, 0.0, 0.0]  The edges' colour (sRGB).
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let here = color_at(pixel.uv);
    let aspect = frame.size.x / max(frame.size.y, 1.0);
    let from_centre = (pixel.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let to_corner = length(vec2<f32>(aspect, 1.0) * 0.5);
    let d = length(from_centre) / to_corner;
    let amount = smoothstep(params.radius, params.radius + max(params.softness, 0.001), d) * params.strength;
    return vec4<f32>(mix(here.rgb, to_linear(params.color), clamp(amount, 0.0, 1.0)), here.a);
}
"#;

const FILM_GRAIN: &str = r#"// Film grain: fine noise over the picture, new grain as game time passes.
struct Params {
    amount: f32,         // = 0.06  How strong, 0 to 1.
    size: f32,           // = 1.5  Each grain's size in pixels.
    colored: f32,        // = 0.0  1 for coloured grain, 0 for grey.
    speed: f32,          // = 24.0  New grain this many times a second (0: it stays).
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let here = color_at(pixel.uv);
    let cell = floor(pixel.position / max(params.size, 1.0));
    let step = floor(frame.time * params.speed) % 997.0;
    let seed = cell + vec2<f32>(step * 17.0, step * 31.0);
    let grey = random(seed) - 0.5;
    let rgb = vec3<f32>(random(seed + 0.37), random(seed + 0.71), random(seed + 0.13)) - 0.5;
    let noise = mix(vec3<f32>(grey), rgb, params.colored) * params.amount;
    return vec4<f32>(to_linear(to_srgb(here.rgb) + noise), here.a);
}
"#;

const CHROMATIC_ABERRATION: &str = r#"// Chromatic aberration: red and blue drift apart towards the picture's edges.
struct Params {
    amount: f32,         // = 0.004  How far at the edges, as a share of the picture.
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let shift = (pixel.uv - 0.5) * params.amount * 2.0;
    let here = color_at(pixel.uv);
    let red = color_at(pixel.uv + shift).r;
    let blue = color_at(pixel.uv - shift).b;
    return vec4<f32>(red, here.g, blue, here.a);
}
"#;

const POSTERIZE: &str = r#"// Posterize: colours in a few flat steps of brightness, like a print with few inks.
struct Params {
    levels: f32,         // = 6.0  How many steps (2 or more).
    per_channel: f32,    // = 0.0  0 keeps each colour's hue and steps its brightness; 1 steps red, green and blue apart (harsher, shifts hues).
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let here = color_at(pixel.uv);
    let n = max(params.levels - 1.0, 1.0);
    let c = to_srgb(here.rgb);
    let bright = max(max(c.r, c.g), c.b);
    let by_brightness = c * (floor(bright * n + 0.5) / n) / max(bright, 1e-4);
    let by_channel = floor(c * n + 0.5) / n;
    return vec4<f32>(to_linear(mix(by_brightness, by_channel, params.per_channel)), here.a);
}
"#;

const PALETTE: &str = r#"// A palette: every pixel becomes the nearest of a few colours, with ordered dithering
// mixing neighbouring ones (an old handheld's screen, a limited print). The default colours
// are four greens.
struct Params {
    count: f32,          // = 4.0  How many of the colours below are used, 2 to 8.
    dither: f32,         // = 0.5  How much dithering mixes neighbouring colours, 0 to 1.
    cell: f32,           // = 1.0  The dither pattern's cell, in pixels.
    color1: vec3<f32>,   // = [0.06, 0.22, 0.06]  The colours (sRGB), dark to light.
    color2: vec3<f32>,   // = [0.19, 0.38, 0.19]
    color3: vec3<f32>,   // = [0.55, 0.67, 0.06]
    color4: vec3<f32>,   // = [0.61, 0.74, 0.06]
    color5: vec3<f32>,   // = [1.0, 1.0, 1.0]
    color6: vec3<f32>,   // = [1.0, 1.0, 1.0]
    color7: vec3<f32>,   // = [1.0, 1.0, 1.0]
    color8: vec3<f32>,   // = [1.0, 1.0, 1.0]
}

// A 4×4 ordered dither pattern, -0.5 to 0.5.
fn bayer(p: vec2<i32>) -> f32 {
    var m = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
    return (m[(p.y & 3) * 4 + (p.x & 3)] + 0.5) / 16.0 - 0.5;
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let here = color_at(pixel.uv);
    var colors = array<vec3<f32>, 8>(params.color1, params.color2, params.color3, params.color4, params.color5, params.color6, params.color7, params.color8);
    let n = clamp(i32(params.count), 2, 8);
    let cell = vec2<i32>(floor(pixel.position / max(params.cell, 1.0)));
    let c = to_srgb(here.rgb) + vec3<f32>(bayer(cell) * params.dither / f32(n - 1));
    var best = colors[0];
    var best_distance = 1e9;
    for (var i = 0; i < n; i++) {
        let d = distance(c, colors[i]);
        if (d < best_distance) {
            best_distance = d;
            best = colors[i];
        }
    }
    return vec4<f32>(to_linear(best), here.a);
}
"#;

const PIXELATE: &str = r#"// Pixelate: the picture in big square pixels.
struct Params {
    size: f32,           // = 4.0  Each square's size in pixels.
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let s = max(params.size, 1.0);
    let centre = (floor(pixel.position / s) + 0.5) * s;
    return color_at_pixel(vec2<i32>(centre));
}
"#;

const CRT: &str = r#"// An old CRT screen: a picture that bulges, dark lines between its rows and red, green and
// blue phosphor stripes.
struct Params {
    curve: f32,          // = 0.08  How much the picture bulges, 0 for flat.
    lines: f32,          // = 0.3  How dark the lines between rows are, 0 to 1.
    line_height: f32,    // = 3.0  The rows' height in pixels.
    mask: f32,           // = 0.15  How strong the colour stripes are, 0 to 1.
    brightness: f32,     // = 1.15  Makes up for the darkening.
}

fn effect(pixel: Pixel) -> vec4<f32> {
    var uv = pixel.uv - 0.5;
    uv = uv * (1.0 + dot(uv, uv) * params.curve) + 0.5;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let here = color_at(uv);
    let row = fract(uv.y * frame.size.y / max(params.line_height, 1.0));
    var c = here.rgb * (1.0 - params.lines * smoothstep(0.4, 1.0, abs(row - 0.5) * 2.0));
    var stripes = vec3<f32>(1.0 - params.mask);
    stripes[u32(floor(uv.x * frame.size.x)) % 3u] = 1.0;
    c = c * stripes * params.brightness;
    return vec4<f32>(c, here.a);
}
"#;

const SHARPEN: &str = r#"// Sharpen: crisper edges and detail.
struct Params {
    amount: f32,         // = 0.5  How much, 0 to 2.
}

fn effect(pixel: Pixel) -> vec4<f32> {
    let p = vec2<i32>(pixel.position);
    let here = color_at_pixel(p);
    let around = color_at_pixel(p + vec2<i32>(1, 0)).rgb + color_at_pixel(p - vec2<i32>(1, 0)).rgb
        + color_at_pixel(p + vec2<i32>(0, 1)).rgb + color_at_pixel(p - vec2<i32>(0, 1)).rgb;
    let c = here.rgb + (here.rgb * 4.0 - around) * params.amount * 0.25;
    return vec4<f32>(max(c, vec3<f32>(0.0)), here.a);
}
"#;

const TOON: &str = r#"// Cel shading: the light a surface gets falls into flat bands, each at its brightest, so a lit
// side is fully lit and a side in shade still shows its colour. Glow is added after, unbanded.
struct Params {
    bands: f32,          // = 3.0  How many bands of light and shade.
}

fn shade(surface: Surface) -> vec4<f32> {
    let amount = luminance(surface.light);
    let banded = ceil(amount * params.bands) / params.bands;
    // The light's own colour is kept.
    let tint = surface.light / max(amount, 1e-4);
    return vec4<f32>(surface.color.rgb * tint * banded + surface.glow, surface.color.a);
}
"#;

const UNLIT: &str = r#"// No lighting: every surface in its own colour, plus its glow.
fn shade(surface: Surface) -> vec4<f32> {
    return vec4<f32>(surface.color.rgb + surface.glow, surface.color.a);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_shader_compiles() {
        for kind in &EFFECT_KINDS {
            shader::check_effect(kind.source).unwrap_or_else(|e| panic!("{}: {e}", kind.key));
            builtin_params(kind.key);
        }
        for kind in &SURFACE_KINDS {
            shader::check_surface(kind.source).unwrap_or_else(|e| panic!("{}: {e}", kind.key));
        }
        assert!(shader::reads_depth(OUTLINE) && !shader::reads_depth(VIGNETTE));
    }
}
