//! The node catalogue: every kind of step, what it takes and gives, and its settings in the
//! recipe's friendly words. Each setting names the editor `settings` key it's stored under (`key`)
//! and, for a choice, the value stored for each friendly one (`raw`), so a recipe can say
//! `quality: high` where the graph holds `high-res`. Mirrors the SDK's `catalogue.ts` (and so the
//! backend's `NODE_SPECS` and the editor's palette), descriptions included: `pipeline schema` shows
//! them to agents.

use std::sync::OnceLock;

use serde_json::{Value, json};

use super::PART_HANDLE_PREFIX;

/// Every kind, in the SDK's order.
pub const ALL_NODE_KINDS: [&str; 20] = [
    "seed_picture",
    "seed_model",
    "seed_views",
    "remove_background",
    "ai_edit",
    "draw_views",
    "isolate_parts",
    "generate_3d",
    "generate_smart_3d",
    "generate_3d_multiview",
    "generate_smart_3d_multiview",
    "generate_splat",
    "retopology",
    "segmentation",
    "smart_segmentation",
    "texture",
    "texture_multiview",
    "smart_uv",
    "rigging",
    "export",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SettingType {
    String,
    Text,
    Integer,
    Boolean,
    Enum,
    EnumList,
    StringList,
    Picture,
    ViewSet,
}

impl SettingType {
    pub fn name(self) -> &'static str {
        match self {
            SettingType::String => "string",
            SettingType::Text => "text",
            SettingType::Integer => "integer",
            SettingType::Boolean => "boolean",
            SettingType::Enum => "enum",
            SettingType::EnumList => "enum-list",
            SettingType::StringList => "string-list",
            SettingType::Picture => "picture",
            SettingType::ViewSet => "view-set",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Choice {
    /// The friendly value a recipe writes.
    pub value: &'static str,
    /// The value stored in the graph's settings, when it differs.
    pub raw: Option<&'static str>,
    pub label: &'static str,
    pub description: Option<&'static str>,
    /// Other spellings accepted on input (any case).
    pub aliases: &'static [&'static str],
    /// Still read, but no longer offered: the engine was retired.
    pub retired: bool,
}

impl Choice {
    pub fn stored(&self) -> &'static str {
        self.raw.unwrap_or(self.value)
    }
}

#[derive(Clone, Debug)]
pub struct SettingSpec {
    /// The friendly name a recipe writes.
    pub name: &'static str,
    /// The editor settings key it is stored under.
    pub key: &'static str,
    pub kind: SettingType,
    pub description: &'static str,
    /// The friendly default; none for a setting whose default follows others (`derived`).
    pub default: Option<Value>,
    pub choices: Vec<Choice>,
    /// `null` is allowed and means "not chosen".
    pub nullable: bool,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub max_length: Option<usize>,
    pub max_items: Option<usize>,
    /// Stored as a string holding the number (the generation's polygon count).
    pub raw_as_string: bool,
    /// Its default follows other settings.
    pub derived: bool,
}

impl SettingSpec {
    fn new(name: &'static str, key: &'static str, kind: SettingType, description: &'static str) -> SettingSpec {
        SettingSpec { name, key, kind, description, default: None, choices: Vec::new(), nullable: false, min: None, max: None, max_length: None, max_items: None, raw_as_string: false, derived: false }
    }

    fn with_default(mut self, value: Value) -> Self {
        self.default = Some(value);
        self
    }

    fn choices(mut self, choices: Vec<Choice>) -> Self {
        self.choices = choices;
        self
    }

    fn nullable(mut self) -> Self {
        self.nullable = true;
        self
    }

    fn range(mut self, min: Option<i64>, max: Option<i64>) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    fn max_length(mut self, n: usize) -> Self {
        self.max_length = Some(n);
        self
    }

    /// The setting as `pipeline schema` lists it.
    pub fn to_value(&self) -> Value {
        let mut v = json!({ "name": self.name, "key": self.key, "type": self.kind.name(), "description": self.description });
        if let Some(d) = &self.default {
            v["default"] = d.clone();
        }
        if !self.choices.is_empty() {
            v["choices"] = Value::Array(
                self.choices
                    .iter()
                    .map(|c| {
                        let mut o = json!({ "value": c.value, "label": c.label });
                        if let Some(r) = c.raw {
                            o["raw"] = json!(r);
                        }
                        if let Some(d) = c.description {
                            o["description"] = json!(d);
                        }
                        if !c.aliases.is_empty() {
                            o["aliases"] = json!(c.aliases);
                        }
                        if c.retired {
                            o["retired"] = json!(true);
                        }
                        o
                    })
                    .collect(),
            );
        }
        for (key, on) in [("nullable", self.nullable), ("rawAsString", self.raw_as_string), ("derived", self.derived)] {
            if on {
                v[key] = json!(true);
            }
        }
        if let Some(n) = self.min {
            v["min"] = json!(n);
        }
        if let Some(n) = self.max {
            v["max"] = json!(n);
        }
        if let Some(n) = self.max_length {
            v["maxLength"] = json!(n);
        }
        if let Some(n) = self.max_items {
            v["maxItems"] = json!(n);
        }
        v
    }
}

#[derive(Clone, Debug)]
pub struct InputPort {
    pub handle: &'static str,
    pub label: &'static str,
    pub accepts: &'static [&'static str],
    pub required: bool,
    /// Still accepted by the server, but no longer offered by the editor.
    pub legacy: bool,
}

#[derive(Clone, Debug)]
pub struct OutputPort {
    pub handle: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    pub description: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct KindSpec {
    pub kind: &'static str,
    pub label: &'static str,
    pub description: String,
    /// seed, picture, make, refine or output.
    pub group: &'static str,
    pub offered: bool,
    pub legacy: bool,
    pub three_d: bool,
    /// The step's tool has engines, and the step must name one.
    pub engine_choice: bool,
    pub early_access: bool,
    pub inputs: Vec<InputPort>,
    pub outputs: Vec<OutputPort>,
    /// Isolate Parts' per-part outputs, `part:<key>`: (prefix, type, description).
    pub dynamic_outputs: Option<(&'static str, &'static str, &'static str)>,
    pub settings: Vec<SettingSpec>,
    /// seed, always, when-asked or none; and how.
    pub run_input: (&'static str, String),
}

impl KindSpec {
    /// The kind as `pipeline schema` lists it.
    pub fn to_value(&self) -> Value {
        let mut v = json!({
            "kind": self.kind,
            "label": self.label,
            "description": self.description,
            "group": self.group,
            "offered": self.offered,
            "legacy": self.legacy,
            "threeD": self.three_d,
            "engineChoice": self.engine_choice,
            "inputs": self.inputs.iter().map(|i| {
                let mut o = json!({ "handle": i.handle, "label": i.label, "accepts": i.accepts, "required": i.required });
                if i.legacy {
                    o["legacy"] = json!(true);
                }
                o
            }).collect::<Vec<_>>(),
            "outputs": self.outputs.iter().map(|o| {
                let mut x = json!({ "handle": o.handle, "label": o.label, "type": o.kind });
                if let Some(d) = o.description {
                    x["description"] = json!(d);
                }
                x
            }).collect::<Vec<_>>(),
            "settings": self.settings.iter().map(SettingSpec::to_value).collect::<Vec<_>>(),
            "runInput": { "kind": self.run_input.0, "description": self.run_input.1 },
        });
        if self.early_access {
            v["earlyAccess"] = json!(true);
        }
        if let Some((prefix, kind, description)) = self.dynamic_outputs {
            v["dynamicOutputs"] = json!({ "prefix": prefix, "type": kind, "description": description });
        }
        v
    }
}

/* ------------------------------------------------------------------------------ choices */

fn choice(value: &'static str, label: &'static str) -> Choice {
    Choice { value, raw: None, label, description: None, aliases: &[], retired: false }
}

impl Choice {
    fn raw(mut self, raw: &'static str) -> Self {
        self.raw = Some(raw);
        self
    }

    fn about(mut self, description: &'static str) -> Self {
        self.description = Some(description);
        self
    }

    fn aka(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    fn retired(mut self) -> Self {
        self.retired = true;
        self
    }
}

fn boolean(name: &'static str, description: &'static str, default: bool) -> SettingSpec {
    boolean_at(name, description, default, name)
}

fn boolean_at(name: &'static str, description: &'static str, default: bool, key: &'static str) -> SettingSpec {
    SettingSpec::new(name, key, SettingType::Boolean, description).with_default(json!(default))
}

fn image_engine() -> SettingSpec {
    SettingSpec::new("imageEngine", "model", SettingType::String, "The image engine id, one of those the Image Studio offers. Omit (or null) for the account’s default.").nullable().with_default(Value::Null).max_length(120)
}

fn polygon_types() -> Vec<Choice> {
    vec![choice("triangle", "Triangles").aka(&["triangles", "tri", "tris"]), choice("quad", "Quads").raw("quadrilateral").aka(&["quads", "quadrilateral"])]
}

fn generate_settings(engines: Vec<Choice>, default_engine: &'static str) -> Vec<SettingSpec> {
    let mut polygon_count = SettingSpec::new(
        "polygonCount",
        "polygonCount",
        SettingType::Integer,
        "The polygon budget. Omit to use the rung’s preset. A count other than the preset is a paid extra. Bounds: Zetta N2.5 per rung (low 1,000–20,000, high 1,000–1,000,000, ultra 1,000–2,000,000; quads 500–10,000 / 1,000–150,000); Zetta Np1 48–20,000; Zetta Np1.5 48–50,000 (quads 48–25,000).",
    )
    .range(Some(1), None);
    polygon_count.raw_as_string = true;
    polygon_count.derived = true;
    vec![
        SettingSpec::new("engine", "model", SettingType::Enum, "The engine that makes the mesh.").choices(engines).with_default(json!(default_engine)),
        SettingSpec::new("quality", "quality", SettingType::Enum, "The mesh density rung. Choosing a rung fills the polygon count with its preset (the rung’s maximum on Zetta N2.5).").with_default(json!("high")).choices(vec![
            choice("low", "Low-poly").raw("low-poly").aka(&["low-poly", "lowpoly"]).about("A low-poly mesh. Not on the Np engines, which build to a face budget (it becomes high)."),
            choice("high", "High-Res").raw("high-res").aka(&["high-res", "highres"]).about("The usual density."),
            choice("ultra", "Ultra").about("The densest mesh; on Zetta N2.5 a paid extra."),
        ]),
        SettingSpec::new("output", "output", SettingType::Enum, "A textured mesh or bare geometry.")
            .with_default(json!("textured"))
            .choices(vec![choice("textured", "Textured"), choice("geometry", "Geometry").aka(&["geometry_only", "untextured"]).about("A bare mesh, no texture.")]),
        boolean_at("pbr", "PBR materials (a paid extra). Textured output only.", true, "pbrMaterials"),
        polygon_count,
        SettingSpec::new("polygonType", "polygonType", SettingType::Enum, "Triangles or quads. Zetta Np1 has triangles only.").with_default(json!("triangle")).choices(polygon_types()),
        boolean("removeBackground", "Cut the subject out of its background before generating.", true),
        SettingSpec::new("textureQuality", "textureQuality", SettingType::Enum, "The texture’s quality band. Textured output only.").with_default(json!("standard")).choices(vec![
            choice("standard", "Standard"),
            choice("detailed", "Detailed").aka(&["hd"]).about("Sharper textures (a paid extra)."),
            choice("extreme", "8K").aka(&["8k"]).about("The sharpest textures (a paid extra). Np engines only; elsewhere it becomes detailed."),
        ]),
        boolean("segmentParts", "A mesh that arrives split into editable parts (a paid extra, Zetta N2.5). Forces geometry output and triangles; not on the low rung.", false),
        boolean("realWorldScale", "Scale to real-world metres. Engines with tuning options only.", false),
        SettingSpec::new("textureAlignment", "textureAlignment", SettingType::Enum, "When the picture and the mesh disagree, which the texture follows.")
            .with_default(json!("mesh"))
            .choices(vec![choice("mesh", "Fit texture to mesh").raw("geometry").aka(&["geometry"]), choice("picture", "Fit texture to picture").raw("original_image").aka(&["original_image", "image"])]),
        boolean("delight", "Strip the picture’s baked-in lighting before it becomes a texture.", false),
        SettingSpec::new("availability", "availability", SettingType::Enum, "Who can see the finished model. Omit (or null) for the account’s default.").nullable().with_default(Value::Null).choices(vec![choice("private", "Private"), choice("public", "Public")]),
        boolean("autofixImage", "Pre-clean the picture before reconstructing. Slower.", false),
        boolean("compressGeometry", "Compress the geometry for a smaller file.", false),
        boolean("exportUv", "Unwrap UVs during generation. Off is faster and smaller.", true),
        SettingSpec::new("title", "title", SettingType::String, "What the model is called. Empty: named after the run’s seed.").with_default(json!("")).max_length(200),
    ]
}

fn segment_settings(default_mode: &'static str) -> Vec<SettingSpec> {
    vec![
        SettingSpec::new("mode", "mode", SettingType::Enum, "Which segmentation runs.").with_default(json!(default_mode)).choices(vec![
            choice("segment", "Segment").about("Splits the model you have into named parts."),
            choice("smart", "Smart Segment").about("Rebuilds as it splits, for cleaner parts on a rough or incomplete mesh."),
        ]),
        SettingSpec::new("granularity", "granularity", SettingType::Enum, "How finely it splits.").with_default(json!("balanced")).choices(vec![
            choice("simple", "Few parts").aka(&["few"]).about("Broad, obvious divisions."),
            choice("balanced", "Balanced"),
            choice("detailed", "Max parts").aka(&["max"]).about("Finer, smaller pieces."),
        ]),
        boolean("splitByConnectivity", "Split disconnected pieces apart. Segment mode only.", true),
        SettingSpec::new("hint", "hint", SettingType::Text, "Smart mode only: what the thing is, so the parts can be named.").with_default(json!("")).max_length(500),
    ]
}

fn mesh_in() -> Vec<InputPort> {
    vec![InputPort { handle: "in", label: "Model", accepts: &["mesh"], required: true, legacy: false }]
}

fn picture_in() -> Vec<InputPort> {
    vec![InputPort { handle: "in", label: "Picture", accepts: &["picture"], required: true, legacy: false }]
}

fn views_in() -> Vec<InputPort> {
    vec![InputPort { handle: "in", label: "Views", accepts: &["views"], required: true, legacy: false }]
}

fn out(label: &'static str, kind: &'static str) -> Vec<OutputPort> {
    vec![OutputPort { handle: "out", label, kind, description: None }]
}

fn no_run_input() -> (&'static str, String) {
    ("none", "Everything it needs is in the recipe.".into())
}

fn generate_engines() -> Vec<Choice> {
    vec![
        choice("n1", "Zetta N1").retired().about("Retired: the server refuses it, so the step fails when it runs. Use n25."),
        choice("n25", "Zetta N2.5").about("The highest quality of mesh and texture."),
    ]
}

fn smart_engines() -> Vec<Choice> {
    vec![choice("np1", "Zetta Np1").about("Clean topology, balanced quality."), choice("np15", "Zetta Np1.5").about("Clean topology, quad native.")]
}

fn texture_tier() -> SettingSpec {
    SettingSpec::new("tier", "tier", SettingType::Enum, "The texture tier — each is priced on its own.").with_default(json!("standard")).choices(vec![
        choice("standard", "Standard").raw("retexture").aka(&["retexture", "2k"]).about("2K textures."),
        choice("detailed", "Detailed").raw("retexture_hd").aka(&["retexture_hd", "hd", "4k"]).about("4K textures."),
        choice("8k", "8K").raw("retexture_8k").aka(&["retexture_8k", "extreme"]).about("8K textures."),
    ])
}

fn texture_finish() -> Vec<SettingSpec> {
    vec![
        SettingSpec::new("alignment", "alignment", SettingType::Enum, "When the picture and the mesh disagree, which the texture follows.")
            .with_default(json!("picture"))
            .choices(vec![choice("picture", "Fit texture to picture").raw("original_image").aka(&["original_image", "image"]), choice("mesh", "Fit texture to mesh").raw("geometry").aka(&["geometry"])]),
        boolean("bake", "Bake the result into the textures.", true),
        boolean("pbr", "PBR materials (free on a retexture).", true),
        boolean("fast", "The standard tier’s faster setting.", false),
        boolean("delight", "Strip the reference’s baked-in lighting.", true),
    ]
}

#[allow(clippy::too_many_arguments)]
fn kind(kind: &'static str, label: &'static str, description: &str, group: &'static str, three_d: bool, engine_choice: bool, inputs: Vec<InputPort>, outputs: Vec<OutputPort>, settings: Vec<SettingSpec>, run_input: (&'static str, String)) -> KindSpec {
    KindSpec { kind, label, description: description.to_string(), group, offered: true, legacy: false, three_d, engine_choice, early_access: false, inputs, outputs, dynamic_outputs: None, settings, run_input }
}

fn legacy(mut spec: KindSpec) -> KindSpec {
    spec.offered = false;
    spec.legacy = true;
    spec
}

fn build() -> Vec<KindSpec> {
    let mut isolate = kind(
        "isolate_parts",
        "Isolate parts",
        "Splits a picture into its parts — the character, the weapon, the shield — each drawn on its own. Wire `character` for the subject alone (re-posed, hands empty), `each` to run what follows once per part, or `part:<key>` for one part. In Manual mode a run stops for the user to confirm the parts.",
        "picture",
        false,
        false,
        picture_in(),
        vec![
            OutputPort { handle: "character", label: "Character", kind: "picture", description: Some("The subject alone, re-posed, with its held items taken out.") },
            OutputPort { handle: "each", label: "Each part", kind: "picture", description: Some("Runs the steps that follow once per isolated part.") },
        ],
        vec![
            boolean("identify", "Read the picture first to find its parts. Off: isolate only extraParts.", true),
            SettingSpec::new("sensitivity", "sensitivity", SettingType::Enum, "How many parts it finds.").with_default(json!("low")).choices(vec![
                choice("low", "Low").about("The whole character and each thing it holds. Anything not humanoid: its main body and what is attached."),
                choice("medium", "Medium").about("Also the head and hands; for anything else, its major parts (wheels, doors, wings, a tail)."),
                choice("high", "High").about("Everything it can tell apart."),
            ]),
            SettingSpec::new("maxParts", "maxParts", SettingType::Integer, "The most parts it isolates. Held items come first, then typed ones, then the rest.").with_default(json!(6)).range(Some(1), Some(16)),
            SettingSpec::new("pose", "pose", SettingType::Enum, "The pose a humanoid character is redrawn in.").with_default(json!("t")).choices(vec![choice("t", "T-pose").aka(&["t-pose", "tpose"]), choice("a", "A-pose").aka(&["a-pose", "apose"])]),
            {
                let mut s = SettingSpec::new("extraParts", "extraParts", SettingType::StringList, "Parts to isolate whatever the picture shows, e.g. [\"sword\", \"shield\"].").with_default(json!([])).max_length(80);
                s.max_items = Some(16);
                s
            },
            image_engine(),
        ],
        no_run_input(),
    );
    isolate.dynamic_outputs = Some((PART_HANDLE_PREFIX, "picture", "One identified part, by key (a lowercase label with dashes: `part:sword`, `part:kite-shield`)."));

    let mut splat = legacy(kind(
        "generate_splat",
        "Generate Splat",
        "A splat object or environment from a picture. No longer offered; graphs that have one still run (early access).",
        "make",
        true,
        true,
        picture_in(),
        out("Splat", "splat"),
        vec![
            SettingSpec::new("subject", "subject", SettingType::Enum, "What the picture is of.").with_default(json!("object")).choices(vec![choice("object", "Object"), choice("environment", "Environment")]),
            SettingSpec::new("engine", "engine", SettingType::Enum, "The splat engine.").with_default(json!("n25")).choices(vec![
                choice("n25", "Zetta Splat"),
                choice("zs2", "Zetta Splat 2").about("A whole world from one picture."),
                choice("zs21", "Zetta Splat 2.1").about("A larger world from one picture."),
            ]),
            boolean("removeBackground", "Cut the object out first (an object on Zetta Splat only).", true),
            SettingSpec::new("ratio", "ratio", SettingType::Enum, "An environment’s frame.").with_default(json!("16:9")).choices(["16:9", "21:9", "3:2", "4:3", "1:1"].into_iter().map(|v| choice(v, v)).collect()),
            SettingSpec::new("resolution", "resolution", SettingType::Enum, "An environment picture’s resolution.").with_default(json!("1K")).choices(["1K", "2K", "4K"].into_iter().map(|v| choice(v, v)).collect()),
            SettingSpec::new("title", "title", SettingType::String, "What the splat is called. Empty: named after the run’s seed.").with_default(json!("")).max_length(200),
        ],
        no_run_input(),
    ));
    splat.early_access = true;

    vec![
        kind(
            "seed_picture",
            "Picture seed",
            "The picture the pipeline starts from. The pipeline keeps no picture: each run chooses its own.",
            "seed",
            false,
            false,
            vec![],
            out("Picture", "picture"),
            vec![],
            ("seed", "Each run is given its picture: an upload ({uploadKey, name}) or an Image library picture ({gen2dPostId}).".into()),
        ),
        kind("seed_model", "Model seed", "A model from the 3D library the pipeline starts from. Each run chooses its own.", "seed", false, false, vec![], out("Model", "mesh"), vec![], ("seed", "Each run is given its model ({gen3dPostId}).".into())),
        kind(
            "seed_views",
            "Multi-view seed",
            "Pictures of each side — front, back, left, right — the pipeline starts from, for a multi-view generation. The pipeline keeps no pictures: each run gives its own set, the front at least.",
            "seed",
            false,
            false,
            vec![],
            out("Views", "views"),
            vec![],
            ("seed", "Each run is given its pictures of each side: { views: [{ viewType: front|back|left|right, uploadKey | gen2dPostId, name? }], name? } — a front one at least, each side once.".into()),
        ),
        kind("remove_background", "Remove background", "Cuts the subject out of its background. Free.", "picture", false, false, picture_in(), out("Picture", "picture"), vec![], no_run_input()),
        kind(
            "ai_edit",
            "AI edit",
            "Changes the picture by an instruction. Needs a plan that includes image editing.",
            "picture",
            false,
            false,
            picture_in(),
            out("Picture", "picture"),
            vec![
                SettingSpec::new("prompt", "prompt", SettingType::Text, "How to change the picture, e.g. \"Make the armour gold, keep everything else\". Required unless askAtRun.").with_default(json!("")).max_length(4000),
                boolean("askAtRun", "Set on each run: every run gives its own instruction before it starts.", false),
                image_engine(),
                boolean("for3D", "Frame it for 3D: one object, centred, plain background.", true),
            ],
            ("when-asked", "With askAtRun on, each run is given its own instruction before it starts (a draft run asks for it).".into()),
        ),
        kind(
            "draw_views",
            "Draw views",
            "Draws the back and sides from one picture (the incoming picture is the front), for a multi-view step: generate_3d_multiview, generate_smart_3d_multiview, or texture_multiview’s views.",
            "picture",
            false,
            false,
            picture_in(),
            out("Views", "views"),
            vec![SettingSpec::new("views", "views", SettingType::EnumList, "The angles to draw besides the front.").with_default(json!(["back", "left", "right"])).choices(vec![choice("back", "Back"), choice("left", "Left"), choice("right", "Right")])],
            no_run_input(),
        ),
        isolate,
        kind(
            "generate_3d",
            "Generate 3D",
            "A model from one picture. For pictures of each side (a Multi-view seed or Draw views), use generate_3d_multiview.",
            "make",
            true,
            true,
            picture_in(),
            out("Model", "mesh"),
            generate_settings(generate_engines(), "n25"),
            no_run_input(),
        ),
        kind(
            "generate_smart_3d",
            "Generate Smart 3D",
            "Clean, low topology to a face budget, from one picture. For pictures of each side, use generate_smart_3d_multiview.",
            "make",
            true,
            true,
            picture_in(),
            out("Model", "mesh"),
            generate_settings(smart_engines(), "np1"),
            no_run_input(),
        ),
        kind(
            "generate_3d_multiview",
            "Multi-view - Generate 3D",
            "A model from pictures of each side — wire a Multi-view seed or Draw views in. Always a multi-view job; never fed a single picture.",
            "make",
            true,
            true,
            views_in(),
            out("Model", "mesh"),
            generate_settings(generate_engines(), "n25"),
            no_run_input(),
        ),
        kind(
            "generate_smart_3d_multiview",
            "Multi-view - Smart 3D",
            "Clean, low topology to a face budget from pictures of each side — wire a Multi-view seed or Draw views in.",
            "make",
            true,
            true,
            views_in(),
            out("Model", "mesh"),
            generate_settings(smart_engines(), "np1"),
            no_run_input(),
        ),
        splat,
        kind(
            "retopology",
            "Retopology",
            "A clean mesh at the polygon budget you set.",
            "refine",
            true,
            true,
            mesh_in(),
            out("Model", "mesh"),
            vec![
                SettingSpec::new("engine", "engine", SettingType::Enum, "The retopology engine: Zetta R1.").with_default(json!("r1")).choices(vec![
                    choice("r1", "Zetta R1").about("An exact budget up to 20,000 polygons."),
                    choice("n1", "Zetta N1").retired().about("Retired: the server runs the step on Zetta R1."),
                ]),
                SettingSpec::new("faces", "faces", SettingType::Integer, "The exact polygon budget, 500–20,000 triangles or 500–10,000 quads.").with_default(json!(8000)).range(Some(500), Some(20_000)),
                SettingSpec::new("faceLevel", "faceLevel", SettingType::Enum, "The retired Zetta N1’s density level. Kept so an older recipe loads; never sent — use faces.").with_default(json!("medium")).choices(vec![choice("low", "Low"), choice("medium", "Medium"), choice("high", "High")]),
                SettingSpec::new("polygonType", "polygonType", SettingType::Enum, "Triangles or quads.").with_default(json!("triangle")).choices(polygon_types()),
                boolean("bake", "Bake the textures onto the new mesh.", true),
                boolean("unwrapUvs", "Unwrap UVs in the same job, at no extra cost (no UV atlas picture: Smart UV makes one).", false),
            ],
            no_run_input(),
        ),
        kind("segmentation", "Segmentation", "Splits the model into parts — Segment or Smart Segment.", "refine", true, false, mesh_in(), out("Model", "mesh"), segment_settings("segment"), no_run_input()),
        legacy(kind("smart_segmentation", "Smart segmentation", "Splits the model into named parts. No longer offered: use segmentation with mode: smart.", "refine", true, false, mesh_in(), out("Model", "mesh"), segment_settings("smart"), no_run_input())),
        kind(
            "texture",
            "AI texturing",
            "New textures for the model, from a reference picture or a description. For pictures of each side, use texture_multiview.",
            "refine",
            true,
            false,
            vec![
                InputPort { handle: "in", label: "Model", accepts: &["mesh"], required: true, legacy: false },
                InputPort { handle: "reference", label: "Reference", accepts: &["picture"], required: false, legacy: true },
            ],
            out("Model", "mesh"),
            [
                vec![
                    texture_tier(),
                    SettingSpec::new("prompt", "prompt", SettingType::Text, "A description of the texture, used when there is no reference picture.").with_default(json!("")).max_length(4000),
                    SettingSpec::new("reference", "reference", SettingType::Picture, "A reference picture to texture from; it replaces the description.").nullable(),
                    boolean_at("removeReferenceBackground", "Cut the reference picture out of its background first.", true, "removeBg"),
                ],
                texture_finish(),
            ]
            .concat(),
            ("always", "The editor treats AI texturing as set on each run: a new draft run starts it empty and needs a description or a reference picture before Start. A prompt or reference kept in the recipe is used by runs started without a draft.".into()),
        ),
        kind(
            "texture_multiview",
            "Multi-view - AI texturing",
            "New textures for the model from pictures of each side, in place of one picture or a description. Wire `views` from a Multi-view seed or Draw views (the same pictures the model was made from), or leave it unwired and give each run its own set.",
            "refine",
            true,
            false,
            vec![InputPort { handle: "in", label: "Model", accepts: &["mesh"], required: true, legacy: false }, InputPort { handle: "views", label: "Views", accepts: &["views"], required: false, legacy: false }],
            out("Model", "mesh"),
            [
                vec![
                    texture_tier(),
                    SettingSpec::new("views", "referenceViews", SettingType::ViewSet, "The pictures of each side to texture from, the front at least: { front: picture, back?, left?, right? }. Usually given on each run, not kept in the recipe; pictures wired into `views` win.").with_default(json!({})),
                    boolean_at("removeReferenceBackground", "Cut each side’s picture out of its background first.", true, "removeBg"),
                ],
                texture_finish(),
            ]
            .concat(),
            ("always", "Unless `views` is wired, each run gives its own pictures of each side (a front one at least): a new draft run starts it empty and needs them before Start. A set kept in the recipe is used by runs started without a draft.".into()),
        ),
        kind(
            "smart_uv",
            "Smart UV",
            "A new UV layout, with the textures re-baked onto it. Up to 80,000 triangles.",
            "refine",
            true,
            false,
            mesh_in(),
            out("Model", "mesh"),
            vec![
                boolean("bake", "Re-bake the textures onto the new layout. Off: layout only.", true),
                SettingSpec::new("orientation", "orientation", SettingType::Enum, "Which way the exported model faces.")
                    .with_default(json!("as-is"))
                    .choices(vec![choice("as-is", "As is"), choice("+x", "+X"), choice("-x", "-X"), choice("+y", "+Y"), choice("-y", "-Y")]),
                boolean("compress", "Compress the geometry for a smaller file.", false),
            ],
            no_run_input(),
        ),
        kind(
            "rigging",
            "Auto rig",
            "A skeleton, skinned, ready to animate.",
            "refine",
            true,
            false,
            mesh_in(),
            out("Model", "mesh"),
            vec![
                SettingSpec::new("rigType", "rigType", SettingType::Enum, "The body the skeleton is for.").with_default(json!("biped")).choices(vec![
                    choice("biped", "Humanoid").aka(&["humanoid"]).about("Two legs, two arms."),
                    choice("quadruped", "Four legs").aka(&["four-legs"]).about("Dogs, horses, most mammals."),
                    choice("avian", "Bird").aka(&["bird"]).about("Wings and a tail."),
                    choice("serpentine", "Snake").aka(&["snake"]).about("A long spine, no limbs."),
                    choice("aquatic", "Fish").aka(&["fish"]).about("Fins and a tail."),
                    choice("hexapod", "Six legs").aka(&["insect"]).about("Insects."),
                    choice("octopod", "Eight legs").aka(&["spider"]).about("Spiders and octopods."),
                    choice("others", "Other creature").aka(&["other"]).about("A body none of these describe."),
                ]),
                SettingSpec::new("rigSpec", "spec", SettingType::Enum, "The bone naming convention. Applies to a humanoid (rigType biped) only. Any other value is treated as standard.").with_default(json!("standard")).choices(vec![
                    choice("standard", "Standard").about("The rigger’s own skeleton, finger bones included."),
                    choice("mixamo", "Mixamo").about("For Mixamo and libraries that follow it."),
                    choice("unity", "Unity Humanoid").about("Maps straight onto a Unity Humanoid avatar."),
                    choice("unreal", "UE5 Mannequin").about("Unreal Engine 5’s Mannequin skeleton."),
                    choice("vrm", "VRM 1.0").about("For VRM avatars and VTuber tools."),
                    choice("actorcore", "ActorCore").about("For ActorCore motion libraries."),
                ]),
                SettingSpec::new("format", "outFormat", SettingType::Enum, "The file the rigged model comes back as.").with_default(json!("glb")).choices(vec![choice("glb", "GLB"), choice("fbx", "FBX")]),
            ],
            no_run_input(),
        ),
        legacy(kind(
            "export",
            "Export",
            "A file of the model. No longer offered: files download from the library. Free.",
            "output",
            false,
            false,
            mesh_in(),
            out("File", "file"),
            vec![SettingSpec::new("format", "format", SettingType::Enum, "The file format.").with_default(json!("glb")).choices(vec![choice("glb", "GLB"), choice("fbx", "FBX"), choice("obj", "OBJ"), choice("stl", "STL")])],
            no_run_input(),
        )),
    ]
}

/// The whole catalogue, in the SDK's order.
pub fn all() -> &'static [KindSpec] {
    static CATALOGUE: OnceLock<Vec<KindSpec>> = OnceLock::new();
    CATALOGUE.get_or_init(build)
}

/// A kind's spec, or None for a kind this version doesn't know.
pub fn spec(kind: &str) -> Option<&'static KindSpec> {
    all().iter().find(|s| s.kind == kind)
}

pub fn is_node_kind(kind: &str) -> bool {
    spec(kind).is_some()
}

/// The kinds the editor's palette offers, in its order.
pub fn offered_kinds() -> Vec<&'static str> {
    all().iter().filter(|s| s.offered).map(|s| s.kind).collect()
}

// The commands don't need it; it is kept, with its SDK test, so the port stays whole.
#[cfg(test)]
pub fn legacy_kinds() -> Vec<&'static str> {
    all().iter().filter(|s| s.legacy).map(|s| s.kind).collect()
}

pub fn is_seed(kind: &str) -> bool {
    matches!(kind, "seed_picture" | "seed_model" | "seed_views")
}

/// The two multi-view generations.
pub fn is_multi_view_generate(kind: &str) -> bool {
    matches!(kind, "generate_3d_multiview" | "generate_smart_3d_multiview")
}

/// What an output handle carries, or None for one the node doesn't have.
pub fn output_type(kind: &str, handle: &str) -> Option<&'static str> {
    let spec = spec(kind)?;
    if let Some(o) = spec.outputs.iter().find(|o| o.handle == handle) {
        return Some(o.kind);
    }
    match spec.dynamic_outputs {
        Some((prefix, kind, _)) if handle.starts_with(prefix) => Some(kind),
        _ => None,
    }
}

/// A node's input port, or None for one it doesn't have.
pub fn input_port(kind: &str, handle: &str) -> Option<&'static InputPort> {
    spec(kind)?.inputs.iter().find(|i| i.handle == handle)
}

/// A setting of a kind, by its friendly name.
pub fn setting(kind: &str, name: &str) -> Option<&'static SettingSpec> {
    spec(kind)?.settings.iter().find(|s| s.name == name)
}

/// A setting of a kind, by the editor settings key it's stored under.
pub fn setting_by_key(kind: &str, key: &str) -> Option<&'static SettingSpec> {
    spec(kind)?.settings.iter().find(|s| s.key == key)
}
