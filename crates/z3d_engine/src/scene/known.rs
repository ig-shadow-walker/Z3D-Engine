//! Constants, constructors and methods scene files can use, like Rust code would:
//! `Vec3::ZERO`, `Vec3::new(1.0, 2.0, 3.0)`, `Color::srgb(0.8, 0.2, 0.2)`,
//! `Transform::from_xyz(0.0, 1.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y)`.
//!
//! A scene file can't run code, so only the ones listed here work; they're the everyday
//! ways to write positions, rotations, colors and sizes. Each takes and returns plain
//! values, so the file stays data.

use std::any::TypeId;
use std::sync::OnceLock;

use bevy::prelude::*;
use bevy::reflect::{FromReflect, PartialReflect};
use z3d_bsn::{Error, Path, Value, ValueKind};

use super::build::Builder;

type Args = [Box<dyn PartialReflect>];
type Output = Box<dyn PartialReflect>;

struct Known {
    /// `Vec3::new`, `Vec3::ZERO`, or `px` for a free function.
    name: &'static str,
    /// For methods, the receiver's type.
    receiver: Option<TypeId>,
    params: Vec<TypeId>,
    output: TypeId,
    /// `None` for constants (no parentheses).
    call: Option<fn(&Args) -> Output>,
    constant: Option<fn() -> Output>,
}

fn arg<T: FromReflect>(args: &Args, index: usize) -> T {
    T::from_reflect(args[index].as_ref()).expect("arguments are built as their parameter types")
}

macro_rules! constant {
    ($list:ident, $name:literal, $ty:ty, $value:expr) => {
        $list.push(Known {
            name: $name,
            receiver: None,
            params: Vec::new(),
            output: TypeId::of::<$ty>(),
            call: None,
            constant: Some(|| Box::new($value)),
        });
    };
}

macro_rules! function {
    ($list:ident, $name:literal, ($($p:ty),*) -> $out:ty, $call:expr) => {
        $list.push(Known {
            name: $name,
            receiver: None,
            params: vec![$(TypeId::of::<$p>()),*],
            output: TypeId::of::<$out>(),
            call: Some($call),
            constant: None,
        });
    };
}

macro_rules! method {
    ($list:ident, $receiver:ty, $name:literal, ($($p:ty),*) -> $out:ty, $call:expr) => {
        $list.push(Known {
            name: $name,
            receiver: Some(TypeId::of::<$receiver>()),
            params: vec![$(TypeId::of::<$p>()),*],
            output: TypeId::of::<$out>(),
            call: Some($call),
            constant: None,
        });
    };
}

fn table() -> &'static [Known] {
    static TABLE: OnceLock<Vec<Known>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut k = Vec::new();
        // Vectors.
        constant!(k, "Vec3::ZERO", Vec3, Vec3::ZERO);
        constant!(k, "Vec3::ONE", Vec3, Vec3::ONE);
        constant!(k, "Vec3::X", Vec3, Vec3::X);
        constant!(k, "Vec3::Y", Vec3, Vec3::Y);
        constant!(k, "Vec3::Z", Vec3, Vec3::Z);
        constant!(k, "Vec3::NEG_X", Vec3, Vec3::NEG_X);
        constant!(k, "Vec3::NEG_Y", Vec3, Vec3::NEG_Y);
        constant!(k, "Vec3::NEG_Z", Vec3, Vec3::NEG_Z);
        constant!(k, "Vec2::ZERO", Vec2, Vec2::ZERO);
        constant!(k, "Vec2::ONE", Vec2, Vec2::ONE);
        constant!(k, "Vec2::X", Vec2, Vec2::X);
        constant!(k, "Vec2::Y", Vec2, Vec2::Y);
        constant!(k, "Vec2::NEG_X", Vec2, Vec2::NEG_X);
        constant!(k, "Vec2::NEG_Y", Vec2, Vec2::NEG_Y);
        function!(k, "Vec3::new", (f32, f32, f32) -> Vec3, |a| Box::new(Vec3::new(arg(a, 0), arg(a, 1), arg(a, 2))));
        function!(k, "Vec3::splat", (f32) -> Vec3, |a| Box::new(Vec3::splat(arg(a, 0))));
        function!(k, "Vec2::new", (f32, f32) -> Vec2, |a| Box::new(Vec2::new(arg(a, 0), arg(a, 1))));
        function!(k, "Vec2::splat", (f32) -> Vec2, |a| Box::new(Vec2::splat(arg(a, 0))));
        function!(k, "Vec4::new", (f32, f32, f32, f32) -> Vec4, |a| Box::new(Vec4::new(arg(a, 0), arg(a, 1), arg(a, 2), arg(a, 3))));
        // Rotations, in radians.
        constant!(k, "Quat::IDENTITY", Quat, Quat::IDENTITY);
        function!(k, "Quat::from_rotation_x", (f32) -> Quat, |a| Box::new(Quat::from_rotation_x(arg(a, 0))));
        function!(k, "Quat::from_rotation_y", (f32) -> Quat, |a| Box::new(Quat::from_rotation_y(arg(a, 0))));
        function!(k, "Quat::from_rotation_z", (f32) -> Quat, |a| Box::new(Quat::from_rotation_z(arg(a, 0))));
        function!(k, "Quat::from_axis_angle", (Vec3, f32) -> Quat, |a| Box::new(Quat::from_axis_angle(arg::<Vec3>(a, 0).normalize(), arg(a, 1))));
        // Transforms.
        constant!(k, "Transform::IDENTITY", Transform, Transform::IDENTITY);
        function!(k, "Transform::from_xyz", (f32, f32, f32) -> Transform, |a| Box::new(Transform::from_xyz(arg(a, 0), arg(a, 1), arg(a, 2))));
        function!(k, "Transform::from_translation", (Vec3) -> Transform, |a| Box::new(Transform::from_translation(arg(a, 0))));
        function!(k, "Transform::from_rotation", (Quat) -> Transform, |a| Box::new(Transform::from_rotation(arg(a, 0))));
        function!(k, "Transform::from_scale", (Vec3) -> Transform, |a| Box::new(Transform::from_scale(arg(a, 0))));
        method!(k, Transform, "looking_at", (Vec3, Vec3) -> Transform, |a| Box::new(arg::<Transform>(a, 0).looking_at(arg(a, 1), arg::<Vec3>(a, 2))));
        method!(k, Transform, "looking_to", (Vec3, Vec3) -> Transform, |a| Box::new(arg::<Transform>(a, 0).looking_to(arg::<Vec3>(a, 1), arg::<Vec3>(a, 2))));
        method!(k, Transform, "with_translation", (Vec3) -> Transform, |a| Box::new(arg::<Transform>(a, 0).with_translation(arg(a, 1))));
        method!(k, Transform, "with_rotation", (Quat) -> Transform, |a| Box::new(arg::<Transform>(a, 0).with_rotation(arg(a, 1))));
        method!(k, Transform, "with_scale", (Vec3) -> Transform, |a| Box::new(arg::<Transform>(a, 0).with_scale(arg(a, 1))));
        // Colors.
        constant!(k, "Color::WHITE", Color, Color::WHITE);
        constant!(k, "Color::BLACK", Color, Color::BLACK);
        constant!(k, "Color::NONE", Color, Color::NONE);
        function!(k, "Color::srgb", (f32, f32, f32) -> Color, |a| Box::new(Color::srgb(arg(a, 0), arg(a, 1), arg(a, 2))));
        function!(k, "Color::srgba", (f32, f32, f32, f32) -> Color, |a| Box::new(Color::srgba(arg(a, 0), arg(a, 1), arg(a, 2), arg(a, 3))));
        function!(k, "Color::srgb_u8", (u8, u8, u8) -> Color, |a| Box::new(Color::srgb_u8(arg(a, 0), arg(a, 1), arg(a, 2))));
        function!(k, "Color::linear_rgb", (f32, f32, f32) -> Color, |a| Box::new(Color::linear_rgb(arg(a, 0), arg(a, 1), arg(a, 2))));
        function!(k, "Color::hsl", (f32, f32, f32) -> Color, |a| Box::new(Color::hsl(arg(a, 0), arg(a, 1), arg(a, 2))));
        // UI sizes.
        function!(k, "px", (f32) -> Val, |a| Box::new(Val::Px(arg(a, 0))));
        function!(k, "percent", (f32) -> Val, |a| Box::new(Val::Percent(arg(a, 0))));
        function!(k, "vw", (f32) -> Val, |a| Box::new(Val::Vw(arg(a, 0))));
        function!(k, "vh", (f32) -> Val, |a| Box::new(Val::Vh(arg(a, 0))));
        k
    })
}

/// The last two segments of a path, as the table names things: `Vec3::new`.
fn key(path: &Path) -> String {
    let n = path.segments.len();
    path.segments[n.saturating_sub(2)..].join("::")
}

/// The entry `value` refers to, if it's a known constant, constructor or method call.
fn find(value: &Value) -> Option<&'static Known> {
    match &value.kind {
        ValueKind::Path(path) => table().iter().find(|k| k.constant.is_some() && k.name == key(path)),
        ValueKind::Call { path, .. } => table().iter().find(|k| k.call.is_some() && k.receiver.is_none() && k.name == key(path)),
        ValueKind::Method { receiver, method, .. } => {
            let receiver_type = output_type(receiver)?;
            table().iter().find(|k| k.receiver == Some(receiver_type) && k.name == method)
        }
        _ => None,
    }
}

/// The type a known constant, constructor or method call produces.
pub fn output_type(value: &Value) -> Option<TypeId> {
    find(value).map(|k| k.output)
}

/// Works out a known constant, constructor or method call.
pub fn evaluate(builder: &mut Builder, value: &Value) -> Result<Box<dyn PartialReflect>, Error> {
    let known = find(value).expect("checked with output_type");
    if let Some(constant) = known.constant {
        return Ok(constant());
    }
    let (receiver, args, name) = match &value.kind {
        ValueKind::Call { args, path } => (None, args, path.to_string()),
        ValueKind::Method { receiver, args, method, .. } => (Some(receiver.as_ref()), args, format!(".{method}")),
        _ => unreachable!("constants are handled above"),
    };
    if args.len() != known.params.len() {
        return Err(Error::new(
            format!("`{name}` takes {} value{}, not {}", known.params.len(), if known.params.len() == 1 { "" } else { "s" }, args.len()),
            value.span,
        ));
    }
    let mut built = Vec::with_capacity(args.len() + 1);
    if let (Some(receiver), Some(receiver_type)) = (receiver, known.receiver) {
        built.push(builder.build(receiver_type, receiver)?);
    }
    for (param, arg) in known.params.iter().zip(args) {
        built.push(builder.build(*param, arg)?);
    }
    Ok((known.call.expect("not a constant"))(&built))
}
