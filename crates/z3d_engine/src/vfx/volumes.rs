//! Volumes: raymarched media (fire balls, smoke, gas, dust columns, light shafts) inside a
//! sphere, box or capsule, after Ultra Elements' Volumes.js.
//!
//! An effect brings the medium as a WESL function, spliced into the march when the volume is
//! made:
//!
//! ```wgsl
//! fn volume_sample(pw: vec3<f32>, pl: vec3<f32>) -> VolumeSample {
//!     // pw: world position; pl: -1..1 over the shape's half extents.
//!     // sigma: extinction (1/m); albedo: single-scattering albedo; emission: glow per metre
//!     // (the original's units, like `emit`).
//!     return VolumeSample(sigma, albedo, emission);
//! }
//! ```
//!
//! It can read its own numbers with `param(0)` to `param(7)` (set in [`Volume::params`]),
//! `time()`, `vol_dt` (this ray's step, to fade noise the march can't resolve), and the
//! `z3d_engine::vfx::fx` helpers (noise3, noise3v, worley3, fbm3, curl3, blackbody, hashes,
//! hg_phase, PI).
//!
//! The march is the original's: per-slab energy conserving (trapezoid slabs, no jitter), lit by
//! the sun (Henyey-Greenstein phase, one shadow tap towards it plus a wide lobe for multiple
//! scattering), the ambient light (dimmed by the sun tap), and the brightest effect light (its own
//! shadow tap), with lighting on every second occupied sample. Steps follow the volume's size on
//! screen (8 up to `max_steps`, capped at `step_cap`: 24). Rays stop at the floor (`Volume::floor`).
//!
//! ```ignore
//! let ball = volumes.add(VolumeDesc::new("Fireball", VolumeShape::Capsule, FIREBALL_WESL));
//! let v = volumes.get_mut(ball);
//! v.visible = true;
//! v.position = at;
//! v.scale = Vec3::new(0.6, 1.0, 0.6); // half extents (capsule: radius, half length)
//! v.params[0] = Vec4::new(heat, age, 0.0, 0.0);
//! ```

use bevy::prelude::*;

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

/// The shape a volume fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VolumeShape {
    /// An ellipsoid with the half extents as radii.
    #[default]
    Sphere,
    Box,
    /// Along y: radius `scale.x`, half length `scale.y` (caps included).
    Capsule,
}

/// A volume to add: its shape and medium.
#[derive(Clone, Debug)]
pub struct VolumeDesc {
    pub name: String,
    pub shape: VolumeShape,
    /// WESL defining `fn volume_sample(pw: vec3<f32>, pl: vec3<f32>) -> VolumeSample` (and any
    /// helpers it needs; no imports).
    pub sample: String,
    /// The most steps a ray takes (the original's per-volume `maxSteps`, default 32).
    pub max_steps: u32,
}

impl VolumeDesc {
    pub fn new(name: impl Into<String>, shape: VolumeShape, sample: impl Into<String>) -> Self {
        VolumeDesc { name: name.into(), shape, sample: sample.into(), max_steps: 32 }
    }
}

/// One volume, as effects steer it each frame.
#[derive(Clone, Debug)]
pub struct Volume {
    pub visible: bool,
    pub position: Vec3,
    pub rotation: Quat,
    /// Half extents (metres).
    pub scale: Vec3,
    /// The medium's own numbers (`param(0)`..`param(7)`).
    pub params: [Vec4; 8],
    /// Henyey-Greenstein asymmetry for the sun and effect lights.
    pub g: f32,
    /// The sun-shadow tap distance, as a share of the smallest half extent.
    pub shadow_tap: f32,
    pub ambient: f32,
    pub sun: f32,
    pub max_steps: u32,
    /// The highest step count whatever `max_steps` says (24, the original's high quality; up to
    /// 64 for media with fine structure, such as a cyclone's thin wall).
    pub step_cap: u32,
    /// Rays stop at this height (the floor); `None`: they don't.
    pub floor: Option<f32>,
    desc: VolumeDesc,
    shape: Option<ShapeId>,
}

/// A volume's number in [`Volumes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VolumeId(pub usize);

/// Every volume. Volumes are made once (when an effect sets up) and shown or hidden after.
#[derive(Resource, Default)]
pub struct Volumes {
    list: Vec<Volume>,
}

impl Volumes {
    /// Adds a volume (hidden until shown).
    pub fn add(&mut self, desc: VolumeDesc) -> VolumeId {
        self.list.push(Volume {
            visible: false,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            params: [Vec4::ZERO; 8],
            g: 0.3,
            shadow_tap: 0.3,
            ambient: 1.0,
            sun: 1.0,
            max_steps: desc.max_steps,
            step_cap: STEP_CAP,
            floor: Some(0.0),
            desc,
            shape: None,
        });
        VolumeId(self.list.len() - 1)
    }

    pub fn get(&self, id: VolumeId) -> &Volume {
        &self.list[id.0]
    }

    pub fn get_mut(&mut self, id: VolumeId) -> &mut Volume {
        &mut self.list[id.0]
    }

    /// Hides it (volumes stay made; show it again by setting `visible`).
    pub fn remove(&mut self, id: VolumeId) {
        self.list[id.0].visible = false;
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// The highest step count (the original's high quality `volumeSteps`).
const STEP_CAP: u32 = 24;

const HEAD: &str = r#"import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx::{fx, param, time, emit, PI, hash11, hash12, hash21, hash31, hash33, hash41, random_in_sphere, random_on_sphere, basis_from, hg_phase, noise3v, noise3, worley3, curl3, fbm3, blackbody};

struct VolumeSample {
    sigma: f32,
    albedo: vec3<f32>,
    emission: vec3<f32>,
}

// This ray's step (m): media fade noise octaves finer than about two steps.
var<private> vol_dt: f32 = 0.1;
"#;

const MARCH: &str = r#"
fn vol_rot(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(param(11u).xyz, v), dot(param(12u).xyz, v), dot(param(13u).xyz, v));
}

fn capsule_near(ro: vec3<f32>, rd: vec3<f32>, hy: f32, ra: f32) -> f32 {
    let ba = vec3<f32>(0.0, 2.0 * hy, 0.0);
    let oa = ro - vec3<f32>(0.0, -hy, 0.0);
    let baba = dot(ba, ba);
    let bard = dot(ba, rd);
    let baoa = dot(ba, oa);
    let rdoa = dot(rd, oa);
    let oaoa = dot(oa, oa);
    let a = baba - bard * bard;
    var b = baba * rdoa - baoa * bard;
    var c = baba * oaoa - baoa * baoa - ra * ra * baba;
    var h = b * b - a * c;
    if (h >= 0.0) {
        let t = (-b - sqrt(h)) / a;
        let y = baoa + t * bard;
        if (y > 0.0 && y < baba) {
            return t;
        }
        var oc = ro - vec3<f32>(0.0, hy, 0.0);
        if (y <= 0.0) {
            oc = oa;
        }
        b = dot(rd, oc);
        c = dot(oc, oc) - ra * ra;
        h = b * b - c;
        if (h > 0.0) {
            return -b - sqrt(h);
        }
    }
    return -1.0;
}

// Entry and exit along a unit ray in shape space (rotated, unscaled: t is metres).
fn volume_hit(o: vec3<f32>, d: vec3<f32>) -> vec2<f32> {
    let s = param(9u).xyz;
    if (VOLUME_SHAPE == 0) {
        let oc = o / s;
        let rd = d / s;
        let a = dot(rd, rd);
        let b = dot(oc, rd);
        let c = dot(oc, oc) - 1.0;
        var h = b * b - a * c;
        if (h < 0.0) {
            return vec2<f32>(1.0, -1.0);
        }
        h = sqrt(h);
        return vec2<f32>(-b - h, -b + h) / a;
    } else if (VOLUME_SHAPE == 1) {
        let dd = select(d, vec3<f32>(1e-6), abs(d) < vec3<f32>(1e-6));
        let m = 1.0 / dd;
        let n = m * o;
        let k = abs(m) * s;
        let t1 = -n - k;
        let t2 = -n + k;
        return vec2<f32>(max(max(t1.x, t1.y), t1.z), min(min(t2.x, t2.y), t2.z));
    }
    let ra = s.x;
    let hy = max(s.y - ra, 1e-4);
    let far = length(o) + 2.0 * (s.y + ra);
    let tb = capsule_near(o + d * far, -d, hy, ra);
    if (tb < 0.0) {
        return vec2<f32>(1.0, -1.0);
    }
    var q = o;
    q.y -= clamp(q.y, -hy, hy);
    var near = capsule_near(o, d, hy, ra);
    if (dot(q, q) < ra * ra) {
        near = 0.0;
    }
    return vec2<f32>(near, far - tb);
}

fn light_falloff(d: f32, range: f32) -> f32 {
    var x = d / range;
    x *= x;
    x *= x;
    let w = clamp(1.0 - x, 0.0, 1.0);
    return w * w / (d * d + 1.0);
}

@fragment
fn fragment(mesh: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // Front faces from outside, back faces from inside: each ray marches once.
    let inside = param(11u).w > 0.5;
    if (front == inside) {
        discard;
    }
    let cam = view.world_position;
    let center = param(8u).xyz;
    let scale = param(9u).xyz;
    let rd = normalize(mesh.world_position.xyz - cam);
    let o = vol_rot(cam - center);
    let d = vol_rot(rd);
    let hit = volume_hit(o, d);
    let t0 = max(hit.x, 0.0);
    var t1 = hit.y;
    let floor_y = param(9u).w;
    if (rd.y < -1e-5 && cam.y > floor_y) {
        t1 = min(t1, (cam.y - floor_y) / -rd.y);
    }
    if (t1 <= t0) {
        discard;
    }
    let steps = i32(param(8u).w);
    let dt = (t1 - t0) / f32(steps);
    vol_dt = dt;
    let j = 0.5;
    var t = t0 + dt * j;
    var len = dt * j;
    let light = param(10u);
    let tap = light.y;
    // The original's units: our sun as its sun (9.7 against our nominal 0.6), our ambient as its
    // sky's (about 0.6 against our nominal 0.25).
    let sun_dir = fx.sun_dir.xyz;
    let tap_s = vol_rot(sun_dir * tap);
    let sun_phase = hg_phase(dot(sun_dir, rd), light.x) * 4.0 * PI;
    let sun = fx.sun_color.rgb * 16.0 * light.w * sun_phase;
    let amb = fx.ambient.rgb * 2.4 * light.z;
    let lp = param(14u);
    let lc = param(15u).rgb;
    let has_light = lp.w > 0.0;
    var scat = vec3<f32>(0.0);
    var emitted = vec3<f32>(0.0);
    var lin = vec3<f32>(0.0);
    var tr_all = 1.0;
    var od_sun = 0.0;
    var od_l = 0.0;
    var s_p = 0.0;
    var a_p = vec3<f32>(0.0);
    var e_p = vec3<f32>(0.0);
    var lit = 0;
    for (var i = 0; i <= 64; i++) {
        if (i > steps || tr_all < 0.01) {
            break;
        }
        var sigma = s_p;
        var albedo = a_p;
        var e = e_p;
        if (i < steps) {
            let ps = o + d * t;
            let pw = cam + rd * t;
            let smp = volume_sample(pw, ps / scale);
            sigma = smp.sigma;
            albedo = smp.albedo;
            e = smp.emission;
            if (sigma > 1e-4) {
                let k = lit & 3;
                if ((k & 1) == 0 && max(albedo.r, max(albedo.g, albedo.b)) > 1e-3) {
                    if (k == 0) {
                        let s2 = volume_sample(pw + sun_dir * tap, (ps + tap_s) / scale);
                        od_sun = (sigma + s2.sigma) * tap;
                    }
                    var light_in = vec3<f32>(0.0);
                    if (has_light) {
                        var ld = lp.xyz - pw;
                        let ll = length(ld);
                        if (k == 2 || lit == 0) {
                            let dl = min(tap, ll * 0.5);
                            let step_l = ld * (dl / max(ll, 1e-4));
                            let s3 = volume_sample(pw + step_l, (ps + vol_rot(step_l)) / scale);
                            od_l = (sigma + s3.sigma) * dl;
                        }
                        let l = ld / max(ll, 1e-4);
                        light_in = lc * light_falloff(ll, lp.w) * hg_phase(dot(l, rd), light.x) * 4.0 * PI;
                    }
                    lin = sun * (exp(-od_sun) + 0.25 * exp(-0.25 * od_sun)) + amb * mix(0.35, 1.0, exp(-0.5 * od_sun))
                        + light_in * (exp(-od_l) + 0.25 * exp(-0.25 * od_l));
                }
                lit++;
            }
        } else {
            len = dt * (1.0 - j);
        }
        var sg = 0.5 * (sigma + s_p);
        var eg = 0.5 * (e + e_p);
        var ag = 0.5 * (albedo + a_p);
        if (i == 0) {
            sg = sigma;
            eg = e;
            ag = albedo;
        }
        s_p = sigma;
        a_p = albedo;
        e_p = e;
        if (sg > 1e-4) {
            let tr = exp(-sg * len);
            let a = tr_all * (1.0 - tr);
            scat += a * ag * lin;
            emitted += a * eg / sg;
            tr_all *= tr;
        } else {
            emitted += tr_all * eg * len;
        }
        t += dt;
        len = dt;
    }
    let alpha = clamp(1.0 - tr_all, 0.0, 0.999);
    if (alpha < 0.002 && dot(emitted, emitted) < 1e-6) {
        discard;
    }
    // Lit media as the pool's media are lit (the original's units to the scene's light), glow
    // through `emit`; premultiplied.
    let rgb = scat * view.exposure * 370.0 + emit(emitted);
    return vec4<f32>(rgb * fx.globals.z, alpha * fx.globals.z);
}
"#;

/// The march's WESL with `sample` spliced in.
pub fn volume_shader(shape: VolumeShape, sample: &str) -> String {
    let n = match shape {
        VolumeShape::Sphere => 0,
        VolumeShape::Box => 1,
        VolumeShape::Capsule => 2,
    };
    format!("{HEAD}\nconst VOLUME_SHAPE: i32 = {n};\n\n{sample}\n{MARCH}")
}

/// An icosphere whose faces (not just its corners) enclose the unit sphere.
fn sphere_proxy() -> Mesh {
    let mut mesh = Sphere::new(1.0).mesh().ico(2).expect("an icosphere");
    let mut inner: f32 = 1.0;
    if let (Some(bevy::mesh::VertexAttributeValues::Float32x3(p)), Some(indices)) = (mesh.attribute(Mesh::ATTRIBUTE_POSITION), mesh.indices()) {
        let idx: Vec<usize> = indices.iter().collect();
        for t in idx.chunks(3) {
            let (a, b, c) = (Vec3::from(p[t[0]]), Vec3::from(p[t[1]]), Vec3::from(p[t[2]]));
            let n = (c - b).cross(a - b).normalize_or_zero();
            inner = inner.min(n.dot(a).abs());
        }
    }
    let k = 1.01 / inner.max(0.5);
    mesh = mesh.scaled_by(Vec3::splat(k));
    mesh
}

/// Makes new volumes' shapes and passes each volume's state to them.
fn draw_volumes(
    mut volumes: ResMut<Volumes>,
    mut shapes: ResMut<FxShapes>,
    cameras: Query<(&GlobalTransform, &Camera, &Projection), With<Camera3d>>,
    lights: Query<(&PointLight, &GlobalTransform, &Visibility), With<super::lights::EffectLightPart>>,
) {
    if volumes.list.is_empty() {
        return;
    }
    let (cam_pos, px_per_m) = cameras
        .iter()
        .find(|(_, c, _)| c.is_active)
        .map_or((Vec3::new(0.0, 5.0, 10.0), 300.0), |(t, c, p)| {
            let height = c.physical_viewport_size().map_or(720.0, |s| s.y as f32);
            let f = match p {
                Projection::Perspective(p) => 1.0 / (p.fov * 0.5).tan(),
                _ => 1.0,
            };
            // Steps as the original counts them: in its half-resolution effect pixels.
            (t.translation(), 0.5 * (height * 0.5) * f)
        });
    // The brightest effect light, in the original's units (light parts carry lumens).
    let light = lights
        .iter()
        .filter(|(l, _, v)| **v != Visibility::Hidden && l.intensity > 0.0)
        .max_by(|a, b| a.0.intensity.total_cmp(&b.0.intensity))
        .map(|(l, t, _)| {
            let c = l.color.to_linear();
            let k = l.intensity / super::lights::LUMENS_PER_UNIT;
            (t.translation().extend(l.range.max(0.01)), Vec4::new(c.red * k, c.green * k, c.blue * k, 0.0))
        })
        .unwrap_or((Vec4::ZERO, Vec4::ZERO));
    for v in &mut volumes.list {
        let id = *v.shape.get_or_insert_with(|| {
            let mesh = match v.desc.shape {
                VolumeShape::Sphere => sphere_proxy(),
                _ => Cuboid::new(2.0, 2.0, 2.0).mesh().build(),
            };
            let mut desc = ShapeDesc::new(v.desc.name.clone(), mesh, format!("z3d_engine/vfx/volume/{}.wesl", v.desc.name.replace(' ', "_")), FxBlend::Premultiplied);
            desc.code = Some(volume_shader(v.desc.shape, &v.desc.sample));
            desc.double_sided = true;
            shapes.add(desc)
        });
        let shape = shapes.get_mut(id);
        shape.visible = v.visible;
        if !v.visible {
            continue;
        }
        let s = v.scale.max(Vec3::splat(1e-4));
        shape.transform = Transform { translation: v.position, rotation: v.rotation, scale: s };
        let inv = Mat3::from_quat(v.rotation.inverse());
        let r = inv.transpose();
        let local = inv * (cam_pos - v.position);
        let inside = match v.desc.shape {
            VolumeShape::Sphere => (local / s).length() < 1.02,
            VolumeShape::Box => local.abs().cmplt(s * 1.02).all(),
            VolumeShape::Capsule => {
                let hy = (s.y - s.x).max(1e-4);
                let q = Vec3::new(local.x, local.y - local.y.clamp(-hy, hy), local.z);
                q.length() < s.x * 1.02
            }
        };
        let radius = s.max_element();
        let dist = v.position.distance(cam_pos);
        let px = if dist > radius { radius * px_per_m / dist } else { f32::INFINITY };
        let steps = v.max_steps.min(v.step_cap.min(64)).min(((px / 5.0).ceil() as u32).max(8)).max(4);
        shape.params[..8].copy_from_slice(&v.params);
        shape.params[8] = v.position.extend(steps as f32);
        shape.params[9] = s.extend(v.floor.unwrap_or(-1e9));
        shape.params[10] = Vec4::new(v.g, v.shadow_tap * s.min_element(), v.ambient, v.sun);
        shape.params[11] = r.x_axis.extend(if inside { 1.0 } else { 0.0 });
        shape.params[12] = r.y_axis.extend(0.0);
        shape.params[13] = r.z_axis.extend(0.0);
        shape.params[14] = light.0;
        shape.params[15] = light.1;
    }
}

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Volumes>().add_systems(Update, draw_volumes.in_set(super::VfxSystems::Draw).before(super::shapes::draw_shapes));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_march_splices_the_medium_in() {
        let code = volume_shader(VolumeShape::Capsule, "fn volume_sample(pw: vec3<f32>, pl: vec3<f32>) -> VolumeSample { return VolumeSample(1.0, vec3<f32>(0.5), vec3<f32>(0.0)); }");
        assert!(code.contains("const VOLUME_SHAPE: i32 = 2;"));
        assert!(code.find("fn volume_sample").unwrap() < code.find("fn fragment").unwrap());
    }

    #[test]
    fn the_sphere_proxy_encloses_the_unit_sphere() {
        let mesh = sphere_proxy();
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        let idx: Vec<usize> = mesh.indices().unwrap().iter().collect();
        for t in idx.chunks(3) {
            let (a, b, c) = (Vec3::from(p[t[0]]), Vec3::from(p[t[1]]), Vec3::from(p[t[2]]));
            let n = (c - b).cross(a - b).normalize();
            assert!(n.dot(a).abs() >= 1.0);
        }
    }
}
