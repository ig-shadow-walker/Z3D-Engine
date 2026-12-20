//! FBX models, turned into GLB as they come into a game (`z3d zetta import model.fbx`), so both
//! engines get the same file they read every other model from.
//!
//! What comes over: the node tree, every mesh (one primitive per material), normals, UVs and
//! vertex colours, skins (four joints a vertex, the strongest), every animation take (baked to
//! keys), and PBR materials with their textures put inside the GLB: base colour, normal map,
//! roughness and metalness (packed into glTF's one metallic-roughness picture), emission.
//! Textures embedded in the FBX are used as they are; others are looked for where the FBX
//! says, then beside it. PNG and JPEG go in unchanged; TGA, BMP and TIFF become PNG.
//!
//! Space: metres, Y up, facing as the file faces (ufbx converts axes and units into the
//! geometry, so nothing rides on a root node). The reading is ufbx's (github.com/ufbx/ufbx).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Whether these bytes are an FBX file (binary, or the ASCII kind).
pub fn is_fbx(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"Kaydara FBX Binary") {
        return true;
    }
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    text.contains("FBXHeaderExtension") || text.contains("; FBX ")
}

/// A model turned into a GLB, with what the person should know about it.
pub struct Converted {
    pub glb: Vec<u8>,
    pub notes: Vec<String>,
    pub meshes: usize,
    pub materials: usize,
    pub textures: usize,
    pub animations: usize,
    pub skinned: bool,
}

/// Reads the FBX at `path` and writes it as a GLB.
pub fn to_glb(path: &Path) -> Result<Converted, String> {
    let name = path.display().to_string();
    let opts = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        space_conversion: ufbx::SpaceConversion::ModifyGeometry,
        geometry_transform_handling: ufbx::GeometryTransformHandling::ModifyGeometry,
        inherit_mode_handling: ufbx::InheritModeHandling::Compensate,
        generate_missing_normals: true,
        ..Default::default()
    };
    let scene = ufbx::load_file(&name, opts).map_err(|e| format!("{name} doesn't read as FBX: {}", error_text(&e)))?;
    let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    Writer::new(folder, stem).write(&scene)
}

fn error_text(e: &ufbx::Error) -> String {
    let text = format!("{e:?}");
    text.lines().next().unwrap_or("unknown error").to_string()
}

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;

struct Writer {
    folder: PathBuf,
    /// The file's name without its extension: what takes with no name of their own are called.
    stem: String,
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    images: Vec<Value>,
    textures: Vec<Value>,
    materials: Vec<Value>,
    meshes: Vec<Value>,
    nodes: Vec<Value>,
    skins: Vec<Value>,
    animations: Vec<Value>,
    notes: Vec<String>,
    /// glTF material for each ufbx material (by its typed id).
    material_of: HashMap<u32, usize>,
    /// glTF texture for each picture (by where it came from), and pictures that weren't found.
    texture_of: HashMap<String, Option<usize>>,
    /// glTF mesh for each ufbx mesh (by its typed id), with whether it is skinned.
    mesh_of: HashMap<u32, usize>,
}

impl Writer {
    fn new(folder: PathBuf, stem: String) -> Writer {
        Writer {
            folder,
            stem,
            bin: Vec::new(),
            views: Vec::new(),
            accessors: Vec::new(),
            images: Vec::new(),
            textures: Vec::new(),
            materials: Vec::new(),
            meshes: Vec::new(),
            nodes: Vec::new(),
            skins: Vec::new(),
            animations: Vec::new(),
            notes: Vec::new(),
            material_of: HashMap::new(),
            texture_of: HashMap::new(),
            mesh_of: HashMap::new(),
        }
    }

    fn write(mut self, scene: &ufbx::Scene) -> Result<Converted, String> {
        // Every node but the scene's root becomes a glTF node, in the same order.
        let mut index_of: HashMap<u32, usize> = HashMap::new();
        for node in scene.nodes.iter() {
            if node.is_root {
                continue;
            }
            index_of.insert(node.element.typed_id, index_of.len());
        }
        let mut roots = Vec::new();
        let mut skinned = false;
        for node in scene.nodes.iter() {
            if node.is_root {
                continue;
            }
            let t = &node.local_transform;
            let mut out = json!({
                "name": node.element.name.to_string(),
                "translation": [t.translation.x, t.translation.y, t.translation.z],
                "rotation": [t.rotation.x, t.rotation.y, t.rotation.z, t.rotation.w],
                "scale": [t.scale.x, t.scale.y, t.scale.z],
            });
            let children: Vec<usize> = node.children.iter().filter_map(|c| index_of.get(&c.element.typed_id).copied()).collect();
            if !children.is_empty() {
                out["children"] = json!(children);
            }
            if node.parent.as_ref().is_none_or(|p| p.is_root) {
                roots.push(index_of[&node.element.typed_id]);
            }
            self.nodes.push(out);
        }
        for node in scene.nodes.iter() {
            let Some(mesh) = node.mesh.as_ref() else { continue };
            let Some(&at) = index_of.get(&node.element.typed_id) else { continue };
            let materials: Vec<&ufbx::Material> = if node.materials.is_empty() { mesh.materials.iter().map(|m| &**m).collect() } else { node.materials.iter().map(|m| &**m).collect() };
            let mesh_index = match self.mesh_of.get(&mesh.element.typed_id) {
                Some(&i) => i,
                None => {
                    let Some(i) = self.mesh(scene, mesh, &materials)? else { continue };
                    self.mesh_of.insert(mesh.element.typed_id, i);
                    i
                }
            };
            self.nodes[at]["mesh"] = json!(mesh_index);
            if let Some(skin) = mesh.skin_deformers.first() {
                let joints: Vec<usize> = skin.clusters.iter().map(|c| c.bone_node.as_ref().and_then(|b| index_of.get(&b.element.typed_id).copied()).unwrap_or(at)).collect();
                let binds: Vec<f32> = skin.clusters.iter().flat_map(|c| matrix(&c.geometry_to_bone)).collect();
                let binds = self.floats(&binds, 16, "MAT4", false, None);
                self.nodes[at]["skin"] = json!(self.skins.len());
                self.skins.push(json!({ "joints": joints, "inverseBindMatrices": binds, "name": skin.element.name.to_string() }));
                skinned = true;
            }
        }
        for stack in scene.anim_stacks.iter() {
            self.animation(scene, stack, &index_of)?;
        }

        let counts = (self.meshes.len(), self.materials.len(), self.images.len(), self.animations.len());
        let mut root = json!({
            "asset": { "version": "2.0", "generator": "z3d (FBX through ufbx)" },
            "scene": 0,
            "scenes": [{ "nodes": roots }],
            "nodes": self.nodes,
            "buffers": [{ "byteLength": self.bin.len() }],
            "bufferViews": self.views,
            "accessors": self.accessors,
        });
        for (key, list) in [("meshes", self.meshes), ("materials", self.materials), ("images", self.images), ("textures", self.textures), ("skins", self.skins), ("animations", self.animations)] {
            if !list.is_empty() {
                root[key] = Value::Array(list);
            }
        }
        if root.get("textures").is_some() {
            // Linear, mipmapped, repeating.
            root["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }]);
        }
        if counts.0 == 0 && counts.3 == 0 {
            return Err("it has no meshes and no animations".into());
        }
        Ok(Converted { glb: glb(&root, self.bin), notes: self.notes, meshes: counts.0, materials: counts.1, textures: counts.2, animations: counts.3, skinned })
    }

    // --- buffers ---------------------------------------------------------------------------

    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let mut view = json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len() });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.bin.extend_from_slice(bytes);
        self.views.push(view);
        self.views.len() - 1
    }

    fn floats(&mut self, data: &[f32], per: usize, kind: &str, bounds: bool, target: Option<u32>) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, target);
        let mut accessor = json!({ "bufferView": view, "componentType": 5126, "count": data.len() / per, "type": kind });
        if bounds && !data.is_empty() {
            let mut low = vec![f32::MAX; per];
            let mut high = vec![f32::MIN; per];
            for chunk in data.chunks(per) {
                for k in 0..per {
                    low[k] = low[k].min(chunk[k]);
                    high[k] = high[k].max(chunk[k]);
                }
            }
            accessor["min"] = json!(low);
            accessor["max"] = json!(high);
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn indices(&mut self, data: &[u32]) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|i| i.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
        self.accessors.push(json!({ "bufferView": view, "componentType": 5125, "count": data.len(), "type": "SCALAR" }));
        self.accessors.len() - 1
    }

    fn joints(&mut self, data: &[[u16; 4]]) -> usize {
        let bytes: Vec<u8> = data.iter().flatten().flat_map(|j| j.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ARRAY_BUFFER));
        self.accessors.push(json!({ "bufferView": view, "componentType": 5123, "count": data.len(), "type": "VEC4" }));
        self.accessors.len() - 1
    }

    // --- meshes ----------------------------------------------------------------------------

    fn mesh(&mut self, scene: &ufbx::Scene, mesh: &ufbx::Mesh, materials: &[&ufbx::Material]) -> Result<Option<usize>, String> {
        let skin = mesh.skin_deformers.first();
        let has_normals = mesh.vertex_normal.exists;
        let has_uvs = mesh.vertex_uv.exists;
        let has_colors = mesh.vertex_color.exists;
        let mut primitives = Vec::new();
        let mut corners = vec![0u32; mesh.max_face_triangles * 3];
        for part in mesh.material_parts.iter() {
            if part.num_triangles == 0 {
                continue;
            }
            // One vertex for each distinct corner (position, normal, UV and colour indices).
            let mut seen: HashMap<[u32; 4], u32> = HashMap::new();
            let (mut positions, mut normals, mut uvs, mut colors) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            let (mut joint_list, mut weight_list) = (Vec::new(), Vec::new());
            let mut indices = Vec::with_capacity(part.num_triangles * 3);
            for &face_index in part.face_indices.iter() {
                let face = mesh.faces[face_index as usize];
                let triangles = mesh.triangulate_face(&mut corners, face) as usize;
                for t in 0..triangles {
                    let mut tri = [corners[t * 3], corners[t * 3 + 1], corners[t * 3 + 2]];
                    if mesh.reversed_winding {
                        tri.swap(1, 2);
                    }
                    for corner in tri {
                        let c = corner as usize;
                        let key = [
                            mesh.vertex_position.indices[c],
                            if has_normals { mesh.vertex_normal.indices[c] } else { 0 },
                            if has_uvs { mesh.vertex_uv.indices[c] } else { 0 },
                            if has_colors { mesh.vertex_color.indices[c] } else { 0 },
                        ];
                        let next = seen.len() as u32;
                        let index = *seen.entry(key).or_insert_with(|| {
                            let p = mesh.vertex_position[c];
                            positions.extend_from_slice(&[p.x as f32, p.y as f32, p.z as f32]);
                            if has_normals {
                                let n = mesh.vertex_normal[c];
                                let length = (n.x * n.x + n.y * n.y + n.z * n.z).sqrt().max(1.0e-12);
                                normals.extend_from_slice(&[(n.x / length) as f32, (n.y / length) as f32, (n.z / length) as f32]);
                            }
                            if has_uvs {
                                let uv = mesh.vertex_uv[c];
                                uvs.extend_from_slice(&[uv.x as f32, 1.0 - uv.y as f32]);
                            }
                            if has_colors {
                                let col = mesh.vertex_color[c];
                                colors.extend_from_slice(&[col.x as f32, col.y as f32, col.z as f32, col.w as f32]);
                            }
                            if let Some(skin) = skin {
                                let (j, w) = strongest(skin, mesh.vertex_indices[c] as usize);
                                joint_list.push(j);
                                weight_list.extend_from_slice(&w);
                            }
                            next
                        });
                        indices.push(index);
                    }
                }
            }
            let mut attributes = json!({ "POSITION": self.floats(&positions, 3, "VEC3", true, Some(ARRAY_BUFFER)) });
            if has_normals {
                attributes["NORMAL"] = json!(self.floats(&normals, 3, "VEC3", false, Some(ARRAY_BUFFER)));
            }
            if has_uvs {
                attributes["TEXCOORD_0"] = json!(self.floats(&uvs, 2, "VEC2", false, Some(ARRAY_BUFFER)));
            }
            if has_colors {
                attributes["COLOR_0"] = json!(self.floats(&colors, 4, "VEC4", false, Some(ARRAY_BUFFER)));
            }
            if skin.is_some() {
                attributes["JOINTS_0"] = json!(self.joints(&joint_list));
                attributes["WEIGHTS_0"] = json!(self.floats(&weight_list, 4, "VEC4", false, Some(ARRAY_BUFFER)));
            }
            let mut primitive = json!({ "attributes": attributes, "indices": self.indices(&indices), "mode": 4 });
            if let Some(material) = materials.get(part.index as usize) {
                primitive["material"] = json!(self.material(scene, material)?);
            }
            primitives.push(primitive);
        }
        if primitives.is_empty() {
            return Ok(None);
        }
        self.meshes.push(json!({ "name": mesh.element.name.to_string(), "primitives": primitives }));
        Ok(Some(self.meshes.len() - 1))
    }

    // --- materials -------------------------------------------------------------------------

    fn material(&mut self, scene: &ufbx::Scene, material: &ufbx::Material) -> Result<usize, String> {
        if let Some(&i) = self.material_of.get(&material.element.typed_id) {
            return Ok(i);
        }
        let pbr = &material.pbr;
        let fbx = &material.fbx;
        let mut out = json!({ "name": material.element.name.to_string(), "pbrMetallicRoughness": {} });

        // Base colour.
        let (color, color_map) = if pbr.base_color.has_value || pbr.base_color.texture.is_some() { (&pbr.base_color, pbr.base_color.texture.as_ref()) } else { (&fbx.diffuse_color, fbx.diffuse_color.texture.as_ref()) };
        let factor = if pbr.base_factor.has_value { pbr.base_factor.value_vec4.x } else { 1.0 };
        let opacity = if pbr.opacity.has_value { pbr.opacity.value_vec4.x.clamp(0.0, 1.0) } else { 1.0 };
        let v = color.value_vec4;
        let mut base = if color_map.is_some() { [1.0, 1.0, 1.0, opacity] } else { [v.x * factor, v.y * factor, v.z * factor, opacity] };
        if color_map.is_none() && !color.has_value {
            base = [0.8, 0.8, 0.8, opacity];
        }
        out["pbrMetallicRoughness"]["baseColorFactor"] = json!(base.map(|c| c as f32));
        if let Some(texture) = color_map.and_then(|t| self.texture(t)) {
            out["pbrMetallicRoughness"]["baseColorTexture"] = json!({ "index": texture });
        }
        if opacity < 0.999 {
            out["alphaMode"] = json!("BLEND");
        }

        // Normal map.
        if let Some(texture) = pbr.normal_map.texture.as_ref().or(fbx.normal_map.texture.as_ref()).and_then(|t| self.texture(t)) {
            out["normalTexture"] = json!({ "index": texture });
        }

        // Roughness and metalness: glTF keeps them in one picture (green and blue).
        let named = |words: &[&str]| -> Option<&ufbx::Texture> {
            let matches = |t: &ufbx::Texture| {
                let text = format!("{} {} {}", t.element.name, t.filename, t.relative_filename).to_ascii_lowercase();
                words.iter().any(|w| text.contains(w))
            };
            material.textures.iter().map(|t| &*t.texture).find(|t| matches(t)).or_else(|| {
                // A file with one material: a picture of the scene's named for it is its.
                (scene.materials.len() == 1).then(|| scene.textures.iter().map(|t| &**t).find(|t| matches(t))).flatten()
            })
        };
        let rough_map = pbr.roughness.texture.as_deref().or_else(|| named(&["rough"]));
        let metal_map = pbr.metalness.texture.as_deref().or_else(|| named(&["metal"]));
        let roughness = if pbr.roughness.has_value { pbr.roughness.value_vec4.x.clamp(0.0, 1.0) } else { 0.6 };
        let metalness = if pbr.metalness.has_value { pbr.metalness.value_vec4.x.clamp(0.0, 1.0) } else { 0.0 };
        let packed = if rough_map.is_some() || metal_map.is_some() { self.packed(rough_map, metal_map, roughness, metalness) } else { None };
        match packed {
            Some(texture) => {
                out["pbrMetallicRoughness"]["metallicRoughnessTexture"] = json!({ "index": texture });
                out["pbrMetallicRoughness"]["roughnessFactor"] = json!(1.0);
                out["pbrMetallicRoughness"]["metallicFactor"] = json!(1.0);
            }
            None => {
                out["pbrMetallicRoughness"]["roughnessFactor"] = json!(roughness as f32);
                out["pbrMetallicRoughness"]["metallicFactor"] = json!(metalness as f32);
            }
        }

        // Emission.
        let (emit, emit_map) = if pbr.emission_color.texture.is_some() || pbr.emission_color.has_value { (&pbr.emission_color, pbr.emission_color.texture.as_ref()) } else { (&fbx.emission_color, fbx.emission_color.texture.as_ref()) };
        let strength = if pbr.emission_factor.has_value { pbr.emission_factor.value_vec4.x } else if fbx.emission_factor.has_value { fbx.emission_factor.value_vec4.x } else { 1.0 };
        if let Some(texture) = emit_map.and_then(|t| self.texture(t)) {
            out["emissiveTexture"] = json!({ "index": texture });
            out["emissiveFactor"] = json!([1.0, 1.0, 1.0]);
        } else if emit.has_value {
            let e = emit.value_vec4;
            let rgb = [e.x * strength, e.y * strength, e.z * strength];
            if rgb.iter().any(|c| *c > 0.001) {
                out["emissiveFactor"] = json!(rgb.map(|c| c.clamp(0.0, 1.0) as f32));
            }
        }

        self.materials.push(out);
        let index = self.materials.len() - 1;
        self.material_of.insert(material.element.typed_id, index);
        Ok(index)
    }

    /// A texture's picture: (bytes, MIME type), as PNG or JPEG. `None` (with a note) when it
    /// can't be found or read.
    fn picture(&mut self, texture: &ufbx::Texture) -> Option<(Vec<u8>, &'static str)> {
        let label = if texture.relative_filename.is_empty() { texture.element.name.to_string() } else { texture.relative_filename.to_string() };
        let mut bytes: Option<Vec<u8>> = (!texture.content.is_empty()).then(|| texture.content.to_vec());
        if bytes.is_none() {
            let file_name = |s: &str| Path::new(&s.replace('\\', "/")).file_name().map(|f| f.to_os_string());
            let mut tries: Vec<PathBuf> = Vec::new();
            if !texture.absolute_filename.is_empty() {
                tries.push(PathBuf::from(texture.absolute_filename.to_string()));
            }
            if !texture.relative_filename.is_empty() {
                tries.push(self.folder.join(texture.relative_filename.replace('\\', "/")));
            }
            for name in [texture.filename.to_string(), texture.relative_filename.to_string(), texture.absolute_filename.to_string()] {
                if let Some(f) = file_name(&name) {
                    tries.push(self.folder.join(&f));
                    tries.push(self.folder.join("textures").join(&f));
                    tries.push(self.folder.join("Textures").join(&f));
                }
            }
            bytes = tries.iter().find_map(|p| std::fs::read(p).ok());
        }
        let Some(bytes) = bytes else {
            self.notes.push(format!("The texture {label} wasn't in the FBX or beside it, so it was left out (put it beside the .fbx and import again)."));
            return None;
        };
        if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            return Some((bytes, "image/png"));
        }
        if bytes.starts_with(&[0xFF, 0xD8]) {
            return Some((bytes, "image/jpeg"));
        }
        match image::load_from_memory(&bytes) {
            Ok(picture) => {
                let mut png = Vec::new();
                picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
                Some((png, "image/png"))
            }
            Err(e) => {
                self.notes.push(format!("The texture {label} couldn't be read ({e}), so it was left out."));
                None
            }
        }
    }

    fn texture(&mut self, texture: &ufbx::Texture) -> Option<usize> {
        let key = format!("{}|{}|{}", texture.element.element_id, texture.relative_filename, texture.content.len());
        if let Some(known) = self.texture_of.get(&key) {
            return *known;
        }
        let made = self.picture(texture).map(|(bytes, mime)| self.add_image(&bytes, mime, &texture.element.name.to_string()));
        self.texture_of.insert(key, made);
        made
    }

    fn add_image(&mut self, bytes: &[u8], mime: &str, name: &str) -> usize {
        let view = self.view(bytes, None);
        self.images.push(json!({ "bufferView": view, "mimeType": mime, "name": name }));
        self.textures.push(json!({ "source": self.images.len() - 1, "sampler": 0 }));
        self.textures.len() - 1
    }

    /// Roughness (green) and metalness (blue) in one picture, as glTF has them. A missing
    /// one is its value all over.
    fn packed(&mut self, rough: Option<&ufbx::Texture>, metal: Option<&ufbx::Texture>, roughness: f64, metalness: f64) -> Option<usize> {
        let key = format!("packed|{:?}|{:?}", rough.map(|t| t.element.element_id), metal.map(|t| t.element.element_id));
        if let Some(known) = self.texture_of.get(&key) {
            return *known;
        }
        let mut gray = |t: Option<&ufbx::Texture>| -> Option<image::GrayImage> {
            let (bytes, _) = self.picture(t?)?;
            image::load_from_memory(&bytes).ok().map(|p| p.to_luma8())
        };
        let (r, m) = (gray(rough), gray(metal));
        let (w, h) = match (&r, &m) {
            (Some(a), Some(b)) => (a.width().max(b.width()), a.height().max(b.height())),
            (Some(a), None) | (None, Some(a)) => (a.width(), a.height()),
            (None, None) => {
                self.texture_of.insert(key, None);
                return None;
            }
        };
        let fit = |p: Option<image::GrayImage>| p.map(|p| if p.dimensions() == (w, h) { p } else { image::imageops::resize(&p, w, h, image::imageops::FilterType::Triangle) });
        let (r, m) = (fit(r), fit(m));
        let rough_value = (roughness * 255.0).round() as u8;
        let metal_value = (metalness * 255.0).round() as u8;
        let mut out = image::RgbImage::new(w, h);
        for (x, y, pixel) in out.enumerate_pixels_mut() {
            let g = r.as_ref().map_or(rough_value, |p| p.get_pixel(x, y)[0]);
            let b = m.as_ref().map_or(metal_value, |p| p.get_pixel(x, y)[0]);
            *pixel = image::Rgb([255, g, b]);
        }
        let mut png = Vec::new();
        let made = image::DynamicImage::ImageRgb8(out).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok().map(|_| self.add_image(&png, "image/png", "metallic_roughness"));
        self.texture_of.insert(key, made);
        made
    }

    // --- animations ------------------------------------------------------------------------

    fn animation(&mut self, scene: &ufbx::Scene, stack: &ufbx::AnimStack, index_of: &HashMap<u32, usize>) -> Result<(), String> {
        let baked = match ufbx::bake_anim(scene, &stack.anim, ufbx::BakeOpts::default()) {
            Ok(b) => b,
            Err(e) => {
                self.notes.push(format!("The animation {} couldn't be read ({}), so it was left out.", stack.element.name, error_text(&e)));
                return Ok(());
            }
        };
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        for node in baked.nodes.iter() {
            let Some(target) = scene.nodes.get(node.typed_id as usize).and_then(|n| index_of.get(&n.element.typed_id)).copied() else { continue };
            let mut add = |me: &mut Writer, path: &str, times: Vec<f32>, values: Vec<f32>, per: usize, kind: &str| {
                if times.is_empty() {
                    return;
                }
                let input = me.floats(&times, 1, "SCALAR", true, None);
                let output = me.floats(&values, per, kind, false, None);
                samplers.push(json!({ "input": input, "output": output, "interpolation": "LINEAR" }));
                channels.push(json!({ "sampler": samplers.len() - 1, "target": { "node": target, "path": path } }));
            };
            if !node.translation_keys.is_empty() {
                let (times, values) = vec3_keys(&node.translation_keys);
                add(self, "translation", times, values, 3, "VEC3");
            }
            if !node.rotation_keys.is_empty() {
                let mut times = Vec::new();
                let mut values: Vec<f32> = Vec::new();
                let mut last: Option<[f64; 4]> = None;
                for key in node.rotation_keys.iter() {
                    let q = key.value;
                    let mut q = [q.x, q.y, q.z, q.w];
                    // The short way round from the key before.
                    if let Some(l) = last
                        && l[0] * q[0] + l[1] * q[1] + l[2] * q[2] + l[3] * q[3] < 0.0
                    {
                        q = q.map(|c| -c);
                    }
                    last = Some(q);
                    push_time(&mut times, key.time);
                    values.extend(q.map(|c| c as f32));
                }
                let n = times.len();
                values.truncate(n * 4);
                add(self, "rotation", times, values, 4, "VEC4");
            }
            if !node.scale_keys.is_empty() {
                let (times, values) = vec3_keys(&node.scale_keys);
                add(self, "scale", times, values, 3, "VEC3");
            }
        }
        if !channels.is_empty() {
            // Mixamo calls every take "mixamo.com", other tools "Take 001": those are named
            // after the file, so clips from several files stay apart.
            let own = stack.element.name.to_string();
            let generic = own.is_empty() || own == "mixamo.com" || own.starts_with("Take ") || own == "Unreal Take" || own.ends_with("|Take 001");
            let name = match (generic, scene.anim_stacks.len()) {
                (true, 1) if !self.stem.is_empty() => self.stem.clone(),
                (true, _) if !self.stem.is_empty() => format!("{} {}", self.stem, self.animations.len() + 1),
                _ => own,
            };
            self.animations.push(json!({ "name": name, "channels": channels, "samplers": samplers }));
        }
        Ok(())
    }
}

/// Key times start at 0 and rise (glTF wants them strictly rising).
fn push_time(times: &mut Vec<f32>, time: f64) {
    let t = time as f32;
    match times.last() {
        Some(&last) if t <= last => times.push(last + 1.0e-4),
        _ => times.push(t),
    }
}

fn vec3_keys(keys: &[ufbx::BakedVec3]) -> (Vec<f32>, Vec<f32>) {
    let mut times = Vec::new();
    let mut values = Vec::new();
    for key in keys {
        push_time(&mut times, key.time);
        values.extend_from_slice(&[key.value.x as f32, key.value.y as f32, key.value.z as f32]);
    }
    (times, values)
}

/// A vertex's four strongest joints and their weights (adding up to 1).
fn strongest(skin: &ufbx::SkinDeformer, vertex: usize) -> ([u16; 4], [f32; 4]) {
    let Some(v) = skin.vertices.get(vertex) else { return ([0; 4], [1.0, 0.0, 0.0, 0.0]) };
    let mut pairs: Vec<(u32, f64)> = (0..v.num_weights).filter_map(|k| skin.weights.get((v.weight_begin + k) as usize)).map(|w| (w.cluster_index, w.weight)).filter(|(_, w)| *w > 0.0).collect();
    pairs.sort_by(|a, b| b.1.total_cmp(&a.1));
    pairs.truncate(4);
    let total: f64 = pairs.iter().map(|p| p.1).sum();
    if total <= 0.0 {
        return ([0; 4], [1.0, 0.0, 0.0, 0.0]);
    }
    let mut joints = [0u16; 4];
    let mut weights = [0f32; 4];
    for (k, (joint, weight)) in pairs.into_iter().enumerate() {
        joints[k] = joint as u16;
        weights[k] = (weight / total) as f32;
    }
    (joints, weights)
}

/// A ufbx matrix (3 × 4, by columns) as glTF's 4 × 4, by columns.
fn matrix(m: &ufbx::Matrix) -> [f32; 16] {
    [m.m00, m.m10, m.m20, 0.0, m.m01, m.m11, m.m21, 0.0, m.m02, m.m12, m.m22, 0.0, m.m03, m.m13, m.m23, 1.0].map(|v| v as f32)
}

fn glb(json: &Value, mut bin: Vec<u8>) -> Vec<u8> {
    let mut text = serde_json::to_vec(json).unwrap_or_default();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + text.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fbx_is_told_from_other_files() {
        assert!(is_fbx(b"Kaydara FBX Binary  \x00\x1a\x00"));
        assert!(is_fbx(b"; FBX 7.4.0 project file\nFBXHeaderExtension:  {"));
        assert!(!is_fbx(b"glTF\x02\x00\x00\x00"));
    }

    #[test]
    fn a_ufbx_matrix_becomes_a_gltf_one() {
        let mut m: ufbx::Matrix = unsafe { std::mem::zeroed() };
        (m.m00, m.m11, m.m22) = (1.0, 2.0, 3.0);
        (m.m03, m.m13, m.m23) = (4.0, 5.0, 6.0);
        assert_eq!(matrix(&m), [1.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 4.0, 5.0, 6.0, 1.0]);
    }

    #[test]
    fn key_times_always_rise() {
        let mut times = Vec::new();
        for t in [0.0, 0.5, 0.5, 0.4, 1.0] {
            push_time(&mut times, t);
        }
        assert!(times.windows(2).all(|w| w[1] > w[0]), "{times:?}");
    }
}
