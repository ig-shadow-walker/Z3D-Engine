//! The control map's packed pixel: which ground textures a vertex shows and how.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): `terrain_3d_util.h` and `doc/docs/controlmap_format.md`.
//!
//! Each pixel is a `u32` bit field, from the highest bits down:
//!
//! | bits  | what                              | range |
//! |-------|-----------------------------------|-------|
//! | 32-28 | base texture id                   | 0-31  |
//! | 27-23 | overlay texture id                | 0-31  |
//! | 22-15 | blend from base to overlay        | 0-255 |
//! | 14-11 | UV angle, in 22.5° steps          | 0-15  |
//! | 10-8  | UV scale (see [`Control::uv_scale`]) | 0-7 |
//! | 7-4   | reserved                          |       |
//! | 3     | hole                              | 0-1   |
//! | 2     | navigation                        | 0-1   |
//! | 1     | autoshader                        | 0-1   |
//!
//! The shader decodes the same bits, so the layout can't change.

/// One control map pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Control(pub u32);

/// What a new region's control map holds: the autoshader on, nothing else (Terrain3D's
/// `COLOR_CONTROL`).
pub const CONTROL_DEFAULT: Control = Control(1);

// The bit codecs, named as in Terrain3D's util (enc_* / get_*).
pub const fn enc_base(base: u32) -> u32 {
    (base & 0x1F) << 27
}
pub const fn get_base(pixel: u32) -> u32 {
    pixel >> 27 & 0x1F
}
pub const fn enc_overlay(overlay: u32) -> u32 {
    (overlay & 0x1F) << 22
}
pub const fn get_overlay(pixel: u32) -> u32 {
    pixel >> 22 & 0x1F
}
pub const fn enc_blend(blend: u32) -> u32 {
    (blend & 0xFF) << 14
}
pub const fn get_blend(pixel: u32) -> u32 {
    pixel >> 14 & 0xFF
}
pub const fn enc_uv_rotation(rotation: u32) -> u32 {
    (rotation & 0xF) << 10
}
pub const fn get_uv_rotation(pixel: u32) -> u32 {
    pixel >> 10 & 0xF
}
pub const fn enc_uv_scale(scale: u32) -> u32 {
    (scale & 0x7) << 7
}
pub const fn get_uv_scale(pixel: u32) -> u32 {
    pixel >> 7 & 0x7
}
pub const fn enc_hole(hole: bool) -> u32 {
    (hole as u32) << 2
}
pub const fn is_hole(pixel: u32) -> bool {
    pixel >> 2 & 0x1 == 1
}
pub const fn enc_nav(nav: bool) -> u32 {
    (nav as u32) << 1
}
pub const fn is_nav(pixel: u32) -> bool {
    pixel >> 1 & 0x1 == 1
}
pub const fn enc_auto(auto: bool) -> u32 {
    auto as u32
}
pub const fn is_auto(pixel: u32) -> bool {
    pixel & 0x1 == 1
}

/// The UV scale percentages the 3 bits stand for, by their value (Terrain3D's
/// `get_control_scale`): 0 is 100%, 1-4 grow it, 5-7 shrink it.
pub const UV_SCALES: [f32; 8] = [0.0, 20.0, 40.0, 60.0, 80.0, -60.0, -40.0, -20.0];

impl Control {
    /// A pixel from its parts. `blend` is 0-1, `angle` degrees (22.5° steps), `scale` a
    /// percentage change from [`UV_SCALES`] (the nearest is kept).
    #[allow(clippy::too_many_arguments)]
    pub fn new(base: u32, overlay: u32, blend: f32, angle: f32, scale: f32, hole: bool, navigation: bool, auto: bool) -> Self {
        let mut c = Control(0).with_base(base).with_overlay(overlay).with_blend(blend).with_angle(angle).with_uv_scale(scale);
        c.0 |= enc_hole(hole) | enc_nav(navigation) | enc_auto(auto);
        c
    }
    pub fn base(self) -> u32 {
        get_base(self.0)
    }
    pub fn with_base(self, base: u32) -> Self {
        Control((self.0 & !(0x1F << 27)) | enc_base(base.min(31)))
    }
    pub fn overlay(self) -> u32 {
        get_overlay(self.0)
    }
    pub fn with_overlay(self, overlay: u32) -> Self {
        Control((self.0 & !(0x1F << 22)) | enc_overlay(overlay.min(31)))
    }
    /// The blend from base to overlay, 0-1 (stored in 1/255 steps).
    pub fn blend(self) -> f32 {
        get_blend(self.0) as f32 / 255.0
    }
    pub fn with_blend(self, blend: f32) -> Self {
        let b = (blend * 255.0).round().clamp(0.0, 255.0) as u32;
        Control((self.0 & !(0xFF << 14)) | enc_blend(b))
    }
    /// The texture's rotation in degrees, 0-337.5.
    pub fn angle(self) -> f32 {
        get_uv_rotation(self.0) as f32 * 22.5
    }
    pub fn with_angle(self, degrees: f32) -> Self {
        let r = (degrees / 22.5).round().clamp(0.0, 15.0) as u32;
        Control((self.0 & !(0xF << 10)) | enc_uv_rotation(r))
    }
    /// The texture's scale change in percent: 0, 20, 40, 60, 80, -60, -40 or -20.
    pub fn uv_scale(self) -> f32 {
        UV_SCALES[get_uv_scale(self.0) as usize]
    }
    pub fn with_uv_scale(self, percent: f32) -> Self {
        // Terrain3D's set_control_scale: -60..80 in steps of 20, mapped to the stored order.
        const ALIGN: [u32; 8] = [5, 6, 7, 0, 1, 2, 3, 4];
        let i = ((percent + 60.0) / 20.0).round().clamp(0.0, 7.0) as usize;
        Control((self.0 & !(0x7 << 7)) | enc_uv_scale(ALIGN[i]))
    }
    /// The multiplier the shader applies to UVs for this scale (its `DECODE_SCALE`). It's half
    /// of `1 - percent / 100`: Terrain3D's formula carries the half, so 0% is 0.5.
    pub fn uv_scale_factor(self) -> f32 {
        0.9 - (((get_uv_scale(self.0) + 3) % 8) + 1) as f32 * 0.1
    }
    pub fn hole(self) -> bool {
        is_hole(self.0)
    }
    pub fn with_hole(self, hole: bool) -> Self {
        Control((self.0 & !(1 << 2)) | enc_hole(hole))
    }
    pub fn navigation(self) -> bool {
        is_nav(self.0)
    }
    pub fn with_navigation(self, nav: bool) -> Self {
        Control((self.0 & !(1 << 1)) | enc_nav(nav))
    }
    pub fn auto(self) -> bool {
        is_auto(self.0)
    }
    pub fn with_auto(self, auto: bool) -> Self {
        Control((self.0 & !1) | enc_auto(auto))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_sit_where_terrain3d_puts_them() {
        // The documented encode formulas, bit for bit.
        assert_eq!(enc_base(31), 0xF800_0000);
        assert_eq!(enc_overlay(31), 0x07C0_0000);
        assert_eq!(enc_blend(255), 0x003F_C000);
        assert_eq!(enc_uv_rotation(15), 0x0000_3C00);
        assert_eq!(enc_uv_scale(7), 0x0000_0380);
        assert_eq!(enc_hole(true), 0b100);
        assert_eq!(enc_nav(true), 0b010);
        assert_eq!(enc_auto(true), 0b001);
        // No two fields overlap, and the reserved bits stay clear.
        let all = enc_base(31) | enc_overlay(31) | enc_blend(255) | enc_uv_rotation(15) | enc_uv_scale(7) | 0b111;
        assert_eq!(all.count_ones(), 5 + 5 + 8 + 4 + 3 + 3);
        assert_eq!(all & 0x78, 0, "bits 7-4 are reserved");
        // Out of range values are masked, as in Terrain3D.
        assert_eq!(enc_base(32), 0);
    }

    #[test]
    fn round_trips_every_field() {
        let c = Control::new(12, 27, 0.5, 45.0, -40.0, true, false, true);
        assert_eq!(c.base(), 12);
        assert_eq!(c.overlay(), 27);
        assert_eq!(get_blend(c.0), 128);
        assert!((c.blend() - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(c.angle(), 45.0);
        assert_eq!(c.uv_scale(), -40.0);
        assert!(c.hole() && !c.navigation() && c.auto());
        // Changing one field leaves the others.
        let d = c.with_overlay(3).with_hole(false).with_navigation(true);
        assert_eq!((d.base(), d.overlay(), d.angle(), d.uv_scale()), (12, 3, 45.0, -40.0));
        assert!(!d.hole() && d.navigation() && d.auto());
        assert_eq!(CONTROL_DEFAULT, Control(0).with_auto(true));
    }

    #[test]
    fn uv_scale_matches_the_shader() {
        // The shader's DECODE_SCALE turns the stored value into a UV multiplier: 0% is 0.5 (the
        // formula's own half) and +20% shrinks the UVs (bigger texture).
        for (stored, percent) in UV_SCALES.iter().enumerate() {
            let c = Control(enc_uv_scale(stored as u32));
            assert_eq!(c.uv_scale(), *percent);
            assert!((c.uv_scale_factor() - 0.5 * (1.0 - percent / 100.0)).abs() < 1e-5, "{stored}: {}", c.uv_scale_factor());
            assert_eq!(Control(0).with_uv_scale(*percent).uv_scale(), *percent);
        }
        assert_eq!(Control(0).with_angle(400.0).angle(), 337.5, "clamped");
    }
}
