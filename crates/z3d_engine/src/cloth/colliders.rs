//! The shapes a cloth collides with beside the game's physics bodies: spheres, capsules and
//! boxes that follow its wearer's bones. They're fitted to the wearer's body by themselves
//! (`[collide] body = true`) or listed in the cloth file (`[[collider]]`).
//!
//! Fitting: every vertex of the body's meshes belongs to the bone that moves it most. Each
//! bone's vertices get the capsule (or sphere) that follows their longest direction. Bones
//! with few vertices or thin shapes (fingers, toes, the face's bones) get none.

use bevy::prelude::*;

use super::def::{ColliderDef, ColliderShape};

/// A collider's shape, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Sphere { radius: f32 },
    /// Along its own Y axis; `half_length` is from its middle to the centre of a round end.
    Capsule { radius: f32, half_length: f32 },
    Box { half: Vec3 },
}

impl Shape {
    /// How far a point (in the shape's own space) is from its surface: negative inside.
    pub fn distance(&self, point: Vec3) -> f32 {
        match *self {
            Shape::Sphere { radius } => point.length() - radius,
            Shape::Capsule { radius, half_length } => {
                let on_axis = Vec3::new(0.0, point.y.clamp(-half_length, half_length), 0.0);
                point.distance(on_axis) - radius
            }
            Shape::Box { half } => {
                let q = point.abs() - half;
                q.max(Vec3::ZERO).length() + q.max_element().min(0.0)
            }
        }
    }

    /// The radius of the ball around it.
    pub fn bound(&self) -> f32 {
        match *self {
            Shape::Sphere { radius } => radius,
            Shape::Capsule { radius, half_length } => radius + half_length,
            Shape::Box { half } => half.length(),
        }
    }

    pub fn volume(&self) -> f32 {
        let pi = std::f32::consts::PI;
        match *self {
            Shape::Sphere { radius } => 4.0 / 3.0 * pi * radius.powi(3),
            Shape::Capsule { radius, half_length } => 4.0 / 3.0 * pi * radius.powi(3) + pi * radius * radius * 2.0 * half_length,
            Shape::Box { half } => 8.0 * half.x * half.y * half.z,
        }
    }

    pub fn of(def: &ColliderDef) -> Shape {
        match def.shape {
            ColliderShape::Sphere => Shape::Sphere { radius: def.radius },
            ColliderShape::Capsule => Shape::Capsule { radius: def.radius, half_length: def.length / 2.0 },
            ColliderShape::Box => Shape::Box { half: Vec3::from_array(def.size) / 2.0 },
        }
    }
}

/// A fitted shape, in the space its points were given in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fitted {
    pub shape: Shape,
    pub center: Vec3,
    /// Turns the shape's own Y axis along its length.
    pub rotation: Quat,
}

/// The capsule (or, for a round cloud, the sphere) around most of a cloud of points: along
/// their longest direction, as thick as most of them are from that line. `None` for too few
/// points to tell.
pub fn fit(points: &[Vec3]) -> Option<Fitted> {
    if points.len() < 8 {
        return None;
    }
    let count = points.len() as f32;
    let center = points.iter().sum::<Vec3>() / count;
    // Their longest direction: the strongest direction of their spread (power iteration on
    // the covariance matrix).
    let mut spread = Mat3::ZERO;
    for point in points {
        let d = *point - center;
        spread += Mat3::from_cols(d * d.x, d * d.y, d * d.z);
    }
    let diagonal = Vec3::new(spread.x_axis.x, spread.y_axis.y, spread.z_axis.z);
    let mut axis = if diagonal.x >= diagonal.y && diagonal.x >= diagonal.z {
        Vec3::X
    } else if diagonal.y >= diagonal.z {
        Vec3::Y
    } else {
        Vec3::Z
    };
    for _ in 0..48 {
        let next = spread * axis;
        if next.length_squared() < 1.0e-20 {
            break;
        }
        axis = next.normalize();
    }
    let mut along: Vec<f32> = points.iter().map(|p| (*p - center).dot(axis)).collect();
    let mut away: Vec<f32> = points.iter().map(|p| ((*p - center) - axis * (*p - center).dot(axis)).length()).collect();
    along.sort_by(f32::total_cmp);
    away.sort_by(f32::total_cmp);
    let share = |sorted: &[f32], s: f32| sorted[((sorted.len() - 1) as f32 * s).round() as usize];
    let (low, high) = (share(&along, 0.03), share(&along, 0.97));
    let radius = share(&away, 0.65);
    if radius <= 0.0 {
        return None;
    }
    let middle = center + axis * (low + high) / 2.0;
    let half_length = (high - low) / 2.0 - radius;
    if half_length < radius * 0.2 {
        // As wide as long: a sphere, as big as most of the points are from its middle.
        let mut from_middle: Vec<f32> = points.iter().map(|p| p.distance(center)).collect();
        from_middle.sort_by(f32::total_cmp);
        return Some(Fitted { shape: Shape::Sphere { radius: share(&from_middle, 0.65) }, center, rotation: Quat::IDENTITY });
    }
    Some(Fitted { shape: Shape::Capsule { radius, half_length }, center: middle, rotation: Quat::from_rotation_arc(Vec3::Y, axis) })
}

/// Which of a body's fitted shapes a cloth gets: not the thin ones (under `thin` metres:
/// fingers), and at most `most`, the biggest first. Returns their indices.
pub fn choose(fitted: &[Fitted], thin: f32, most: usize) -> Vec<usize> {
    let radius = |f: &Fitted| match f.shape {
        Shape::Sphere { radius } | Shape::Capsule { radius, .. } => radius,
        Shape::Box { half } => half.min_element(),
    };
    let mut chosen: Vec<usize> = (0..fitted.len()).filter(|&i| radius(&fitted[i]) >= thin).collect();
    chosen.sort_by(|&a, &b| fitted[b].shape.volume().total_cmp(&fitted[a].shape.volume()).then(a.cmp(&b)));
    chosen.truncate(most);
    chosen.sort_unstable();
    chosen
}

/// A fitted or listed collider as a cloth file's `[[collider]]`.
pub fn to_def(bone: Option<&str>, shape: Shape, offset: Vec3, rotation: Quat) -> ColliderDef {
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    let degrees = [x.to_degrees(), y.to_degrees(), z.to_degrees()].map(|d| if d.abs() < 0.05 { 0.0 } else { d });
    let mut def = ColliderDef { bone: bone.map(str::to_string), offset: offset.to_array(), rotation: degrees, ..default() };
    match shape {
        Shape::Sphere { radius } => {
            def.shape = ColliderShape::Sphere;
            def.radius = radius;
            def.rotation = [0.0; 3];
        }
        Shape::Capsule { radius, half_length } => {
            def.shape = ColliderShape::Capsule;
            def.radius = radius;
            def.length = half_length * 2.0;
        }
        Shape::Box { half } => {
            def.shape = ColliderShape::Box;
            def.size = (half * 2.0).to_array();
        }
    }
    def
}

/// A listed collider's place on its bone.
pub fn pose_of(def: &ColliderDef) -> (Vec3, Quat) {
    let [x, y, z] = def.rotation.map(f32::to_radians);
    (Vec3::from_array(def.offset), Quat::from_euler(EulerRot::XYZ, x, y, z))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Points on a tube of `radius` around the segment from `a` to `b`.
    fn tube(a: Vec3, b: Vec3, radius: f32) -> Vec<Vec3> {
        let axis = (b - a).normalize();
        let side = axis.any_orthonormal_vector();
        let other = axis.cross(side);
        let mut points = Vec::new();
        for ring in 0..=20 {
            let at = a.lerp(b, ring as f32 / 20.0);
            for step in 0..12 {
                let angle = step as f32 / 12.0 * std::f32::consts::TAU;
                points.push(at + (side * angle.cos() + other * angle.sin()) * radius);
            }
        }
        points
    }

    #[test]
    fn a_limb_gets_a_capsule_along_it() {
        let (a, b) = (Vec3::new(1.0, 1.0, 0.0), Vec3::new(1.4, 1.3, 0.2));
        let fitted = fit(&tube(a, b, 0.05)).unwrap();
        let Shape::Capsule { radius, half_length } = fitted.shape else { panic!("{fitted:?}") };
        assert!((radius - 0.05).abs() < 0.003, "{radius}");
        assert!((fitted.center - (a + b) / 2.0).length() < 0.01, "{:?}", fitted.center);
        let length = a.distance(b);
        assert!((half_length + radius - length / 2.0).abs() < 0.04, "{half_length}");
        let along = fitted.rotation * Vec3::Y;
        assert!(along.dot((b - a).normalize()).abs() > 0.999);
        // The tube's own points are on its surface.
        for point in tube(a, b, 0.05).iter().skip(24).take(12) {
            let local = fitted.rotation.inverse() * (*point - fitted.center);
            assert!(fitted.shape.distance(local).abs() < 0.005);
        }
    }

    #[test]
    fn a_round_cloud_gets_a_sphere_and_a_few_points_nothing() {
        let mut points = Vec::new();
        for i in 0..400 {
            // A spiral over a ball of radius 0.1 at (0, 2, 0).
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / 400.0;
            let r = (1.0 - y * y).sqrt();
            let angle = i as f32 * 2.399_963;
            points.push(Vec3::new(0.0, 2.0, 0.0) + Vec3::new(r * angle.cos(), y, r * angle.sin()) * 0.1);
        }
        let fitted = fit(&points).unwrap();
        let Shape::Sphere { radius } = fitted.shape else { panic!("{fitted:?}") };
        assert!((radius - 0.1).abs() < 0.005 && (fitted.center - Vec3::new(0.0, 2.0, 0.0)).length() < 0.01);
        assert!(fit(&points[..5]).is_none());
    }

    #[test]
    fn distances_are_signed() {
        assert!((Shape::Sphere { radius: 1.0 }.distance(Vec3::new(0.0, 0.25, 0.0)) + 0.75).abs() < 1e-6);
        let capsule = Shape::Capsule { radius: 0.5, half_length: 1.0 };
        assert!((capsule.distance(Vec3::new(0.0, 2.0, 0.0)) - 0.5).abs() < 1e-6);
        assert!((capsule.distance(Vec3::new(0.25, 0.9, 0.0)) + 0.25).abs() < 1e-6);
        let cube = Shape::Box { half: Vec3::ONE };
        assert!((cube.distance(Vec3::new(2.0, 0.0, 0.0)) - 1.0).abs() < 1e-6);
        assert!((cube.distance(Vec3::new(0.5, 0.0, 0.0)) + 0.5).abs() < 1e-6);
    }

    #[test]
    fn thin_shapes_are_left_out_and_the_biggest_kept() {
        let at = |radius: f32| Fitted { shape: Shape::Sphere { radius }, center: Vec3::ZERO, rotation: Quat::IDENTITY };
        let fitted = [at(0.01), at(0.2), at(0.05), at(0.1), at(0.3)];
        assert_eq!(choose(&fitted, 0.02, 3), vec![1, 3, 4]);
        assert_eq!(choose(&fitted, 0.02, 10), vec![1, 2, 3, 4]);
    }

    #[test]
    fn a_shape_writes_to_a_file_and_back() {
        let rotation = Quat::from_euler(EulerRot::XYZ, 0.3, -0.2, 1.0);
        let def = to_def(Some("Arm"), Shape::Capsule { radius: 0.06, half_length: 0.12 }, Vec3::new(0.0, 0.1, 0.0), rotation);
        assert_eq!(Shape::of(&def), Shape::Capsule { radius: 0.06, half_length: 0.12 });
        let (offset, back) = pose_of(&def);
        assert!(offset.distance(Vec3::new(0.0, 0.1, 0.0)) < 1e-6 && back.angle_between(rotation) < 2e-3);
    }
}
