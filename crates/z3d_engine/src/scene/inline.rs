//! Assets a scene file can make in place, instead of loading them from a file: a mesh from
//! one of Bevy's shapes, and a material from its fields or just a color.
//!
//! ```text
//! Mesh3d(Cuboid { half_size: Vec3 { x: 0.5, y: 0.5, z: 0.5 } })
//! MeshMaterial3d(StandardMaterial { base_color: Color::srgb(0.8, 0.2, 0.2), perceptual_roughness: 0.4 })
//! MeshMaterial3d(Color::srgb(0.8, 0.2, 0.2))
//! ```

use std::any::TypeId;
use std::collections::HashMap;

use bevy::asset::UntypedHandle;
use bevy::shape::*;
use bevy::prelude::*;
use bevy::reflect::FromReflect;
use z3d_bsn::{Error, Value};

use super::build::Builder;

type Make = fn(&mut Builder, &Value) -> Result<UntypedHandle, Error>;

/// How to make each kind of asset in place, by asset type.
#[derive(Resource, Clone, Default)]
pub struct InlineAssets(HashMap<TypeId, Make>);

impl InlineAssets {
    pub fn get(&self, asset_type: TypeId) -> Option<Make> {
        self.0.get(&asset_type).copied()
    }

    pub fn with_defaults() -> Self {
        let mut assets = InlineAssets::default();
        assets.0.insert(TypeId::of::<Mesh>(), mesh);
        #[cfg(feature = "3d")]
        assets.0.insert(TypeId::of::<StandardMaterial>(), material::<StandardMaterial>);
        assets.0.insert(TypeId::of::<ColorMaterial>(), material::<ColorMaterial>);
        assets
    }
}

/// The shapes a mesh can be made from.
fn shape_mesh(builder: &mut Builder, shape: TypeId, value: &Value) -> Result<Option<Mesh>, Error> {
    macro_rules! shapes {
        ($($shape:ty),*) => {$(
            if shape == TypeId::of::<$shape>() {
                let built = builder.build(shape, value)?;
                let shape = <$shape>::from_reflect(built.as_ref())
                    .ok_or_else(|| Error::new("this shape couldn't be made", value.span))?;
                return Ok(Some(Mesh::from(shape)));
            }
        )*};
    }
    shapes!(Cuboid, Sphere, Plane3d, Cylinder, Capsule3d, Cone, ConicalFrustum, Torus, Tetrahedron, Circle, Rectangle, RegularPolygon, Ellipse, Annulus, Capsule2d, Rhombus);
    Ok(None)
}

/// A shape named by its short name, such as `Sphere`. Bevy has other types with some of
/// these names (a camera's culling `Sphere`); where a mesh is made, the shape is meant.
fn shape_named(value: &Value) -> Option<TypeId> {
    let path = match &value.kind {
        z3d_bsn::ValueKind::Struct { path, .. } | z3d_bsn::ValueKind::Call { path, .. } | z3d_bsn::ValueKind::Path(path) => path,
        _ => return None,
    };
    if path.segments.len() != 1 {
        return None;
    }
    macro_rules! shapes {
        ($($shape:ident),*) => {
            match path.last() {
                $(stringify!($shape) => Some(TypeId::of::<$shape>()),)*
                _ => None,
            }
        };
    }
    shapes!(Cuboid, Sphere, Plane3d, Cylinder, Capsule3d, Cone, ConicalFrustum, Torus, Tetrahedron, Circle, Rectangle, RegularPolygon, Ellipse, Annulus, Capsule2d, Rhombus)
}

fn mesh(builder: &mut Builder, value: &Value) -> Result<UntypedHandle, Error> {
    let shape = match shape_named(value) {
        Some(shape) => Some(shape),
        None => builder.named_type(value)?,
    };
    let mesh = match shape {
        Some(shape) => shape_mesh(builder, shape, value)?,
        None => None,
    };
    let Some(mesh) = mesh else {
        return Err(Error::new("expected the path of a mesh file, or a shape", value.span).with_help(
            "shapes include `Cuboid { ... }`, `Sphere { radius: 0.5 }`, `Plane3d { ... }`, `Cylinder { ... }`, `Capsule3d { ... }`, `Circle { ... }` and `Rectangle { ... }`",
        ));
    };
    Ok(builder.add_asset(mesh).untyped())
}

/// A material from its own fields, or from just a color.
fn material<M: Asset + FromReflect + From<Color>>(builder: &mut Builder, value: &Value) -> Result<UntypedHandle, Error> {
    let named = builder.named_type(value)?;
    let material = if named == Some(TypeId::of::<Color>()) {
        let color = builder.build(TypeId::of::<Color>(), value)?;
        M::from(Color::from_reflect(color.as_ref()).ok_or_else(|| Error::new("this color couldn't be made", value.span))?)
    } else if named == Some(TypeId::of::<M>()) {
        let built = builder.build(TypeId::of::<M>(), value)?;
        M::from_reflect(built.as_ref()).ok_or_else(|| Error::new("this material couldn't be made", value.span))?
    } else {
        let name = std::any::type_name::<M>().rsplit("::").next().unwrap_or("material");
        return Err(Error::new(format!("expected the path of a material file, a `{name} {{ ... }}` or a color"), value.span));
    };
    Ok(builder.add_asset(material).untyped())
}
