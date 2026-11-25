// z3d's particles, 2D and 3D. Each particle is a quad: on the CPU each vertex carries the
// particle (centre, colour, size, rotation, frame, velocity); on the GPU it carries only the
// particle's number, and the particle is worked out here from its birth time, so the GPU
// alone moves millions of them.

@if(PARTICLES_2D)
import bevy_sprite_render::mesh2d::{functions::get_world_from_local, view_bindings::view};
@else
import bevy_pbr::render::{mesh_functions::get_world_from_local, mesh_view_bindings::view};

@if(!PARTICLES_2D && DEPTH_PREPASS)
import bevy_pbr::prepass::utils::prepass_depth;

struct Look {
    // x: texture (0 circle, 1 spark, 2 square, 3 smoke, 4 ring, 5 star, 10 image),
    // y: additive, z: glow, w: soft distance.
    params: vec4<f32>,
    // x, y: flipbook columns and rows; z: facing (0 camera, 1 velocity, 2 up); w: stretch.
    frames: vec4<f32>,
    // x: computed on the GPU, y: 2D, z: flipbook fps, w: random frame.
    flags: vec4<f32>,
}

struct Sim {
    // x: the effect's time, y: rate, z: slots for the rate, w: share alive (the budget).
    clock: vec4<f32>,
    // x, y: lifetime; z: duration; w: looping.
    life: vec4<f32>,
    // x: shape, y: radius, z: cone angle (radians), w: from the surface.
    shape: vec4<f32>,
    // xyz: box size; w: line length.
    shape2: vec4<f32>,
    // xyz: direction; w: spread (radians).
    direction: vec4<f32>,
    // speed min, max; size min, max.
    speed_size: vec4<f32>,
    // rotation min, max; spin min, max (radians).
    rot_spin: vec4<f32>,
    color_a: vec4<f32>,
    color_b: vec4<f32>,
    // xyz: gravity; w: drag.
    gravity: vec4<f32>,
    // xyz: wind; w: seed.
    wind: vec4<f32>,
    // strength, scale, speed; w: delay.
    turbulence: vec4<f32>,
    // at, count, every, first slot.
    bursts: array<vec4<f32>, 4>,
    // x: t, y: size.
    size_keys: array<vec4<f32>, 8>,
    color_keys: array<vec4<f32>, 8>,
    color_times: array<vec4<f32>, 2>,
    // size keys, colour keys, bursts, all slots.
    counts: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> look: Look;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> sim: Sim;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var image: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var image_sampler: sampler;

struct Vertex {
    @builtin(instance_index) instance_index: u32,
    @location(0) center: vec3<f32>,
    @location(1) corner: vec2<f32>,
    @location(2) color: vec4<f32>,
    // size, rotation, frame, kind (0 particle, 1 trail segment); on the GPU, x is its number.
    @location(3) data: vec4<f32>,
    @location(4) velocity: vec3<f32>,
}

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // frame, kind, seed.
    @location(2) info: vec3<f32>,
}

// Random numbers from a particle's number and life.
fn hash(x: u32) -> u32 {
    var v = x * 747796405u + 2891336453u;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (w >> 22u) ^ w;
}
fn rand(seed: u32, i: u32) -> f32 {
    return f32(hash(seed ^ hash(i)) >> 8u) / 16777216.0;
}

// The same swirl as the CPU's turbulence.
fn swirl(p: vec3<f32>, t: f32) -> vec3<f32> {
    return vec3<f32>(
        sin(p.y * 1.7 + cos(p.z * 1.3 + t)),
        sin(p.z * 1.9 + cos(p.x * 1.1 + t)),
        sin(p.x * 1.5 + cos(p.y * 1.2 + t)),
    );
}

fn spread_dir(axis: vec3<f32>, degrees_rad: f32, a: f32, b: f32) -> vec3<f32> {
    if degrees_rad <= 0.0 {
        return axis;
    }
    let cos_max = cos(min(degrees_rad, 3.14159265));
    let z = 1.0 - a * (1.0 - cos_max);
    let phi = b * 6.2831853;
    let r = sqrt(max(1.0 - z * z, 0.0));
    let local = vec3<f32>(r * cos(phi), r * sin(phi), z);
    // Turn +Z to the axis.
    let up = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(axis.z) > 0.999);
    let x = normalize(cross(up, axis));
    let y = cross(axis, x);
    return x * local.x + y * local.y + axis * local.z;
}

struct GpuParticle {
    alive: bool,
    center: vec3<f32>,
    velocity: vec3<f32>,
    size: f32,
    rotation: f32,
    color: vec4<f32>,
    frame: f32,
    seed: u32,
}

fn curve_size(t: f32) -> f32 {
    let n = i32(sim.counts.x);
    if n <= 1 || t <= sim.size_keys[0].x {
        return sim.size_keys[0].y;
    }
    for (var k = 1; k < 8; k++) {
        if k >= n { break; }
        if t <= sim.size_keys[k].x {
            let a = sim.size_keys[k - 1];
            let b = sim.size_keys[k];
            return mix(a.y, b.y, (t - a.x) / max(b.x - a.x, 1e-6));
        }
    }
    return sim.size_keys[n - 1].y;
}

fn color_time(k: i32) -> f32 {
    return sim.color_times[k / 4][k % 4];
}

fn curve_color(t: f32) -> vec4<f32> {
    let n = i32(sim.counts.y);
    if n <= 1 || t <= color_time(0) {
        return sim.color_keys[0];
    }
    for (var k = 1; k < 8; k++) {
        if k >= n { break; }
        if t <= color_time(k) {
            let ta = color_time(k - 1);
            let tb = color_time(k);
            return mix(sim.color_keys[k - 1], sim.color_keys[k], (t - ta) / max(tb - ta, 1e-6));
        }
    }
    return sim.color_keys[n - 1];
}

// A GPU particle at this moment, from its number.
fn gpu_particle(index: u32) -> GpuParticle {
    var p: GpuParticle;
    p.alive = false;
    let i = f32(index);
    if i >= sim.counts.w * sim.clock.w {
        return p;
    }
    let time = sim.clock.x - sim.turbulence.w;
    if time < 0.0 {
        return p;
    }
    let duration = sim.life.z;
    let looping = sim.life.w > 0.5;
    var birth = -1.0;
    var round = 0.0;
    let slots = sim.clock.z;
    let rate = sim.clock.y;
    if i < slots {
        // A slot of the rate's: born again every `slots / rate` seconds.
        if rate <= 0.0 || time * rate < i {
            return p;
        }
        round = floor((time * rate - i) / slots);
        if duration > 0.0 && !looping {
            if duration * rate <= i {
                return p;
            }
            round = min(round, floor((duration * rate - i) / slots));
        }
        birth = (i + round * slots) / rate;
    } else {
        // A burst's.
        for (var b = 0; b < 4; b++) {
            if b >= i32(sim.counts.z) { break; }
            let burst = sim.bursts[b];
            if i >= burst.w && i < burst.w + burst.y {
                var t = time;
                var base = 0.0;
                if duration > 0.0 && looping {
                    round = floor(t / duration);
                    base = round * duration;
                    t = t - base;
                    if t < burst.x {
                        if round < 1.0 { return p; }
                        round = round - 1.0;
                        base = base - duration;
                        t = t + duration;
                    }
                }
                if t < burst.x {
                    return p;
                }
                var fired = burst.x;
                if burst.z > 0.0 {
                    var times = floor((t - burst.x) / burst.z);
                    if duration > 0.0 {
                        times = min(times, floor((duration - burst.x - 1e-4) / burst.z));
                    }
                    fired = burst.x + times * burst.z;
                    round = round * 1000.0 + times;
                }
                birth = base + fired;
            }
        }
        if birth < 0.0 {
            return p;
        }
    }
    let seed = hash(index * 7919u + u32(round) * 104729u + u32(sim.wind.w));
    let age = time - birth;
    let lifetime = mix(sim.life.x, sim.life.y, rand(seed, 1u));
    if age < 0.0 || age > lifetime {
        return p;
    }
    let two_d = look.flags.y > 0.5;

    // Where in the shape, and which way.
    var pos = vec3<f32>(0.0);
    var dir = sim.direction.xyz;
    let kind = i32(sim.shape.x);
    let r1 = rand(seed, 2u);
    let r2 = rand(seed, 3u);
    let r3 = rand(seed, 4u);
    if kind == 1 || kind == 2 {
        let z = r1 * 2.0 - 1.0;
        let a = r2 * 6.2831853;
        let rr = sqrt(max(1.0 - z * z, 0.0));
        var d = vec3<f32>(rr * cos(a), rr * sin(a), z);
        if two_d { d = normalize(vec3<f32>(cos(a), sin(a), 0.0)); }
        if kind == 2 { d.y = abs(d.y); }
        let radius = select(sim.shape.y * pow(r3, 1.0 / 3.0), sim.shape.y, sim.shape.w > 0.5);
        pos = d * radius;
        dir = d;
    } else if kind == 3 {
        let a = r1 * 6.2831853;
        let rr = sim.shape.y * sqrt(r2);
        pos = select(vec3<f32>(cos(a) * rr, 0.0, sin(a) * rr), vec3<f32>((r2 * 2.0 - 1.0) * sim.shape.y, 0.0, 0.0), two_d);
        if two_d {
            let ang = (r3 * 2.0 - 1.0) * sim.shape.z;
            dir = vec3<f32>(sin(ang), cos(ang), 0.0);
        } else {
            dir = spread_dir(vec3<f32>(0.0, 1.0, 0.0), sim.shape.z, r3, rand(seed, 5u));
        }
    } else if kind == 4 {
        pos = (vec3<f32>(r1, r2, r3) * 2.0 - 1.0) * sim.shape2.xyz * 0.5;
        dir = spread_dir(sim.direction.xyz, sim.direction.w, rand(seed, 5u), rand(seed, 6u));
    } else if kind == 5 {
        let a = r1 * 6.2831853;
        let rr = select(sim.shape.y * sqrt(r2), sim.shape.y, sim.shape.w > 0.5);
        pos = select(vec3<f32>(cos(a) * rr, 0.0, sin(a) * rr), vec3<f32>(cos(a) * rr, sin(a) * rr, 0.0), two_d);
        dir = select(normalize(pos + vec3<f32>(0.0, 1e-4, 0.0)), spread_dir(sim.direction.xyz, sim.direction.w, r3, rand(seed, 5u)), sim.direction.w > 0.0);
    } else if kind == 6 {
        pos = vec3<f32>((r1 * 2.0 - 1.0) * sim.shape2.w * 0.5, 0.0, 0.0);
        dir = spread_dir(sim.direction.xyz, sim.direction.w, r2, r3);
    } else {
        dir = spread_dir(sim.direction.xyz, sim.direction.w, r1, r2);
    }
    if two_d {
        pos.z = 0.0;
        dir = normalize(vec3<f32>(dir.xy, 0.0) + vec3<f32>(0.0, 1e-6, 0.0));
    }
    let speed = mix(sim.speed_size.x, sim.speed_size.y, rand(seed, 7u));
    let v0 = dir * speed;

    // Moved by gravity, wind and drag, worked out for its age.
    let drag = sim.gravity.w;
    let acc = sim.gravity.xyz + sim.wind.xyz * drag;
    var center: vec3<f32>;
    var vel: vec3<f32>;
    if drag > 1e-4 {
        let terminal = acc / drag;
        let fall = exp(-drag * age);
        center = pos + terminal * age + (v0 - terminal) * (1.0 - fall) / drag;
        vel = terminal + (v0 - terminal) * fall;
    } else {
        center = pos + v0 * age + 0.5 * acc * age * age;
        vel = v0 + acc * age;
    }
    if sim.turbulence.x > 0.0 {
        center += swirl(pos * sim.turbulence.y, (birth + age) * sim.turbulence.z) * sim.turbulence.x * 0.5 * age * age;
    }
    if two_d {
        center.z = 0.0;
        vel.z = 0.0;
    }
    let t = age / lifetime;
    let color = mix(sim.color_a, sim.color_b, rand(seed, 8u)) * curve_color(t);
    let frames = max(look.frames.x * look.frames.y, 1.0);
    var frame = 0.0;
    if frames > 1.0 {
        if look.flags.w > 0.5 {
            frame = floor(rand(seed, 9u) * frames);
        }
        if look.flags.z > 0.0 {
            frame = floor(frame + age * look.flags.z) % frames;
        } else if look.flags.w < 0.5 {
            frame = min(floor(t * frames), frames - 1.0);
        }
    }
    p.alive = true;
    p.center = center;
    p.velocity = vel;
    p.size = mix(sim.speed_size.z, sim.speed_size.w, rand(seed, 10u)) * curve_size(t);
    p.rotation = mix(sim.rot_spin.x, sim.rot_spin.y, rand(seed, 11u)) + mix(sim.rot_spin.z, sim.rot_spin.w, rand(seed, 12u)) * age;
    p.color = color;
    p.frame = frame;
    p.seed = seed;
    return p;
}

@vertex
fn vertex(v: Vertex) -> VertexOutput {
    var out: VertexOutput;
    var center = v.center;
    var velocity = v.velocity;
    var size = v.data.x;
    var rotation = v.data.y;
    var frame = v.data.z;
    var color = v.color;
    var seed = 0u;
    let kind = v.data.w;
    if look.flags.x > 0.5 {
        let p = gpu_particle(u32(v.data.x));
        if !p.alive {
            out.clip = vec4<f32>(0.0, 0.0, -2.0, 1.0);
            return out;
        }
        center = p.center;
        velocity = p.velocity;
        size = p.size;
        rotation = p.rotation;
        frame = p.frame;
        color = p.color;
        seed = p.seed;
    }
    let model = get_world_from_local(v.instance_index);
    let scale = length(model[0].xyz);
    let world_center = (model * vec4<f32>(center, 1.0)).xyz;
    let world_velocity = (model * vec4<f32>(velocity, 0.0)).xyz;
    size = size * scale;
    let c = (v.corner - 0.5) * size;
    var world: vec3<f32>;
    let two_d = look.flags.y > 0.5;
    let facing = look.frames.z;
    let camera = view.world_from_view[3].xyz;
    if kind > 0.5 || (facing > 0.5 && facing < 1.5) {
        // Along its motion (or a trail segment along its span).
        let span = length(world_velocity);
        let axis = select(vec3<f32>(0.0, 1.0, 0.0), world_velocity / max(span, 1e-6), span > 1e-6);
        var side: vec3<f32>;
        if two_d {
            side = vec3<f32>(-axis.y, axis.x, 0.0);
        } else {
            side = normalize(cross(axis, camera - world_center) + vec3<f32>(1e-6, 0.0, 0.0));
        }
        let length_along = select(size + span * look.frames.w, span * scale, kind > 0.5);
        world = world_center + side * c.x + axis * ((v.corner.y - 0.5) * length_along);
    } else {
        let cr = cos(rotation);
        let sr = sin(rotation);
        let rc = vec2<f32>(c.x * cr - c.y * sr, c.x * sr + c.y * cr);
        if two_d {
            world = world_center + vec3<f32>(rc, 0.0);
        } else if facing > 1.5 {
            world = world_center + vec3<f32>(rc.x, 0.0, rc.y);
        } else {
            let right = view.world_from_view[0].xyz;
            let up = view.world_from_view[1].xyz;
            world = world_center + right * rc.x + up * rc.y;
        }
    }
    out.clip = view.clip_from_world * vec4<f32>(world, 1.0);
    out.uv = v.corner;
    out.color = color;
    out.info = vec3<f32>(frame, kind, f32(seed % 1000u));
    return out;
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = fract(sin(dot(i, vec2<f32>(127.1, 311.7))) * 43758.5453);
    let b = fract(sin(dot(i + vec2<f32>(1.0, 0.0), vec2<f32>(127.1, 311.7))) * 43758.5453);
    let c = fract(sin(dot(i + vec2<f32>(0.0, 1.0), vec2<f32>(127.1, 311.7))) * 43758.5453);
    let d = fract(sin(dot(i + vec2<f32>(1.0, 1.0), vec2<f32>(127.1, 311.7))) * 43758.5453);
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

@fragment
fn fragment(
    @if(!PARTICLES_2D && DEPTH_PREPASS && MULTISAMPLED) @builtin(sample_index) sample_index: u32,
    in: VertexOutput,
) -> @location(0) vec4<f32> {
    let d = in.uv - 0.5;
    let r = length(d);
    var shape = 1.0;
    var tint = vec3<f32>(1.0);
    let texture = look.params.x;
    if in.info.y > 0.5 {
        // A trail segment: soft at its sides.
        shape = 1.0 - smoothstep(0.2, 0.5, abs(d.x));
    } else if texture > 9.5 {
        let cells = max(look.frames.xy, vec2<f32>(1.0));
        let col = in.info.x % cells.x;
        let row = floor(in.info.x / cells.x);
        let s = textureSample(image, image_sampler, (vec2<f32>(col, row) + in.uv) / cells);
        shape = s.a;
        tint = s.rgb;
    } else if texture < 0.5 {
        let a = clamp(1.0 - r * 2.0, 0.0, 1.0);
        shape = a * a;
    } else if texture < 1.5 {
        shape = pow(clamp(1.0 - r * 2.0, 0.0, 1.0), 3.0) * 1.6;
    } else if texture < 2.5 {
        shape = 1.0;
    } else if texture < 3.5 {
        let a = clamp(1.0 - r * 2.0, 0.0, 1.0);
        let n = noise(in.uv * 4.0 + vec2<f32>(in.info.z * 0.37, in.info.z * 0.11)) * 0.6 + noise(in.uv * 9.0 + in.info.z) * 0.4;
        shape = clamp(a * a * (0.45 + n), 0.0, 1.0);
    } else if texture < 4.5 {
        shape = 1.0 - smoothstep(0.0, 0.08, abs(r - 0.36));
    } else {
        let star = clamp(1.0 - abs(d.x * d.y) * 60.0 - r * 1.8, 0.0, 1.0);
        let core = pow(clamp(1.0 - r * 3.0, 0.0, 1.0), 2.0);
        shape = max(star, core);
    }
    var alpha = clamp(in.color.a * shape, 0.0, 1.0);
@if(!PARTICLES_2D && DEPTH_PREPASS) {
    // Soft: fading where they meet what's behind them.
    if look.params.w > 0.0 {
        @if(!MULTISAMPLED) let sample_index = 0u;
        let scene = prepass_depth(in.clip, sample_index);
        let near = view.clip_from_view[3][2];
        let scene_z = near / max(scene, 1e-7);
        let own_z = near / max(in.clip.z, 1e-7);
        alpha *= clamp((scene_z - own_z) / look.params.w, 0.0, 1.0);
    }
}
    if alpha < 0.002 {
        discard;
    }
    let rgb = in.color.rgb * tint * look.params.z;
    // Premultiplied: alpha 0 adds (glow), alpha a blends.
    return vec4<f32>(rgb * alpha, select(alpha, 0.0, look.params.y > 0.5));
}
