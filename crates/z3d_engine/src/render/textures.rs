//! Textures the way materials read them, whatever made the material (a scene file, game code, a
//! glTF, the terrain's instancer, a look):
//!
//! - **Data textures read linear.** Normal, metallic-roughness, occlusion and depth maps hold
//!   numbers, not colours. A picture loads as sRGB colour by default, which bends those numbers
//!   (a normal map then shades wrong). Any image a material uses in one of those slots is read
//!   linear. An image a material also uses as a colour keeps sRGB, with a warning.
//! - **Packed textures.** Many texture sets keep several maps in one picture. Terrain3D's
//!   `_nrm_rgh` keeps the normal in RGB and the roughness in alpha. Bevy reads roughness from
//!   green and metallic from blue of `metallic_roughness_texture`, and occlusion from red of
//!   `occlusion_texture`. A path ending in a channel list makes that texture from the picture's
//!   channels: `"textures/rock_nrm_rgh.png#roughness=a"`, or
//!   `#occlusion=r,roughness=g,metallic=b`. A channel left out is white, so the material's own
//!   `perceptual_roughness`, `metallic` and occlusion apply unchanged. The picture's raw values
//!   are used, as packed texture sets mean them.
//! - **Mipmaps.** A picture loaded from a PNG or JPEG has one level, so far away it shimmers and
//!   speckles. Any image a material uses gets mipmaps made on load (colour averaged as light,
//!   data as numbers), except in a look with `textures = "sharp"`.
//! - **Tangents for normal maps.** A normal map needs the mesh's tangents. A mesh drawn with a
//!   normal-mapped material gets them when it has none (glTF files only have them when their own
//!   material is normal-mapped).
//!
//! Game code loads packed textures with [`Textures::load`].

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use bevy::asset::{AssetEvent, AssetId, AssetServer, Assets, Handle, RenderAssetUsages};
use bevy::ecs::system::SystemParam;
use bevy::image::Image;
use bevy::mesh::{Mesh, Mesh3d, PrimitiveTopology};
use bevy::pbr::{ExtendedMaterial, Material, MaterialExtension, MeshMaterial3d, StandardMaterial};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

/// A channel of a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    R,
    G,
    B,
    A,
}

impl Channel {
    fn index(self) -> usize {
        self as usize
    }

    fn parse(text: &str) -> Option<Channel> {
        match text {
            "r" => Some(Channel::R),
            "g" => Some(Channel::G),
            "b" => Some(Channel::B),
            "a" => Some(Channel::A),
            _ => None,
        }
    }
}

/// Which of a picture's channels hold occlusion, roughness and metallic. The texture made from
/// it is laid out as Bevy reads them (red, green, blue).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Packing {
    pub occlusion: Option<Channel>,
    pub roughness: Option<Channel>,
    pub metallic: Option<Channel>,
}

impl Packing {
    /// Reads `roughness=a` or `occlusion=r,roughness=g,metallic=b`.
    pub fn parse(text: &str) -> Result<Packing, String> {
        let mut packing = Packing::default();
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let Some((name, channel)) = part.split_once('=') else {
                return Err(format!("`{part}` should be a map and a channel, such as `roughness=a`"));
            };
            let channel = Channel::parse(channel.trim()).ok_or_else(|| format!("`{}` isn't a channel; the channels are r, g, b and a", channel.trim()))?;
            let slot = match name.trim() {
                "occlusion" | "ao" => &mut packing.occlusion,
                "roughness" => &mut packing.roughness,
                "metallic" => &mut packing.metallic,
                other => return Err(format!("`{other}` isn't a packed map; the maps are occlusion, roughness and metallic")),
            };
            if slot.replace(channel).is_some() {
                return Err(format!("`{}` is given twice", name.trim()));
            }
        }
        if packing == Packing::default() {
            return Err("the channel list is empty; write it like `#roughness=a`".into());
        }
        Ok(packing)
    }

    /// Makes the texture from a picture's pixels (RGBA8, raw values), as linear RGBA8.
    pub fn repack(&self, rgba: &[u8]) -> Vec<u8> {
        let pick = |px: &[u8; 4], c: Option<Channel>| c.map_or(255, |c| px[c.index()]);
        let mut out = Vec::with_capacity(rgba.len());
        for px in rgba.as_chunks::<4>().0 {
            out.extend_from_slice(&[pick(px, self.occlusion), pick(px, self.roughness), pick(px, self.metallic), 255]);
        }
        out
    }
}

/// Splits a texture path into the picture's path and its channel list (`"rock.png#roughness=a"`).
/// A `#` part without `=` is an asset label (`model.glb#Texture0`) and stays in the path.
pub fn split_packed(path: &str) -> Result<(&str, Option<Packing>), String> {
    match path.rsplit_once('#') {
        Some((picture, list)) if list.contains('=') => {
            let packing = Packing::parse(list).map_err(|e| format!("in the texture path `{path}`: {e}"))?;
            Ok((picture, Some(packing)))
        }
        _ => Ok((path, None)),
    }
}

/// A texture to make from a picture's channels once the picture has loaded.
struct Request {
    source: Handle<Image>,
    target: Handle<Image>,
    packing: Packing,
}

/// Requests from anywhere a texture path is read, including scene files as they load (where
/// there's no World to put them in).
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());

/// Asks for `target` to be made from `source`'s channels. `target` should be [`placeholder`]
/// until then.
pub fn request_packed(source: Handle<Image>, target: Handle<Image>, packing: Packing) {
    REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).push(Request { source, target, packing });
}

/// What a packed texture shows until its picture has loaded: white, so the material's own
/// values show.
pub fn placeholder() -> Image {
    Image::new(Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, TextureDimension::D2, vec![255; 4], TextureFormat::Rgba8Unorm, RenderAssetUsages::default())
}

/// Loads textures for materials in game code. A path with a channel list
/// (`"textures/rock_nrm_rgh.png#roughness=a"`) makes a packed texture; any other path loads as
/// usual.
///
/// ```ignore
/// fn setup(mut textures: Textures, mut materials: ResMut<Assets<StandardMaterial>>) {
///     materials.add(StandardMaterial {
///         normal_map_texture: Some(textures.load("textures/rock_nrm_rgh.png")),
///         metallic_roughness_texture: Some(textures.load("textures/rock_nrm_rgh.png#roughness=a")),
///         ..default()
///     });
/// }
/// ```
#[derive(SystemParam)]
pub struct Textures<'w, 's> {
    server: Res<'w, AssetServer>,
    images: ResMut<'w, Assets<Image>>,
    made: Local<'s, HashMap<(String, Packing), Handle<Image>>>,
}

impl Textures<'_, '_> {
    pub fn load(&mut self, path: &str) -> Handle<Image> {
        match split_packed(path) {
            Ok((picture, Some(packing))) => {
                if let Some(handle) = self.made.get(&(picture.to_string(), packing)) {
                    return handle.clone();
                }
                let target = self.images.add(placeholder());
                request_packed(self.server.load(picture.to_string()), target.clone(), packing);
                self.made.insert((picture.to_string(), packing), target.clone());
                target
            }
            Ok((picture, None)) => self.server.load(picture.to_string()),
            Err(e) => {
                warn!("{e}");
                self.server.load(path.split('#').next().unwrap_or(path).to_string())
            }
        }
    }
}

/// A material whose textures this module looks after: a StandardMaterial, or one extending it.
pub trait StandardTextures: Material {
    fn standard(&self) -> &StandardMaterial;
}

impl StandardTextures for StandardMaterial {
    fn standard(&self) -> &StandardMaterial {
        self
    }
}

impl<E: MaterialExtension> StandardTextures for ExtendedMaterial<StandardMaterial, E> {
    fn standard(&self) -> &StandardMaterial {
        &self.base
    }
}

/// The images a material reads as numbers.
fn data_slots(m: &StandardMaterial) -> impl Iterator<Item = &Handle<Image>> {
    [&m.normal_map_texture, &m.metallic_roughness_texture, &m.occlusion_texture, &m.depth_map].into_iter().flatten()
}

/// The images a material reads as colour.
fn colour_slots(m: &StandardMaterial) -> impl Iterator<Item = &Handle<Image>> {
    [&m.base_color_texture, &m.emissive_texture].into_iter().flatten()
}

pub struct TexturesPlugin;

impl Plugin for TexturesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ImageRoles>()
            .init_resource::<TangentMeshes>()
            .add_systems(PostUpdate, (make_packed, read_data_linear, make_mipmaps.after(read_data_linear), add_tangents));
        app.add_plugins(MaterialTexturesPlugin::<StandardMaterial>::default());
    }
}

/// Follows the textures and meshes of materials of type `M` (StandardMaterial is followed
/// already; add this for a material extending it).
pub struct MaterialTexturesPlugin<M>(std::marker::PhantomData<M>);

impl<M> Default for MaterialTexturesPlugin<M> {
    fn default() -> Self {
        MaterialTexturesPlugin(std::marker::PhantomData)
    }
}

impl<M: StandardTextures> Plugin for MaterialTexturesPlugin<M> {
    fn build(&self, app: &mut App) {
        app.init_resource::<ImageRoles>().init_resource::<TangentMeshes>();
        app.add_systems(PostUpdate, (note_image_roles::<M>.before(read_data_linear), note_tangent_meshes::<M>.before(add_tangents)));
    }
}

/// Makes the packed textures whose pictures have loaded.
fn make_packed(mut images: ResMut<Assets<Image>>, mut waiting: Local<Vec<Request>>, server: Res<AssetServer>) {
    waiting.extend(REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).drain(..));
    if waiting.is_empty() {
        return;
    }
    waiting.retain(|request| {
        if server.load_state(&request.source).is_failed() {
            warn!("couldn't make a packed texture: its picture didn't load ({:?})", server.get_path(&request.source));
            return false;
        }
        // The target is part of a scene that may not have finished loading.
        let (Some(source), true) = (images.get(&request.source), images.contains(&request.target)) else { return true };
        let made = match raw_rgba8(source) {
            Ok(rgba) => {
                let size = source.texture_descriptor.size;
                let mut image = Image::new(
                    Extent3d { width: size.width, height: size.height, depth_or_array_layers: 1 },
                    TextureDimension::D2,
                    request.packing.repack(&rgba),
                    TextureFormat::Rgba8Unorm,
                    RenderAssetUsages::default(),
                );
                image.sampler = source.sampler.clone();
                image
            }
            Err(e) => {
                warn!("couldn't make a packed texture from {:?}: {e}", server.get_path(&request.source));
                return false;
            }
        };
        let _ = images.insert(&request.target, made);
        false
    });
}

/// A picture's first layer as raw RGBA8 values (sRGB-tagged pictures are not decoded: packed
/// maps hold numbers).
fn raw_rgba8(image: &Image) -> Result<Vec<u8>, String> {
    let data = image.data.as_ref().ok_or("its pixels aren't kept on the CPU")?;
    let size = image.texture_descriptor.size;
    let pixels = (size.width * size.height) as usize;
    let spread = |bytes_per: usize, read: &dyn Fn(&[u8]) -> [u8; 4]| -> Result<Vec<u8>, String> {
        if data.len() < pixels * bytes_per {
            return Err("its pixel data is shorter than its size".into());
        }
        Ok(data[..pixels * bytes_per].chunks_exact(bytes_per).flat_map(read).collect())
    };
    let hi = |p: &[u8], i: usize| p[i * 2 + 1];
    match image.texture_descriptor.format {
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => spread(4, &|p| [p[0], p[1], p[2], p[3]]),
        TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb => spread(4, &|p| [p[2], p[1], p[0], p[3]]),
        TextureFormat::R8Unorm => spread(1, &|p| [p[0], p[0], p[0], 255]),
        TextureFormat::Rg8Unorm => spread(2, &|p| [p[0], p[1], 0, 255]),
        TextureFormat::Rgba16Unorm => spread(8, &|p| [hi(p, 0), hi(p, 1), hi(p, 2), hi(p, 3)]),
        TextureFormat::R16Unorm => spread(2, &|p| [p[1], p[1], p[1], 255]),
        other => Err(format!("its format ({other:?}) can't be repacked; use a PNG, JPEG or other 8- or 16-bit picture")),
    }
}

/// Which images materials read as numbers and which as colour.
#[derive(Resource, Default)]
struct ImageRoles {
    data: HashSet<AssetId<Image>>,
    colour: HashSet<AssetId<Image>>,
    /// Data images to check (newly seen, or loaded or changed since).
    check: HashSet<AssetId<Image>>,
    /// Material images to give mipmaps (newly seen, or loaded or changed since).
    mips: HashSet<AssetId<Image>>,
    warned: HashSet<AssetId<Image>>,
}

fn note_image_roles<M: StandardTextures>(mut events: MessageReader<AssetEvent<M>>, materials: Res<Assets<M>>, mut roles: ResMut<ImageRoles>) {
    for event in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id }) = *event else { continue };
        let Some(material) = materials.get(id) else { continue };
        let m = material.standard();
        for h in colour_slots(m) {
            if roles.colour.insert(h.id()) {
                roles.mips.insert(h.id());
            }
        }
        for h in data_slots(m) {
            if roles.data.insert(h.id()) {
                roles.check.insert(h.id());
                roles.mips.insert(h.id());
            }
        }
    }
}

/// Makes data images linear (the same bytes, read without the sRGB curve).
fn read_data_linear(mut events: MessageReader<AssetEvent<Image>>, mut images: ResMut<Assets<Image>>, mut roles: ResMut<ImageRoles>, server: Res<AssetServer>) {
    for event in events.read() {
        if let AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } = *event {
            if roles.data.contains(&id) {
                roles.check.insert(id);
            }
            if roles.data.contains(&id) || roles.colour.contains(&id) {
                roles.mips.insert(id);
            }
        }
    }
    if roles.check.is_empty() {
        return;
    }
    let check: Vec<AssetId<Image>> = roles.check.iter().copied().collect();
    for id in check {
        let Some(image) = images.get(id) else { continue };
        roles.check.remove(&id);
        let format = image.texture_descriptor.format;
        if !format.is_srgb() {
            continue;
        }
        if roles.colour.contains(&id) {
            if roles.warned.insert(id) {
                warn!(
                    "{:?} is used both as a colour and as a data texture (normal, roughness, occlusion or depth map); it stays sRGB, so the data reads wrong. Use separate pictures.",
                    server.get_path(id)
                );
            }
            continue;
        }
        if let Some(mut image) = images.get_mut(id) {
            image.texture_descriptor.format = format.remove_srgb_suffix();
            if let Some(view) = image.texture_view_descriptor.as_mut()
                && let Some(f) = view.format.as_mut()
            {
                *f = f.remove_srgb_suffix();
            }
        }
    }
}

/// Gives material images mipmaps.
fn make_mipmaps(mut images: ResMut<Assets<Image>>, mut roles: ResMut<ImageRoles>, presets: Option<Res<super::RenderPresets>>) {
    if roles.mips.is_empty() {
        return;
    }
    // Pixel art keeps its single sharp level.
    if presets.is_some_and(|p| p.settings().textures == z3d_presets::Textures::Sharp) {
        roles.mips.clear();
        return;
    }
    let check: Vec<AssetId<Image>> = roles.mips.iter().copied().collect();
    for id in check {
        let Some(image) = images.get(id) else { continue };
        roles.mips.remove(&id);
        if !needs_mipmaps(image) {
            continue;
        }
        let as_data = roles.data.contains(&id);
        if let Some(mut image) = images.get_mut(id) {
            add_mipmaps(&mut image, as_data);
        }
    }
}

/// Whether an image is a single-level 2D RGBA8 picture with its pixels on the CPU.
fn needs_mipmaps(image: &Image) -> bool {
    let d = &image.texture_descriptor;
    d.mip_level_count == 1
        && d.dimension == TextureDimension::D2
        && d.size.depth_or_array_layers == 1
        && (d.size.width > 1 || d.size.height > 1)
        && matches!(d.format, TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb)
        && image.data.as_ref().is_some_and(|data| data.len() == (d.size.width * d.size.height * 4) as usize)
}

/// Adds every mipmap level to a single-level RGBA8 picture (a 2×2 box filter). Colour in an sRGB
/// picture is averaged as light; `as_data` (and linear pictures) average the stored numbers.
pub fn add_mipmaps(image: &mut Image, as_data: bool) {
    if !needs_mipmaps(image) {
        return;
    }
    let srgb = image.texture_descriptor.format == TextureFormat::Rgba8UnormSrgb && !as_data;
    let decode: Vec<f32> = (0..256).map(|v| if srgb { srgb_to_linear(v as f32 / 255.0) } else { v as f32 / 255.0 }).collect();
    let encode = |v: f32| -> u8 { ((if srgb { linear_to_srgb(v) } else { v }).clamp(0.0, 1.0) * 255.0).round() as u8 };
    let (mut w, mut h) = (image.texture_descriptor.size.width as usize, image.texture_descriptor.size.height as usize);
    let mut data = image.data.take().unwrap_or_default();
    let mut level: Vec<[f32; 4]> = data.as_chunks::<4>().0.iter().map(|p| [decode[p[0] as usize], decode[p[1] as usize], decode[p[2] as usize], p[3] as f32 / 255.0]).collect();
    let mut levels = 1;
    while w > 1 || h > 1 {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = vec![[0.0f32; 4]; nw * nh];
        for y in 0..nh {
            for x in 0..nw {
                let mut sum = [0.0f32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = level[(y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1)];
                    for ch in 0..4 {
                        sum[ch] += p[ch] * 0.25;
                    }
                }
                next[y * nw + x] = sum;
            }
        }
        data.extend(next.iter().flat_map(|p| [encode(p[0]), encode(p[1]), encode(p[2]), (p[3].clamp(0.0, 1.0) * 255.0).round() as u8]));
        level = next;
        (w, h) = (nw, nh);
        levels += 1;
    }
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Meshes drawn with normal-mapped materials.
#[derive(Resource, Default)]
struct TangentMeshes {
    wanted: HashSet<AssetId<Mesh>>,
    check: HashSet<AssetId<Mesh>>,
    warned: HashSet<AssetId<Mesh>>,
}

/// Meshes drawn with an `M` whose mesh or material changed.
type ChangedDraws<M> = (With<Mesh3d>, With<MeshMaterial3d<M>>, Or<(Changed<Mesh3d>, Changed<MeshMaterial3d<M>>)>);

fn note_tangent_meshes<M: StandardTextures>(
    changed: Query<Entity, ChangedDraws<M>>,
    all: Query<(&Mesh3d, &MeshMaterial3d<M>)>,
    materials: Res<Assets<M>>,
    mut waiting: Local<Vec<Entity>>,
    mut meshes: ResMut<TangentMeshes>,
) {
    let mut retry = Vec::new();
    for entity in changed.iter().chain(waiting.drain(..)) {
        let Ok((mesh, material)) = all.get(entity) else { continue };
        match materials.get(&material.0) {
            Some(m) if m.standard().normal_map_texture.is_some() => {
                if meshes.wanted.insert(mesh.0.id()) {
                    meshes.check.insert(mesh.0.id());
                }
            }
            Some(_) => {}
            // A scene's material may still be loading.
            None => retry.push(entity),
        }
    }
    *waiting = retry;
}

fn add_tangents(mut events: MessageReader<AssetEvent<Mesh>>, mut assets: ResMut<Assets<Mesh>>, mut meshes: ResMut<TangentMeshes>) {
    for event in events.read() {
        if let AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } = *event
            && meshes.wanted.contains(&id)
        {
            meshes.check.insert(id);
        }
    }
    if meshes.check.is_empty() {
        return;
    }
    let check: Vec<AssetId<Mesh>> = meshes.check.iter().copied().collect();
    for id in check {
        let Some(mesh) = assets.get(id) else { continue };
        meshes.check.remove(&id);
        if mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT) || mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            continue;
        }
        if !mesh.contains_attribute(Mesh::ATTRIBUTE_UV_0) || !mesh.contains_attribute(Mesh::ATTRIBUTE_NORMAL) {
            if meshes.warned.insert(id) {
                warn!("a mesh drawn with a normal map has no UVs or normals, so it can't get tangents; the normal map is ignored on it");
            }
            continue;
        }
        if let Some(mut mesh) = assets.get_mut(id)
            && let Err(e) = mesh.generate_tangents()
            && meshes.warned.insert(id)
        {
            warn!("couldn't make tangents for a normal-mapped mesh: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_lists() {
        let (picture, packing) = split_packed("textures/rock_nrm_rgh.png#roughness=a").unwrap();
        assert_eq!(picture, "textures/rock_nrm_rgh.png");
        assert_eq!(packing, Some(Packing { roughness: Some(Channel::A), ..default() }));
        let (_, all) = split_packed("orm.png#occlusion=r, roughness=g, metallic=b").unwrap();
        assert_eq!(all, Some(Packing { occlusion: Some(Channel::R), roughness: Some(Channel::G), metallic: Some(Channel::B) }));
        // Asset labels stay in the path.
        assert_eq!(split_packed("model.glb#Texture0").unwrap(), ("model.glb#Texture0", None));
        assert_eq!(split_packed("model.glb#Texture0#roughness=g").unwrap().0, "model.glb#Texture0");
        assert!(split_packed("a.png#roughness=x").unwrap_err().contains("isn't a channel"));
        assert!(split_packed("a.png#shine=a").unwrap_err().contains("isn't a packed map"));
        assert!(split_packed("a.png#roughness=a,roughness=g").unwrap_err().contains("twice"));
    }

    #[test]
    fn repacks_into_bevys_layout() {
        // Terrain3D's _nrm_rgh: normal in RGB, roughness in alpha.
        let packing = Packing { roughness: Some(Channel::A), ..default() };
        assert_eq!(packing.repack(&[10, 20, 30, 200, 1, 2, 3, 4]), vec![255, 200, 255, 255, 255, 4, 255, 255]);
        let orm = Packing { occlusion: Some(Channel::R), roughness: Some(Channel::G), metallic: Some(Channel::B) };
        assert_eq!(orm.repack(&[10, 20, 30, 40]), vec![10, 20, 30, 255]);
    }

    #[test]
    fn reads_raw_values() {
        let mut image = Image::new(Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, TextureDimension::D2, vec![1, 2, 3, 4], TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default());
        assert_eq!(raw_rgba8(&image).unwrap(), vec![1, 2, 3, 4]);
        image.texture_descriptor.format = TextureFormat::Bgra8Unorm;
        assert_eq!(raw_rgba8(&image).unwrap(), vec![3, 2, 1, 4]);
    }

    #[test]
    fn mipmaps() {
        let mut image = Image::new(Extent3d { width: 4, height: 2, depth_or_array_layers: 1 }, TextureDimension::D2, [[255u8, 0, 0, 255], [0, 0, 0, 255]].repeat(4).concat(), TextureFormat::Rgba8Unorm, RenderAssetUsages::default());
        add_mipmaps(&mut image, false);
        // 4×2, 2×1, 1×1.
        assert_eq!(image.texture_descriptor.mip_level_count, 3);
        let data = image.data.as_ref().unwrap();
        assert_eq!(data.len(), (8 + 2 + 1) * 4);
        assert_eq!(&data[32..36], &[128, 0, 0, 255]);
        // An sRGB colour picture averages light: half white is brighter than 128.
        let mut srgb = Image::new(Extent3d { width: 2, height: 1, depth_or_array_layers: 1 }, TextureDimension::D2, vec![255, 255, 255, 255, 0, 0, 0, 255], TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default());
        add_mipmaps(&mut srgb, false);
        assert_eq!(srgb.data.as_ref().unwrap()[8], 188);
        // Already has levels: left alone.
        let before = srgb.data.clone();
        add_mipmaps(&mut srgb, false);
        assert_eq!(srgb.data, before);
    }

    #[test]
    fn data_textures_turn_linear_and_meshes_get_tangents() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::image::ImagePlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .add_plugins(TexturesPlugin);
        let srgb = || Image::new(Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, TextureDimension::D2, vec![128, 128, 255, 90], TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default());
        let world = app.world_mut();
        let (normal, colour, both) = {
            let mut images = world.resource_mut::<Assets<Image>>();
            (images.add(srgb()), images.add(srgb()), images.add(srgb()))
        };
        let packed = world.resource_mut::<Assets<Image>>().add(placeholder());
        request_packed(normal.clone(), packed.clone(), Packing { roughness: Some(Channel::A), ..default() });
        let mesh = world.resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
        let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
            base_color_texture: Some(colour.clone()),
            emissive_texture: Some(both.clone()),
            normal_map_texture: Some(normal.clone()),
            occlusion_texture: Some(both.clone()),
            metallic_roughness_texture: Some(packed.clone()),
            ..default()
        });
        world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(material)));
        for _ in 0..3 {
            app.update();
        }
        let images = app.world().resource::<Assets<Image>>();
        assert_eq!(images.get(&normal).unwrap().texture_descriptor.format, TextureFormat::Rgba8Unorm);
        assert_eq!(images.get(&colour).unwrap().texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
        // Used both ways: stays a colour.
        assert_eq!(images.get(&both).unwrap().texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
        let made = images.get(&packed).unwrap();
        assert_eq!(made.data.as_deref(), Some(&[255, 90, 255, 255][..]));
        assert!(app.world().resource::<Assets<Mesh>>().get(&mesh).unwrap().contains_attribute(Mesh::ATTRIBUTE_TANGENT));
    }
}
