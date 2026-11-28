//! Noise for effects, the same on every computer: integer hashes (PCG, after Jarzynski & Olano
//! 2020), smooth 3D gradient noise, and curl noise from it (a divergence-free flow: smoke and
//! motes swirl without bunching up or thinning out).

use bevy::math::Vec3;

/// A 32-bit integer hash (PCG): the same bits on the CPU and in shaders.
#[inline]
pub fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

/// 0..1 from an integer.
#[inline]
pub fn urand(v: u32) -> f32 {
    pcg(v) as f32 * (1.0 / 4_294_967_296.0)
}

fn hash3(x: i32, y: i32, z: i32) -> u32 {
    pcg((x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f))
}

fn gradient(h: u32) -> Vec3 {
    // 12 cube-edge directions (Perlin's improved noise).
    match h % 12 {
        0 => Vec3::new(1.0, 1.0, 0.0),
        1 => Vec3::new(-1.0, 1.0, 0.0),
        2 => Vec3::new(1.0, -1.0, 0.0),
        3 => Vec3::new(-1.0, -1.0, 0.0),
        4 => Vec3::new(1.0, 0.0, 1.0),
        5 => Vec3::new(-1.0, 0.0, 1.0),
        6 => Vec3::new(1.0, 0.0, -1.0),
        7 => Vec3::new(-1.0, 0.0, -1.0),
        8 => Vec3::new(0.0, 1.0, 1.0),
        9 => Vec3::new(0.0, -1.0, 1.0),
        10 => Vec3::new(0.0, 1.0, -1.0),
        _ => Vec3::new(0.0, -1.0, -1.0),
    }
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Gradient noise, about -1..1, with salt picking an independent field.
pub fn noise3(p: Vec3, salt: u32) -> f32 {
    let i = p.floor();
    let f = p - i;
    let (x, y, z) = (i.x as i32, i.y as i32, i.z as i32);
    let corner = |dx: i32, dy: i32, dz: i32| {
        let g = gradient(hash3(x + dx, y + dy, z + dz) ^ salt);
        g.dot(f - Vec3::new(dx as f32, dy as f32, dz as f32))
    };
    let (u, v, w) = (fade(f.x), fade(f.y), fade(f.z));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), u);
    let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), u);
    let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), u);
    let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), u);
    lerp(lerp(x00, x10, v), lerp(x01, x11, v), w)
}

/// Curl noise: the curl of three independent noise fields, so the flow neither converges nor
/// diverges. Components are about -1..1.
pub fn curl3(p: Vec3) -> Vec3 {
    const E: f32 = 0.05;
    let field = |q: Vec3| Vec3::new(noise3(q, 0x1234), noise3(q, 0x9e37), noise3(q, 0x5bd1));
    let dx = (field(p + Vec3::X * E) - field(p - Vec3::X * E)) / (2.0 * E);
    let dy = (field(p + Vec3::Y * E) - field(p - Vec3::Y * E)) / (2.0 * E);
    let dz = (field(p + Vec3::Z * E) - field(p - Vec3::Z * E)) / (2.0 * E);
    // curl F = (dFz/dy - dFy/dz, dFx/dz - dFz/dx, dFy/dx - dFx/dy), scaled to about unit size.
    Vec3::new(dy.z - dz.y, dz.x - dx.z, dx.y - dy.x) * 0.35
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_repeatable_and_bounded() {
        let p = Vec3::new(1.3, -2.7, 0.4);
        assert_eq!(noise3(p, 7), noise3(p, 7));
        assert_ne!(noise3(p, 7), noise3(p, 8));
        for i in 0..200 {
            let q = Vec3::new(i as f32 * 0.37, i as f32 * -0.21, i as f32 * 0.13);
            assert!(noise3(q, 1).abs() <= 1.5);
            assert!(curl3(q).length() < 3.0);
        }
        // PCG matches the original's (and the shaders') bits.
        assert_eq!(pcg(0), 129708002);
        assert_eq!(pcg(12345), 4099845390);
        assert_eq!(pcg(u32::MAX), 3861530882);
    }
}
