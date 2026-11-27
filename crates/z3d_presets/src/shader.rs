//! Shader files of a look: image effects (`effect.<name>.shader`) and surface lighting
//! (`shading = "<file>.wgsl"`). Both are WGSL, written as a function the engine calls, with
//! the values the look gives them in a `Params` struct:
//!
//! ```wgsl
//! // assets/looks/noir/ink.wgsl: an image effect.
//! struct Params {
//!     spread: f32,              // = 2.0  How far the ink bleeds, in pixels.
//!     tint: vec3<f32>,          // = [0.1, 0.1, 0.12]  The ink's colour (sRGB).
//! }
//!
//! fn effect(pixel: Pixel) -> vec4<f32> {
//!     let here = color_at(pixel.uv);
//!     let ink = 1.0 - smoothstep(0.1, 0.4, luminance(here.rgb));
//!     return vec4<f32>(mix(here.rgb, to_linear(params.tint), ink), here.a);
//! }
//! ```
//!
//! ```wgsl
//! // assets/looks/noir/hatch.wgsl: surface lighting.
//! struct Params {
//!     lines: f32,               // = 60.0  Hatching lines across the screen's height.
//! }
//!
//! fn shade(surface: Surface) -> vec4<f32> {
//!     let lit = luminance(surface.light);
//!     let line = fract((surface.screen.x + surface.screen.y) / frame.size.y * params.lines);
//!     let ink = select(1.0, 0.25, line < 0.5 && lit < 0.5);
//!     return vec4<f32>(surface.color.rgb * ink + surface.glow, surface.color.a);
//! }
//! ```
//!
//! A member's comment can start with `= <value>`: its value when the look doesn't give one.
//! Values are `f32`, `vec2<f32>`, `vec3<f32>` or `vec4<f32>` (up to 16 of them); in the look
//! they're a number (or true/false) or a list of 2 to 4 numbers.
//!
//! What every effect has: [`EFFECT_PRELUDE_DOC`]; every surface shader: [`SURFACE_PRELUDE_DOC`].
//! Names starting with `z3d` are the engine's; `frame` and `params` are given.

use std::fmt;

/// The most values a shader's `Params` can have.
pub const MAX_PARAMS: usize = 16;

/// A value's type in `Params`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    F32,
    Vec2,
    Vec3,
    Vec4,
}

impl ParamType {
    /// How many numbers it has.
    pub fn len(self) -> usize {
        match self {
            ParamType::F32 => 1,
            ParamType::Vec2 => 2,
            ParamType::Vec3 => 3,
            ParamType::Vec4 => 4,
        }
    }

    pub fn is_empty(self) -> bool {
        false
    }

    /// As written in WGSL.
    pub fn wgsl(self) -> &'static str {
        match self {
            ParamType::F32 => "f32",
            ParamType::Vec2 => "vec2<f32>",
            ParamType::Vec3 => "vec3<f32>",
            ParamType::Vec4 => "vec4<f32>",
        }
    }

    fn parse(text: &str) -> Option<ParamType> {
        match text.replace(' ', "").as_str() {
            "f32" => Some(ParamType::F32),
            "vec2<f32>" | "vec2f" => Some(ParamType::Vec2),
            "vec3<f32>" | "vec3f" => Some(ParamType::Vec3),
            "vec4<f32>" | "vec4f" => Some(ParamType::Vec4),
            _ => None,
        }
    }

    fn swizzle(self) -> &'static str {
        match self {
            ParamType::F32 => "x",
            ParamType::Vec2 => "xy",
            ParamType::Vec3 => "xyz",
            ParamType::Vec4 => "xyzw",
        }
    }
}

/// One value a shader takes (a member of its `Params`).
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub ty: ParamType,
    /// Its value when the look doesn't give one (`// = 2.0` after it).
    pub default: Option<Vec<f32>>,
    /// The rest of its comment.
    pub about: String,
}

/// A problem in a shader file, at a line of it when that's known.
#[derive(Debug, Clone, PartialEq)]
pub struct ShaderError {
    /// 1-based, in the shader's own file.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
}

impl fmt::Display for ShaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.column) {
            (Some(line), Some(column)) => write!(f, "line {line}, column {column}: {}", self.message),
            (Some(line), None) => write!(f, "line {line}: {}", self.message),
            _ => f.write_str(&self.message),
        }
    }
}

fn at_line(line: usize, message: impl Into<String>) -> ShaderError {
    ShaderError { line: Some(line), column: None, message: message.into() }
}

/// The values a shader takes: its `Params` struct's members, in order (none without one).
pub fn params_of(source: &str) -> Result<Vec<Param>, ShaderError> {
    let Some(start) = find_word(source, "struct Params") else {
        return Ok(Vec::new());
    };
    let line_of = |offset: usize| source[..offset].matches('\n').count() + 1;
    let open = source[start..].find('{').map(|i| start + i).ok_or_else(|| at_line(line_of(start), "`struct Params` has no `{`"))?;
    let close = source[open..].find('}').map(|i| open + i).ok_or_else(|| at_line(line_of(start), "`struct Params` has no `}`"))?;
    let mut params: Vec<Param> = Vec::new();
    let first_line = line_of(open);
    for (index, line) in source[open + 1..close].split('\n').enumerate() {
        let number = first_line + index;
        let (code, comment) = match line.find("//") {
            Some(i) => (&line[..i], Some(line[i + 2..].trim())),
            None => (line, None),
        };
        let mut on_this_line = 0;
        for member in code.split(',').map(str::trim).filter(|m| !m.is_empty()) {
            let (name, ty) = member.split_once(':').ok_or_else(|| at_line(number, format!("`{member}` isn't `name: type`")))?;
            let name = name.trim().to_string();
            if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.is_empty() {
                return Err(at_line(number, format!("`{name}` isn't a name")));
            }
            let ty = ParamType::parse(ty.trim()).ok_or_else(|| {
                at_line(number, format!("{name} is a `{}`; Params values are f32, vec2<f32>, vec3<f32> or vec4<f32>", ty.trim()))
            })?;
            if params.iter().any(|p| p.name == name) {
                return Err(at_line(number, format!("`{name}` is in Params twice")));
            }
            params.push(Param { name, ty, default: None, about: String::new() });
            on_this_line += 1;
        }
        // The comment belongs to the last value on its line.
        if let (Some(comment), true) = (comment, on_this_line > 0) {
            let param = params.last_mut().expect("one on this line");
            let (default, about) = parse_comment(comment).map_err(|e| at_line(number, format!("{}'s `= value`: {e}", param.name)))?;
            if let Some(default) = &default
                && default.len() != param.ty.len()
            {
                return Err(at_line(number, format!("{}'s value is {} numbers; a {} has {}", param.name, default.len(), param.ty.wgsl(), param.ty.len())));
            }
            param.default = default;
            param.about = about;
        }
    }
    if params.len() > MAX_PARAMS {
        return Err(at_line(first_line, format!("Params has {} values; the most is {MAX_PARAMS}", params.len())));
    }
    Ok(params)
}

/// `= 2.0  About it.` → the value and the rest; or no value, all of it about.
fn parse_comment(comment: &str) -> Result<(Option<Vec<f32>>, String), String> {
    let Some(rest) = comment.strip_prefix('=') else {
        return Ok((None, comment.to_string()));
    };
    let rest = rest.trim_start();
    let end = if rest.starts_with('[') { rest.find(']').map(|i| i + 1).ok_or("a list needs its `]`")? } else { rest.find(char::is_whitespace).unwrap_or(rest.len()) };
    let value = crate::parse_value(&rest[..end]);
    let numbers = numbers(&value).ok_or_else(|| format!("`{}` isn't a number or a list of numbers", &rest[..end]))?;
    let about = rest[end..].trim().trim_start_matches([':', '-', ';']).trim().to_string();
    Ok((Some(numbers), about))
}

/// A value from a look as numbers: a number, true/false (1/0), or a list of numbers.
pub fn numbers(value: &toml::Value) -> Option<Vec<f32>> {
    let one = |v: &toml::Value| match v {
        toml::Value::Float(f) => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        toml::Value::Boolean(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    };
    match value {
        toml::Value::Array(list) => list.iter().map(one).collect(),
        other => one(other).map(|n| vec![n]),
    }
}

/// Where `word` starts as whole words (not inside a longer name).
fn find_word(source: &str, word: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = source[from..].find(word) {
        let at = from + i;
        let before = source[..at].chars().next_back();
        let after = source[at + word.len()..].chars().next();
        let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !part(before) && !part(after) {
            return Some(at);
        }
        from = at + word.len();
    }
    None
}

/// The shader's values for the GPU: each in its own 4-number slot, in `Params`' order. Takes
/// a look's values by name (`values`), else each one's default, else 0 (which goes in the
/// returned notes). `owner` names them in messages (`effect.ink`).
pub fn pack(params: &[Param], values: &toml::Table, owner: &str, reserved: &[&str]) -> Result<([[f32; 4]; MAX_PARAMS], Vec<String>), String> {
    let mut slots = [[0.0; 4]; MAX_PARAMS];
    let mut notes = Vec::new();
    for (key, _) in values.iter().filter(|(k, _)| !reserved.contains(&k.as_str())) {
        if !params.iter().any(|p| &p.name == key) {
            let names: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
            return Err(if names.is_empty() {
                format!("{owner}.{key}: its shader takes no values (it has no `struct Params`)")
            } else {
                format!("{owner}.{key}: its shader has no value `{key}`; it takes {}", names.join(", "))
            });
        }
    }
    for (slot, param) in slots.iter_mut().zip(params) {
        let given = match values.get(&param.name) {
            Some(value) => Some(numbers(value).filter(|n| n.len() == param.ty.len()).ok_or_else(|| {
                let example = match param.ty {
                    ParamType::F32 => "a number".to_string(),
                    ty => format!("{} numbers, such as [{}]", ty.len(), vec!["0.5"; ty.len()].join(", ")),
                };
                format!("{owner}.{} is {value}; its shader's {} is a {}: {example}", param.name, param.name, param.ty.wgsl())
            })?),
            None => None,
        };
        let numbers = match given.or_else(|| param.default.clone()) {
            Some(numbers) => numbers,
            None => {
                notes.push(format!("{owner}.{} has no value (and no `= value` in the shader), so it's 0", param.name));
                vec![0.0; param.ty.len()]
            }
        };
        slot[..numbers.len()].copy_from_slice(&numbers);
    }
    Ok((slots, notes))
}

/// The `params = Params(...)` that fills the shader's values from the uniform `slots`
/// (an `array<vec4<f32>, 16>` expression).
pub fn fill_params(params: &[Param], slots: &str) -> String {
    if params.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = params.iter().enumerate().map(|(i, p)| format!("{slots}[{i}].{}", p.ty.swizzle())).collect();
    format!("    params = Params({});\n", parts.join(", "))
}

/// Functions every effect and surface shader can call.
pub const HELPERS: &str = r#"
// How bright a colour looks (linear light in, 0 to 1 out for colours up to white).
fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Linear light to sRGB (as colour pickers show it), and back.
fn to_srgb(color: vec3<f32>) -> vec3<f32> {
    let c = max(color, vec3<f32>(0.0));
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

fn to_linear(color: vec3<f32>) -> vec3<f32> {
    let c = max(color, vec3<f32>(0.0));
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// A random number from 0 to 1, the same for the same point.
fn random(point: vec2<f32>) -> f32 {
    let p = fract(point * vec2<f32>(0.1031, 0.1030));
    let q = p + dot(p, p.yx + 33.33);
    return fract((q.x + q.y) * q.x);
}
"#;

/// What an image effect shader has, besides [`HELPERS`]: for docs and `z3d look shaders`.
pub const EFFECT_PRELUDE_DOC: &str = "\
An image effect is a function `fn effect(pixel: Pixel) -> vec4<f32>` that returns the colour of one pixel of the picture.
- `pixel.uv`: where on the picture, 0 to 1 (0,0 top left); `pixel.position`: the same in pixels.
- `frame.size` (vec2, pixels), `frame.time` (seconds of game time), `frame.perspective` (bool).
- `color_at(uv)`, `color_at_pixel(vec2<i32>)`: the picture so far (linear light; alpha 1 where drawn).
- `depth_at(uv)`, `depth_at_pixel(vec2<i32>)`: 1 at the camera's near plane, falling towards 0 far away (0 where nothing is drawn).
- `normal_at(uv)`, `normal_at_pixel(vec2<i32>)`: the surface's direction in world space (-1 to 1).
  Using depth or normals draws them for the camera (3D cameras without MSAA only; elsewhere depth is 0).
- `luminance(rgb)`, `to_srgb(rgb)`, `to_linear(rgb)`, `random(vec2) -> 0..1`.
- `params.<name>`: the values of your `struct Params`.";

/// What a surface shader has, besides [`HELPERS`].
pub const SURFACE_PRELUDE_DOC: &str = "\
A surface shader is a function `fn shade(surface: Surface) -> vec4<f32>` that returns the colour of one pixel of a mesh (every mesh with a StandardMaterial).
- `surface.color`: the material's colour with its texture (linear, with alpha); `surface.glow`: its emissive light.
- `surface.light`: the light reaching it from the scene's lights, with shadows, as on a white surface (rgb).
- `surface.normal`, `surface.view` (towards the camera), `surface.position`: world space.
- `surface.uv`: the mesh's texture coordinates; `surface.screen`: the pixel's position on the screen.
- `frame.time` (seconds of game time), `frame.size` (the picture's size in pixels).
- `luminance(rgb)`, `to_srgb(rgb)`, `to_linear(rgb)`, `random(vec2) -> 0..1`.
- `params.<name>`: the values of your `struct Params`.";

/// The `Surface` a surface shader gets.
pub const SURFACE_STRUCT: &str = r#"
struct Surface {
    color: vec4<f32>,
    glow: vec3<f32>,
    light: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    position: vec3<f32>,
    uv: vec2<f32>,
    screen: vec2<f32>,
}

struct Frame {
    size: vec2<f32>,
    time: f32,
}

var<private> frame: Frame;
"#;

/// An effect shader ready for the GPU: the engine's part, the file's code, then the entry point
/// `z3d_fragment`. With `prepass`, it reads the camera's depth and normal textures (bindings 3
/// and 4); without, depth is 0 everywhere.
#[derive(Debug, Clone, PartialEq)]
pub struct Composed {
    pub source: String,
    /// Lines of the engine's part before the file's first line.
    pub offset: usize,
}

/// Whether an effect's code reads depth or normals (so the camera draws them).
pub fn reads_depth(code: &str) -> bool {
    ["depth_at", "normal_at"].iter().any(|word| code.contains(word))
}

pub fn compose_effect(code: &str, params: &[Param], prepass: bool) -> Composed {
    let mut head = String::from(
        r#"// z3d image effect: the engine's part. The effect's own file follows it.
struct Z3dVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

struct Z3dUniform {
    // xy: the picture's size in pixels; z: time; w: 1 for a perspective camera.
    frame: vec4<f32>,
    values: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var z3d_picture: texture_2d<f32>;
@group(0) @binding(1) var z3d_sampler: sampler;
@group(0) @binding(2) var<uniform> z3d: Z3dUniform;

struct Frame {
    size: vec2<f32>,
    time: f32,
    perspective: bool,
}

var<private> frame: Frame;

struct Pixel {
    uv: vec2<f32>,
    position: vec2<f32>,
}

fn color_at(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(z3d_picture, z3d_sampler, uv, 0.0);
}

fn color_at_pixel(p: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(z3d_picture));
    return textureLoad(z3d_picture, clamp(p, vec2<i32>(0), size - 1), 0);
}
"#,
    );
    if prepass {
        head.push_str(
            r#"
@group(0) @binding(3) var z3d_depth: texture_depth_2d;
@group(0) @binding(4) var z3d_normals: texture_2d<f32>;

fn depth_at_pixel(p: vec2<i32>) -> f32 {
    let size = vec2<i32>(textureDimensions(z3d_depth));
    return textureLoad(z3d_depth, clamp(p, vec2<i32>(0), size - 1), 0);
}

fn depth_at(uv: vec2<f32>) -> f32 {
    return depth_at_pixel(vec2<i32>(uv * vec2<f32>(textureDimensions(z3d_depth))));
}

fn normal_at_pixel(p: vec2<i32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(z3d_normals));
    return textureLoad(z3d_normals, clamp(p, vec2<i32>(0), size - 1), 0).xyz * 2.0 - 1.0;
}

fn normal_at(uv: vec2<f32>) -> vec3<f32> {
    return normal_at_pixel(vec2<i32>(uv * vec2<f32>(textureDimensions(z3d_normals))));
}
"#,
        );
    } else {
        head.push_str(
            r#"
// No depth or normals for this camera: nothing is anywhere.
fn depth_at_pixel(p: vec2<i32>) -> f32 {
    return 0.0;
}

fn depth_at(uv: vec2<f32>) -> f32 {
    return 0.0;
}

fn normal_at_pixel(p: vec2<i32>) -> vec3<f32> {
    return vec3<f32>(0.0, 0.0, 1.0);
}

fn normal_at(uv: vec2<f32>) -> vec3<f32> {
    return vec3<f32>(0.0, 0.0, 1.0);
}
"#,
        );
    }
    head.push_str(HELPERS);
    head.push_str("\n// ---- the effect's file ----\n");
    let offset = head.matches('\n').count();
    let mut source = head;
    source.push_str(code);
    source.push_str("\n// ---- the engine's part ----\n");
    if !params.is_empty() {
        source.push_str("var<private> params: Params;\n");
    }
    source.push_str("\n@fragment\nfn z3d_fragment(in: Z3dVertex) -> @location(0) vec4<f32> {\n");
    source.push_str("    frame = Frame(z3d.frame.xy, z3d.frame.z, z3d.frame.w > 0.5);\n");
    source.push_str(&fill_params(params, "z3d.values"));
    source.push_str("    return effect(Pixel(in.uv, in.uv * z3d.frame.xy));\n}\n");
    Composed { source, offset }
}

/// A surface shader's code in plain WGSL with a stand-in for the engine's part, to check it
/// (the engine's own version reads Bevy's lighting).
fn surface_for_checking(code: &str, params: &[Param]) -> Composed {
    let mut head = String::from("// z3d surface shader, for checking.\n");
    head.push_str(SURFACE_STRUCT);
    head.push_str(HELPERS);
    head.push_str("\n// ---- the surface shader's file ----\n");
    let offset = head.matches('\n').count();
    let mut source = head;
    source.push_str(code);
    source.push_str("\n// ---- the engine's part ----\n");
    if !params.is_empty() {
        source.push_str("var<private> params: Params;\n");
        source.push_str("@group(0) @binding(0) var<uniform> z3d_values: array<vec4<f32>, 16>;\n");
    }
    source.push_str("\n@fragment\nfn z3d_fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {\n");
    source.push_str("    frame = Frame(vec2<f32>(1280.0, 720.0), 0.0);\n");
    source.push_str(&fill_params(params, "z3d_values"));
    source.push_str(
        "    let surface = Surface(vec4<f32>(1.0), vec3<f32>(0.0), vec3<f32>(1.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0), vec2<f32>(0.0), position.xy);\n",
    );
    source.push_str("    return shade(surface);\n}\n");
    Composed { source, offset }
}

/// Checks an image effect's file: its `Params`, and that it compiles as an effect (with and
/// without depth). Returns its values.
pub fn check_effect(code: &str) -> Result<Vec<Param>, ShaderError> {
    let params = params_of(code)?;
    if find_word(code, "fn effect").is_none() {
        return Err(ShaderError { line: None, column: None, message: "it has no `fn effect(pixel: Pixel) -> vec4<f32>`".into() });
    }
    for prepass in [false, true] {
        validate(&compose_effect(code, &params, prepass), code)?;
    }
    Ok(params)
}

/// Checks a surface shader's file: its `Params`, and that it compiles. Returns its values.
pub fn check_surface(code: &str) -> Result<Vec<Param>, ShaderError> {
    let params = params_of(code)?;
    if find_word(code, "fn shade").is_none() {
        return Err(ShaderError { line: None, column: None, message: "it has no `fn shade(surface: Surface) -> vec4<f32>`".into() });
    }
    validate(&surface_for_checking(code, &params), code)?;
    Ok(params)
}

/// Compiles a composed shader, putting errors at the file's own lines.
fn validate(composed: &Composed, code: &str) -> Result<(), ShaderError> {
    let file_lines = code.matches('\n').count() + 1;
    let place = |location: Option<naga::SourceLocation>| -> (Option<usize>, Option<usize>) {
        match location {
            Some(at) => {
                let line = at.line_number as usize;
                if line > composed.offset && line <= composed.offset + file_lines {
                    (Some(line - composed.offset), Some(at.line_position as usize))
                } else {
                    (None, None)
                }
            }
            None => (None, None),
        }
    };
    let module = naga::front::wgsl::parse_str(&composed.source).map_err(|e| {
        let (line, column) = place(e.location(&composed.source));
        ShaderError { line, column, message: e.message().to_string() }
    })?;
    let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
    validator.validate(&module).map_err(|e| {
        let (line, column) = place(e.location(&composed.source));
        let mut message = chain(e.as_inner());
        if let Some((_, label)) = e.spans().next()
            && !label.is_empty()
        {
            message.push_str(&format!(" ({label})"));
        }
        ShaderError { line, column, message }
    })?;
    Ok(())
}

/// An error and its causes, as one line.
fn chain(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: &str = "struct Params {\n    spread: f32, // = 2.0  How far it bleeds.\n    tint: vec3<f32>, // = [0.1, 0.1, 0.12]\n    strength: f32,\n}\n\nfn effect(pixel: Pixel) -> vec4<f32> {\n    let here = color_at(pixel.uv);\n    return vec4<f32>(mix(here.rgb, to_linear(params.tint), params.strength), here.a);\n}\n";

    #[test]
    fn params_their_defaults_and_packing() {
        let params = params_of(INK).unwrap();
        assert_eq!(params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["spread", "tint", "strength"]);
        assert_eq!(params[0].default, Some(vec![2.0]));
        assert_eq!(params[0].about, "How far it bleeds.");
        assert_eq!(params[1].default, Some(vec![0.1, 0.1, 0.12]));
        assert_eq!(params[2].default, None);

        let values: toml::Table = "spread = 3\ntint = [1.0, 0.5, 0.25]\nshader = \"x.wgsl\"".parse().unwrap();
        let (slots, notes) = pack(&params, &values, "effect.ink", &["shader"]).unwrap();
        assert_eq!(slots[0][0], 3.0);
        assert_eq!(&slots[1][..3], &[1.0, 0.5, 0.25]);
        assert_eq!(notes.len(), 1, "strength has no value: {notes:?}");
        assert!(pack(&params, &"spred = 1".parse().unwrap(), "effect.ink", &[]).unwrap_err().contains("takes spread, tint, strength"));
        assert!(pack(&params, &"tint = [1, 2]".parse().unwrap(), "effect.ink", &[]).unwrap_err().contains("3 numbers"));
    }

    #[test]
    fn a_good_effect_compiles_and_mistakes_point_at_their_line() {
        assert_eq!(check_effect(INK).unwrap().len(), 3);
        let broken = INK.replace("let here = color_at(pixel.uv);", "let here = colour_at(pixel.uv);");
        let error = check_effect(&broken).unwrap_err();
        assert_eq!(error.line, Some(8), "{error}");
        let wrong_type = "struct Params {\n    count: i32,\n}\nfn effect(pixel: Pixel) -> vec4<f32> { return vec4<f32>(1.0); }\n";
        assert_eq!(check_effect(wrong_type).unwrap_err().line, Some(2));
        assert!(check_effect("fn shade(surface: Surface) -> vec4<f32> { return surface.color; }").unwrap_err().message.contains("fn effect"));
    }

    #[test]
    fn a_surface_shader_compiles() {
        let toon = "struct Params {\n    bands: f32, // = 3.0\n}\nfn shade(surface: Surface) -> vec4<f32> {\n    let amount = luminance(surface.light);\n    let banded = ceil(amount * params.bands) / params.bands;\n    return vec4<f32>(surface.color.rgb * banded + surface.glow, surface.color.a);\n}\n";
        assert_eq!(check_surface(toon).unwrap().len(), 1);
        assert_eq!(check_surface(&toon.replace("surface.glow", "surface.glowing")).unwrap_err().line, Some(7));
    }
}
