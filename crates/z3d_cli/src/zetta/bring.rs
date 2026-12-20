//! `z3d zetta import`: brings a model into the game in this folder, from the Zetta 3D library (an
//! asset id, downloaded), a .glb file, or a .glb at an address.
//!
//! The model lands in `assets/models/generated/<name>.glb` (a three.js game: `public/models/
//! generated/`), made ready to place: one new root node wraps the scene so the model is the asked
//! size (its longest side, or its height with --height), stands on the floor (the bottom centre
//! of its bounds at the origin) and faces the asked way. Nothing else in the file changes: only
//! the GLB's JSON chunk is rewritten. A `<name>.gen.toml` beside it says where it came from and
//! how it was made, so it can be traced and made again.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::client::Client;
use super::credentials::{self, Profile};
use super::jobs;
use super::{Out, ZResult, ZettaError, exit};

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const CHUNK_JSON: u32 = 0x4E4F_534A; // "JSON"

#[derive(clap::Args, Clone, Debug)]
pub struct ImportArgs {
    /// What to bring in: a Zetta 3D asset id (or asset:<id>), a .glb or .fbx file (an FBX is
    /// turned into a GLB, its textures put inside), or an https address of either.
    pub source: String,
    /// Its name in the game (letters, digits and dashes; default: its title or file name).
    #[arg(long)]
    pub name: Option<String>,
    /// Its size in metres: the longest side, or the height with --height (default: as it is).
    #[arg(long, value_name = "METRES")]
    pub size: Option<f64>,
    /// --size is its height (for characters and props that stand), not its longest side.
    #[arg(long)]
    pub height: bool,
    /// Turn it about the vertical axis so it faces the right way: `forward` (as it is), `back`,
    /// `left`, `right`, or degrees (counter-clockwise seen from above).
    #[arg(long)]
    pub facing: Option<String>,
    /// Replace a model of the same name.
    #[arg(long)]
    pub force: bool,
    /// A dressed character's outfit config (`.outfit.json`, from the Studio's Outfit tab), when
    /// it isn't found by itself: inside the GLB, beside the file, or in the Zetta 3D library.
    #[arg(long, value_name = "FILE")]
    pub outfit: Option<PathBuf>,
}

/// Which kind of game, and where its models go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub dir: PathBuf,
    pub threejs: bool,
}

impl Game {
    /// The folder models go in, relative to the game.
    pub fn models_folder(&self) -> &'static str {
        if self.threejs { "public/models/generated" } else { "assets/models/generated" }
    }

    /// How the game's code or scene files refer to a model here.
    pub fn usage(&self, name: &str) -> String {
        if self.threejs { format!("new GLTFLoader().loadAsync(\"models/generated/{name}.glb\")") } else { format!("WorldAssetRoot(\"models/generated/{name}.glb#Scene0\")") }
    }
}

/// The game in or above the current folder.
pub fn find_game() -> ZResult<Game> {
    let cwd = std::env::current_dir()?;
    let project = crate::engine::Project::find(&cwd).map_err(|_| {
        ZettaError::new("NOT_A_GAME", format!("{} isn't in a Z3D or three.js game, so there's nowhere to bring the model.", cwd.display())).hint("Run it in a game's folder (one made with `z3d new`), or download the model instead: `z3d zetta asset download <id> --out <folder>`.")
    })?;
    Ok(Game { threejs: crate::threejs::is_game(&project.dir), dir: project.dir })
}

/// `--facing` as degrees.
pub fn facing_degrees(text: &str) -> ZResult<f64> {
    match text.trim().to_ascii_lowercase().as_str() {
        "forward" | "front" | "as-is" => Ok(0.0),
        "back" | "backward" | "around" => Ok(180.0),
        "left" => Ok(90.0),
        "right" => Ok(-90.0),
        other => other.trim_end_matches("deg").parse::<f64>().map_err(|_| ZettaError::usage(format!("--facing {text}: use forward, back, left, right or a number of degrees."))),
    }
}

// --- the GLB ---------------------------------------------------------------------------

/// A GLB split into its JSON and the chunks after it (kept byte for byte).
pub struct Glb {
    pub json: Value,
    pub rest: Vec<u8>,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn parse_glb(bytes: &[u8]) -> ZResult<Glb> {
    let bad = |why: &str| ZettaError::new("INVALID_INPUT", format!("That isn't a usable .glb file: {why}."));
    if u32_at(bytes, 0) != Some(GLB_MAGIC) {
        return Err(bad("it doesn't start with glTF (a .gltf or .obj needs converting: `z3d zetta refine convert <id> --format glb`; an .fbx file is turned into a GLB by itself)"));
    }
    if u32_at(bytes, 4) != Some(2) {
        return Err(bad("it isn't glTF 2.0"));
    }
    let length = u32_at(bytes, 8).ok_or_else(|| bad("its header is cut short"))? as usize;
    if length > bytes.len() {
        return Err(bad("it's shorter than its header says"));
    }
    let json_len = u32_at(bytes, 12).ok_or_else(|| bad("it has no JSON chunk"))? as usize;
    if u32_at(bytes, 16) != Some(CHUNK_JSON) || 20 + json_len > length {
        return Err(bad("its first chunk isn't JSON"));
    }
    let json: Value = serde_json::from_slice(&bytes[20..20 + json_len]).map_err(|e| bad(&format!("its JSON doesn't read ({e})")))?;
    Ok(Glb { json, rest: bytes[20 + json_len..length].to_vec() })
}

pub fn write_glb(glb: &Glb) -> Vec<u8> {
    let mut json = serde_json::to_vec(&glb.json).unwrap_or_default();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + glb.rest.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&glb.rest);
    out
}

type Mat = [f64; 16];

const IDENTITY: Mat = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// a * b, column-major (as glTF stores matrices).
fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut m = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            m[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    m
}

fn nums(value: &Value, n: usize) -> Option<Vec<f64>> {
    let a = value.as_array()?;
    (a.len() == n).then(|| a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect())
}

/// A node's own transform: its matrix, or translation * rotation * scale.
fn local(node: &Value) -> Mat {
    if let Some(m) = nums(&node["matrix"], 16) {
        let mut out = [0.0; 16];
        out.copy_from_slice(&m);
        return out;
    }
    let t = nums(&node["translation"], 3).unwrap_or(vec![0.0; 3]);
    let q = nums(&node["rotation"], 4).unwrap_or(vec![0.0, 0.0, 0.0, 1.0]);
    let s = nums(&node["scale"], 3).unwrap_or(vec![1.0; 3]);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        0.0,
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        0.0,
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ];
    let mut m = r;
    for c in 0..3 {
        for row in 0..3 {
            m[c * 4 + row] *= s[c];
        }
    }
    m[12] = t[0];
    m[13] = t[1];
    m[14] = t[2];
    m
}

fn apply(m: &Mat, p: [f64; 3]) -> [f64; 3] {
    [m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12], m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13], m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]]
}

/// Axis-aligned bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Bounds {
    fn empty() -> Bounds {
        Bounds { min: [f64::INFINITY; 3], max: [f64::NEG_INFINITY; 3] }
    }
    fn add(&mut self, p: [f64; 3]) {
        for i in 0..3 {
            self.min[i] = self.min[i].min(p[i]);
            self.max[i] = self.max[i].max(p[i]);
        }
    }
    fn valid(&self) -> bool {
        (0..3).all(|i| self.min[i].is_finite() && self.max[i].is_finite() && self.max[i] >= self.min[i])
    }
    pub fn size(&self) -> [f64; 3] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1], self.max[2] - self.min[2]]
    }
}

/// The scene's bounds as `around` sees them (the facing turn, before scaling), from every mesh's
/// POSITION accessor min/max through the node transforms.
pub fn scene_bounds(json: &Value, around: &Mat) -> Bounds {
    let mut bounds = Bounds::empty();
    let scene = json["scene"].as_u64().unwrap_or(0) as usize;
    let roots: Vec<usize> = json["scenes"][scene]["nodes"].as_array().map(|a| a.iter().filter_map(|n| n.as_u64().map(|n| n as usize)).collect()).unwrap_or_default();
    let mut stack: Vec<(usize, Mat, usize)> = roots.iter().map(|&n| (n, *around, 0)).collect();
    while let Some((index, parent, depth)) = stack.pop() {
        let node = &json["nodes"][index];
        if node.is_null() || depth > 64 {
            continue;
        }
        let world = mul(&parent, &local(node));
        if let Some(mesh) = node["mesh"].as_u64() {
            for primitive in json["meshes"][mesh as usize]["primitives"].as_array().into_iter().flatten() {
                let Some(accessor) = primitive["attributes"]["POSITION"].as_u64() else { continue };
                let a = &json["accessors"][accessor as usize];
                let (Some(lo), Some(hi)) = (nums(&a["min"], 3), nums(&a["max"], 3)) else { continue };
                for corner in 0..8 {
                    let p = [if corner & 1 == 0 { lo[0] } else { hi[0] }, if corner & 2 == 0 { lo[1] } else { hi[1] }, if corner & 4 == 0 { lo[2] } else { hi[2] }];
                    bounds.add(apply(&world, p));
                }
            }
        }
        for child in node["children"].as_array().into_iter().flatten() {
            if let Some(c) = child.as_u64() {
                stack.push((c as usize, world, depth + 1));
            }
        }
    }
    bounds
}

fn rotation_y(degrees: f64) -> Mat {
    let (s, c) = degrees.to_radians().sin_cos();
    [c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0]
}

/// What normalising did.
#[derive(Clone, Debug, PartialEq)]
pub struct Normalised {
    pub original: Bounds,
    pub scale: f64,
    pub translation: [f64; 3],
    pub facing: f64,
    /// The size after (x, y, z), in metres.
    pub size: [f64; 3],
    pub measured: bool,
}

fn round(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

/// Wraps the scene's roots in one new root that sizes, grounds and turns the model.
pub fn normalise(glb: &mut Glb, size: Option<f64>, by_height: bool, facing: f64, name: &str) -> ZResult<Normalised> {
    let json = &mut glb.json;
    let scene = json["scene"].as_u64().unwrap_or(0) as usize;
    if json["scenes"].as_array().is_none_or(|s| s.len() <= scene) {
        return Err(ZettaError::new("INVALID_INPUT", "That .glb has no scene to place."));
    }
    let original = scene_bounds(json, &IDENTITY);
    let turned = scene_bounds(json, &rotation_y(facing));
    let measured = turned.valid();
    let (scale, translation, final_size) = if measured {
        let extent = turned.size();
        let reference = if by_height { extent[1] } else { extent.iter().cloned().fold(0.0, f64::max) };
        let scale = match size {
            Some(s) if reference > 1e-9 => s / reference,
            _ => 1.0,
        };
        let centre = [(turned.min[0] + turned.max[0]) / 2.0, turned.min[1], (turned.min[2] + turned.max[2]) / 2.0];
        (scale, [round(-scale * centre[0]), round(-scale * centre[1]), round(-scale * centre[2])], [extent[0] * scale, extent[1] * scale, extent[2] * scale])
    } else {
        (1.0, [0.0; 3], [0.0; 3])
    };
    let roots = json["scenes"][scene]["nodes"].clone();
    let mut root = json!({ "name": format!("{name} (z3d import)"), "children": roots });
    if facing.abs() > 1e-9 {
        let half = facing.to_radians() / 2.0;
        root["rotation"] = json!([0.0, round(half.sin()), 0.0, round(half.cos())]);
    }
    if (scale - 1.0).abs() > 1e-12 {
        root["scale"] = json!([round(scale), round(scale), round(scale)]);
    }
    if translation.iter().any(|t| t.abs() > 1e-12) {
        root["translation"] = json!(translation);
    }
    let nodes = json["nodes"].as_array_mut().ok_or_else(|| ZettaError::new("INVALID_INPUT", "That .glb has no nodes."))?;
    nodes.push(root);
    let index = nodes.len() - 1;
    json["scenes"][scene]["nodes"] = json!([index]);
    Ok(Normalised { original, scale, translation, facing, size: final_size.map(round), measured })
}

// --- bringing it in ----------------------------------------------------------------------

/// Where the model came from, for the .gen.toml.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    pub kind: &'static str,
    pub asset_id: Option<u64>,
    pub url: Option<String>,
    pub file: Option<String>,
    pub generation: Option<Value>,
    /// Another service's record of how it was made (`z3d tripo import`, …): the service's id
    /// and its flat fields, written as their own table, e.g. `[tripo]`.
    pub service: Option<(&'static str, Value)>,
    /// A dressed character's outfit config, found with the model (`outfit.rs`).
    pub outfit: Option<super::outfit::Found>,
}

/// Fetches the source's GLB bytes; returns them, where they came from, and a default name.
fn fetch(profile: Option<&str>, source: &str, scratch: &Path, out: Out) -> ZResult<(Vec<u8>, Origin, String)> {
    let id_text = source.strip_prefix("asset:").unwrap_or(source);
    if !id_text.is_empty() && id_text.chars().all(|c| c.is_ascii_digit()) {
        let id: u64 = id_text.parse().map_err(|_| ZettaError::usage(format!("{source} isn't an asset id.")))?;
        let client = Client::connected(profile)?;
        let detail = jobs::get(&client, id)?;
        let generation = detail["generation"].clone();
        match generation["status"].as_str() {
            Some("success") => {}
            Some("failed" | "cancelled") => return Err(jobs::failed(&generation)),
            other => return Err(ZettaError::new("GEN3D_NOT_READY", format!("#{id} isn't finished yet ({}).", other.unwrap_or("?"))).hint(format!("Wait for it: `z3d zetta asset wait {id} --timeout 90s`, then import it."))),
        }
        out.note(&format!("Downloading #{id} from the Zetta 3D library..."));
        let files = jobs::download(&client, &generation, scratch, &["glb".to_string()], true).map_err(|e| {
            if e.code == "NOT_FOUND" { e.hint(format!("Make a GLB of it first: `z3d zetta refine convert {id} --format glb`.")) } else { e }
        })?;
        let path = files.first().and_then(|f| f["path"].as_str()).map(PathBuf::from).ok_or_else(|| ZettaError::new("DOWNLOAD_FAILED", "Nothing was downloaded."))?;
        let bytes = std::fs::read(&path)?;
        let name = generation["title"].as_str().map(jobs::slug).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("asset-{id}"));
        // A dressed character: how its garments' cloth moves is saved beside it.
        let outfit = super::outfit::from_library(&client, &Client::anonymous(Profile::pick(profile)?), id);
        return Ok((bytes, Origin { kind: "zetta", asset_id: Some(id), generation: Some(generation), outfit, ..Origin::default() }, name));
    }
    if source.starts_with("https://") || source.starts_with("http://") {
        let client = Client::anonymous(Profile::pick(profile)?);
        let path = scratch.join("download.glb");
        client.download(source, &path)?;
        let stem = source.split(['?', '#']).next().unwrap_or(source).rsplit('/').next().unwrap_or("model").trim_end_matches(".glb").trim_end_matches(".fbx").to_string();
        let mut bytes = std::fs::read(&path)?;
        if crate::fbx::is_fbx(&bytes) {
            let fbx = scratch.join("download.fbx");
            std::fs::rename(&path, &fbx)?;
            bytes = from_fbx(&fbx, out)?;
        }
        return Ok((bytes, Origin { kind: "url", url: Some(source.to_string()), ..Origin::default() }, jobs::slug(&stem)));
    }
    let path = Path::new(source);
    let mut bytes = std::fs::read(path).map_err(|e| ZettaError::new("FILE_NOT_FOUND", format!("Couldn't read {source}: {e}")))?;
    if crate::fbx::is_fbx(&bytes) {
        bytes = from_fbx(path, out)?;
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "model".into());
    let full = std::fs::canonicalize(path).map(|p| p.display().to_string()).unwrap_or_else(|_| source.to_string());
    let outfit = parse_glb(&bytes).ok().and_then(|glb| super::outfit::beside(path, &glb));
    Ok((bytes, Origin { kind: "file", file: Some(full), outfit, ..Origin::default() }, jobs::slug(&stem)))
}

/// An FBX file as a GLB (`crate::fbx`), saying what came over.
fn from_fbx(path: &Path, out: Out) -> ZResult<Vec<u8>> {
    let converted = crate::fbx::to_glb(path).map_err(|e| ZettaError::new("INVALID_INPUT", format!("Couldn't bring in the FBX: {e}.")))?;
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    out.note(&format!(
        "Turned the FBX into a GLB: {}, {}, {}{}{}.",
        plural(converted.meshes, "mesh", "meshes"),
        plural(converted.materials, "material", "materials"),
        plural(converted.textures, "texture", "textures"),
        if converted.skinned { ", skinned" } else { "" },
        if converted.animations > 0 { format!(", {}", plural(converted.animations, "animation", "animations")) } else { String::new() }
    ));
    for note in &converted.notes {
        out.note(note);
    }
    Ok(converted.glb)
}

fn bounds_table(b: &Bounds) -> toml::Table {
    let mut t = toml::Table::new();
    let arr = |v: [f64; 3]| toml::Value::Array(v.iter().map(|x| toml::Value::Float(round(*x))).collect());
    t.insert("min".into(), arr(b.min));
    t.insert("max".into(), arr(b.max));
    t
}

/// The note written beside an imported model.
pub fn gen_toml(name: &str, origin: &Origin, n: &Normalised, size: Option<f64>, by_height: bool) -> String {
    let mut root = toml::Table::new();
    let mut source = toml::Table::new();
    source.insert("kind".into(), toml::Value::String(origin.kind.into()));
    if let Some(id) = origin.asset_id {
        source.insert("zetta_asset_id".into(), toml::Value::Integer(id as i64));
    }
    if let Some(url) = &origin.url {
        source.insert("url".into(), toml::Value::String(url.clone()));
    }
    if let Some(file) = &origin.file {
        source.insert("file".into(), toml::Value::String(file.clone()));
    }
    root.insert("source".into(), toml::Value::Table(source));
    if let Some(g) = &origin.generation {
        let mut zetta = toml::Table::new();
        let mut put = |key: &str, value: &Value| {
            match value {
                Value::String(s) if !s.is_empty() => zetta.insert(key.into(), toml::Value::String(s.clone())),
                Value::Number(num) if num.is_i64() => zetta.insert(key.into(), toml::Value::Integer(num.as_i64().unwrap_or(0))),
                Value::Array(items) if !items.is_empty() => zetta.insert(key.into(), toml::Value::Array(items.iter().filter_map(|i| i.as_str().map(|s| toml::Value::String(s.into()))).collect())),
                _ => None,
            };
        };
        put("title", &g["title"]);
        put("prompt", &g["inputPrompt"]);
        put("engine", &g["selectedModel"]);
        put("feature", &g["selectedFeature"]);
        put("face_count", &g["faceCount"]);
        put("polygon_type", &g["polygonType"]);
        put("tags", &g["tags"]);
        put("made_at", &g["createdAt"]);
        let pictures: Vec<toml::Value> = g["inputImages"].as_array().into_iter().flatten().filter_map(|i| i["url"].as_str().map(|u| toml::Value::String(u.split('?').next().unwrap_or(u).to_string()))).collect();
        if !pictures.is_empty() {
            zetta.insert("input_pictures".into(), toml::Value::Array(pictures));
        }
        root.insert("zetta".into(), toml::Value::Table(zetta));
    }
    let command = match &origin.service {
        Some((id, fields)) => {
            let mut table = toml::Table::new();
            for (key, value) in fields.as_object().into_iter().flatten() {
                let v = match value {
                    Value::String(s) if !s.is_empty() => toml::Value::String(s.clone()),
                    Value::Number(n) if n.is_i64() => toml::Value::Integer(n.as_i64().unwrap_or(0)),
                    Value::Number(n) => toml::Value::Float(n.as_f64().unwrap_or(0.0)),
                    Value::Bool(b) => toml::Value::Boolean(*b),
                    _ => continue,
                };
                table.insert(key.clone(), v);
            }
            root.insert((*id).into(), toml::Value::Table(table));
            format!("z3d {id} import")
        }
        None => "z3d zetta import".to_string(),
    };
    let mut import = toml::Table::new();
    import.insert("name".into(), toml::Value::String(name.into()));
    import.insert("imported_at".into(), toml::Value::String(credentials::now_rfc3339()));
    import.insert("made_with".into(), toml::Value::String(format!("{command} (z3d {})", env!("CARGO_PKG_VERSION"))));
    if let Some(s) = size {
        import.insert("size_metres".into(), toml::Value::Float(s));
        import.insert("size_is".into(), toml::Value::String(if by_height { "height" } else { "longest side" }.into()));
    }
    import.insert("scale".into(), toml::Value::Float(round(n.scale)));
    import.insert("translation".into(), toml::Value::Array(n.translation.iter().map(|t| toml::Value::Float(*t)).collect()));
    import.insert("facing_degrees".into(), toml::Value::Float(n.facing));
    import.insert("size_after".into(), toml::Value::Array(n.size.iter().map(|t| toml::Value::Float(*t)).collect()));
    if n.measured {
        import.insert("original_bounds".into(), toml::Value::Table(bounds_table(&n.original)));
    } else {
        import.insert("note".into(), toml::Value::String("Its bounds couldn't be measured (no POSITION min/max), so it was left at its own scale and position.".into()));
    }
    root.insert("import".into(), toml::Value::Table(import));
    format!("# How this model was made and brought into the game (written by `{command}`).\n{}", toml::to_string(&root).unwrap_or_default())
}

fn check_placing(args: &ImportArgs) -> ZResult<f64> {
    if let Some(size) = args.size
        && (!size.is_finite() || size <= 0.0)
    {
        return Err(ZettaError::usage("--size is a length in metres, above 0."));
    }
    if args.height && args.size.is_none() {
        return Err(ZettaError::usage("--height says what --size measures; give --size too."));
    }
    Ok(args.facing.as_deref().map(facing_degrees).transpose()?.unwrap_or(0.0))
}

/// Brings `args.source` into `game`.
pub fn import_into(game: &Game, profile: Option<&str>, args: &ImportArgs, out: Out) -> ZResult<Value> {
    check_placing(args)?;
    let scratch = game.dir.join(".z3d").join("zetta-import");
    std::fs::create_dir_all(&scratch)?;
    let fetched = fetch(profile, &args.source, &scratch, out);
    let (bytes, origin, default_name) = match fetched {
        Ok(f) => f,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&scratch);
            return Err(e);
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    place(game, &bytes, &origin, default_name, args)
}

/// Brings a GLB already fetched (`bytes`, with where it came from) into `game`: sized,
/// grounded, turned, with its `.gen.toml`. `args.source` isn't read; another service's import
/// (`z3d tripo import`, …) downloads the model itself and passes it here.
pub fn place(game: &Game, bytes: &[u8], origin: &Origin, default_name: String, args: &ImportArgs) -> ZResult<Value> {
    let facing = check_placing(args)?;
    let name = args.name.as_deref().map(jobs::slug).filter(|s| !s.is_empty()).unwrap_or_else(|| if default_name.is_empty() { "model".into() } else { default_name });
    let folder = game.dir.join(game.models_folder());
    let target = folder.join(format!("{name}.glb"));
    if target.exists() && !args.force {
        return Err(ZettaError::new("CONFLICT", format!("{}/{name}.glb is already there.", game.models_folder())).hint("Pick another --name, or replace it with --force."));
    }
    let mut glb = parse_glb(bytes)?;
    // A dressed character's outfit: the one asked for, the one found with it, or the one inside it.
    let mut outfit = match &args.outfit {
        Some(path) => {
            let config: Value = std::fs::read(path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .filter(super::outfit::is_outfit)
                .ok_or_else(|| ZettaError::new("INVALID_INPUT", format!("{} isn't an outfit config (a zetta-outfit .outfit.json from the Studio's Outfit tab).", path.display())))?;
            Some(super::outfit::Found { config, from: path.display().to_string() })
        }
        None => origin.outfit.clone().or_else(|| super::outfit::embedded(&glb).map(|config| super::outfit::Found { config, from: "the model itself".into() })),
    };
    let n = normalise(&mut glb, args.size, args.height, facing, &name)?;
    // Measured for the model as it's now placed, and put inside it: both engines' games read it there.
    if let Some(found) = &mut outfit {
        super::outfit::rescale(&mut found.config, n.scale, n.translation[1]);
        super::outfit::embed(&mut glb, &found.config);
    }
    std::fs::create_dir_all(&folder)?;
    std::fs::write(&target, write_glb(&glb))?;
    let note = folder.join(format!("{name}.gen.toml"));
    std::fs::write(&note, gen_toml(&name, origin, &n, args.size, args.height))?;
    let outfit_file = format!("{}/{name}.outfit.json", game.models_folder());
    if let Some(found) = &outfit {
        std::fs::write(folder.join(format!("{name}.outfit.json")), serde_json::to_string_pretty(&found.config).unwrap_or_default())?;
    }
    let relative = format!("{}/{name}.glb", game.models_folder());
    Ok(json!({
        "imported": true,
        "engine": if game.threejs { "threejs" } else { "z3d" },
        "name": name,
        "path": relative,
        "note": format!("{}/{name}.gen.toml", game.models_folder()),
        "source": { "kind": origin.kind, "assetId": origin.asset_id, "url": origin.url, "file": origin.file },
        "scale": round(n.scale),
        "facingDegrees": n.facing,
        "sizeAfter": n.size,
        "measured": n.measured,
        "use": game.usage(&name),
        "outfit": outfit.as_ref().map(|f| json!({ "from": f.from, "cloths": super::outfit::cloths(&f.config), "file": outfit_file })),
    }))
}

/// `z3d zetta import`.
pub fn run(profile: Option<&str>, args: ImportArgs, out: Out) -> ZResult<u8> {
    let game = find_game()?;
    let v = import_into(&game, profile, &args, out)?;
    out.result(&v, || {
        let size = v["sizeAfter"].as_array().map(|s| s.iter().map(|x| format!("{:.2}", x.as_f64().unwrap_or(0.0))).collect::<Vec<_>>().join(" x ")).unwrap_or_default();
        let mut text = format!("Brought {} into {} ({size} m, standing on the floor).", v["name"].as_str().unwrap_or(""), v["path"].as_str().unwrap_or(""));
        if v["measured"] == false {
            text.push_str(" Its bounds couldn't be measured, so it keeps its own scale and position.");
        }
        if let Some(outfit) = v["outfit"].as_object() {
            let cloths = outfit["cloths"].as_u64().unwrap_or(0);
            text.push_str(&format!(
                "\nIts outfit (from {}) is inside it: {} cloth garment{}, moved by Zetta's own solver as soon as it's spawned. A copy is at {}.",
                outfit["from"].as_str().unwrap_or("?"),
                cloths,
                if cloths == 1 { "" } else { "s" },
                outfit["file"].as_str().unwrap_or("")
            ));
        }
        text.push_str(&format!("\nUse it: {}", v["use"].as_str().unwrap_or("")));
        text
    });
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small GLB: one mesh whose POSITION bounds are (-1,0,-0.5)..(1,4,0.5), on a node moved up 1.
    fn sample() -> Vec<u8> {
        let json = json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Body", "mesh": 0, "translation": [0.0, 1.0, 0.0] }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-1.0, 0.0, -0.5], "max": [1.0, 4.0, 0.5] }],
            "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
            "buffers": [{ "byteLength": 36 }],
        });
        let mut bin_chunk = Vec::new();
        bin_chunk.extend_from_slice(&36u32.to_le_bytes());
        bin_chunk.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        bin_chunk.extend_from_slice(&[7u8; 36]);
        write_glb(&Glb { json, rest: bin_chunk })
    }

    fn check_glb(bytes: &[u8]) {
        assert_eq!(u32_at(bytes, 0), Some(GLB_MAGIC));
        assert_eq!(u32_at(bytes, 8).unwrap() as usize, bytes.len(), "header length");
        let json_len = u32_at(bytes, 12).unwrap() as usize;
        assert_eq!(json_len % 4, 0, "JSON chunk padded to 4");
        let bin_at = 20 + json_len;
        assert_eq!(u32_at(bytes, bin_at), Some(36));
        assert_eq!(&bytes[bin_at + 8..bin_at + 44], &[7u8; 36], "the binary chunk is untouched");
    }

    #[test]
    fn the_model_is_sized_grounded_and_wrapped_in_one_root() {
        let original = sample();
        check_glb(&original);
        let mut glb = parse_glb(&original).unwrap();
        let n = normalise(&mut glb, Some(2.0), false, 0.0, "hero").unwrap();
        // World bounds (-1,1,-0.5)..(1,5,0.5): longest side 4 m, so half size; bottom centre (0,1,0).
        assert_eq!(n.original, Bounds { min: [-1.0, 1.0, -0.5], max: [1.0, 5.0, 0.5] });
        assert_eq!((n.scale, n.translation, n.size), (0.5, [0.0, -0.5, 0.0], [1.0, 2.0, 0.5]));
        let root = &glb.json["nodes"][1];
        assert_eq!((root["children"].clone(), root["scale"].clone(), root["translation"].clone()), (json!([0]), json!([0.5, 0.5, 0.5]), json!([0.0, -0.5, 0.0])));
        assert_eq!(glb.json["scenes"][0]["nodes"], json!([1]));
        let written = write_glb(&glb);
        check_glb(&written);
        // Measured again, it stands on the floor at the asked size.
        let again = parse_glb(&written).unwrap();
        let b = scene_bounds(&again.json, &IDENTITY);
        assert!((b.min[1]).abs() < 1e-9 && (b.size()[1] - 2.0).abs() < 1e-9, "{b:?}");
    }

    #[test]
    fn height_and_facing() {
        let mut glb = parse_glb(&sample()).unwrap();
        let n = normalise(&mut glb, Some(1.0), true, 0.0, "x").unwrap();
        assert_eq!(n.scale, 0.25);
        let mut turned = parse_glb(&sample()).unwrap();
        let n = normalise(&mut turned, Some(2.0), false, 90.0, "x").unwrap();
        // A quarter turn swaps x and z: 1 m deep, 2 m wide becomes 2 m deep.
        assert!((n.size[0] - 0.5).abs() < 1e-6 && (n.size[2] - 1.0).abs() < 1e-6, "{:?}", n.size);
        assert!(turned.json["nodes"][1]["rotation"][1].as_f64().unwrap() > 0.7);
        assert_eq!(facing_degrees("back").unwrap(), 180.0);
        assert!(facing_degrees("upside").is_err());
        assert!(parse_glb(b"o cube\nv 0 0 0\n").is_err());
    }

    #[test]
    fn a_local_file_lands_in_the_game_with_its_note() {
        let dir = std::env::temp_dir().join(format!("z3d-zetta-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("public")).unwrap();
        let file = dir.join("Wooden Chest.glb");
        std::fs::write(&file, sample()).unwrap();
        let game = Game { dir: dir.clone(), threejs: true };
        let args = ImportArgs { source: file.display().to_string(), name: None, size: Some(1.0), height: true, facing: None, force: false, outfit: None };
        let v = import_into(&game, None, &args, Out { json: true }).unwrap();
        assert_eq!((v["path"].as_str(), v["use"].as_str()), (Some("public/models/generated/wooden-chest.glb"), Some("new GLTFLoader().loadAsync(\"models/generated/wooden-chest.glb\")")));
        check_glb(&std::fs::read(dir.join("public/models/generated/wooden-chest.glb")).unwrap());
        let note: toml::Table = std::fs::read_to_string(dir.join("public/models/generated/wooden-chest.gen.toml")).unwrap().parse().unwrap();
        assert_eq!(note["source"]["kind"].as_str(), Some("file"));
        assert_eq!(note["import"]["scale"].as_float(), Some(0.25));
        assert_eq!(note["import"]["size_is"].as_str(), Some("height"));
        // A second import of the same name needs --force.
        assert_eq!(import_into(&game, None, &args, Out { json: true }).unwrap_err().code, "CONFLICT");
        let z3d = Game { dir: dir.clone(), threejs: false };
        assert_eq!(z3d.usage("hero"), "WorldAssetRoot(\"models/generated/hero.glb#Scene0\")");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
