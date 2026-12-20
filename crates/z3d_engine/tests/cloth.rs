//! Cloth through the engine: meshes that become cloth, hang from what holds them, follow
//! their entity or their skeleton, feel the wind, drape over colliders, and give their mesh
//! back when the cloth goes.
//!
//! `cargo test -p z3d_engine --features cloth,jolt,3d --test cloth`
#![cfg(all(feature = "cloth", feature = "jolt"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use z3d_engine::cloth::model::sheet;
use z3d_engine::cloth::{Cloth, ClothPlugin, ClothStatus, ResetCloth, Wind};
use z3d_engine::physics::{PhysicsPlugin, PhysicsSettings};
use z3d_engine::prelude::{Collider, RigidBody};

fn assets(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cloth-{test}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("cloth")).unwrap();
    for (name, text) in files {
        fs::write(dir.join("cloth").join(name), text).unwrap();
    }
    dir
}

/// A headless app with physics and cloth, its clock moving 1/60 s each update.
fn app(test: &str, files: &[(&str, &str)]) -> App {
    let dir = assets(test, files);
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        TransformPlugin,
        PhysicsPlugin { settings: PhysicsSettings::compiled() },
        ClothPlugin { wind: Wind::default(), physics: true, gpu: false },
    ))
    .init_asset::<Mesh>()
    .init_asset::<SkinnedMeshInverseBindposes>()
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    app.finish();
    app.cleanup();
    app
}

/// A sheet in the XY plane hanging down from y = 0: `columns` by `rows` squares.
fn sheet_mesh(columns: u32, rows: u32, spacing: f32) -> Mesh {
    let part = sheet(columns, rows, spacing);
    let positions: Vec<[f32; 3]> = part.positions.iter().map(|p| p.to_array()).collect();
    let normals: Vec<[f32; 3]> = part.normals.unwrap().iter().map(|n| n.to_array()).collect();
    let uvs: Vec<[f32; 2]> = part.positions.iter().map(|p| [p.x, -p.y]).collect();
    let tangents = vec![[1.0f32, 0.0, 0.0, 1.0]; positions.len()];
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, tangents)
        .with_inserted_indices(Indices::U32(part.indices))
}

fn steps(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

/// Updates until the cloth is ready (its file loads on another thread).
fn ready(app: &mut App, entity: Entity) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    let start = std::time::Instant::now();
    loop {
        app.update();
        let status = app.world().get::<ClothStatus>(entity).unwrap();
        assert!(status.error.is_none(), "{:?}", status.error);
        if status.ready {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the cloth didn't start");
        std::thread::sleep(Duration::from_millis(5));
    }
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
}

fn status(app: &App, entity: Entity) -> ClothStatus {
    app.world().get::<ClothStatus>(entity).unwrap().clone()
}

/// The drawn mesh's vertices, in the world.
fn drawn(app: &App, entity: Entity) -> Vec<Vec3> {
    let handle = &app.world().get::<Mesh3d>(entity).unwrap().0;
    let mesh = app.world().resource::<Assets<Mesh>>().get(handle).unwrap();
    let transform = app.world().get::<GlobalTransform>(entity).unwrap();
    let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("no positions") };
    positions.iter().map(|p| transform.transform_point(Vec3::from_array(*p))).collect()
}

fn normals(app: &App, entity: Entity) -> Vec<Vec3> {
    let handle = &app.world().get::<Mesh3d>(entity).unwrap().0;
    let mesh = app.world().resource::<Assets<Mesh>>().get(handle).unwrap();
    let Some(VertexAttributeValues::Float32x3(normals)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!("no normals") };
    // As drawn: in the world, at length 1 (the renderer takes them there the same way).
    let to_world = Mat3::from(app.world().get::<GlobalTransform>(entity).unwrap().affine().matrix3).inverse().transpose();
    normals.iter().map(|n| (to_world * Vec3::from_array(*n)).normalize()).collect()
}

const FLAG: &str = "weight = 0.3\ndamping = 1.5\n[pin]\nedge = \"top\"\n";

fn flag(app: &mut App, file: &str, at: Vec3) -> Entity {
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(4, 8, 0.25));
    let entity = app.world_mut().spawn((Mesh3d(mesh), Transform::from_translation(at), Cloth::new(format!("cloth/{file}")))).id();
    ready(app, entity);
    entity
}

#[test]
fn a_sheet_hangs_from_its_held_edge_and_follows_its_entity() {
    let mut app = app("hang", &[("flag.cloth.toml", FLAG)]);
    let original = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(4, 8, 0.25));
    let entity = app.world_mut().spawn((Mesh3d(original.clone()), Transform::from_xyz(0.0, 5.0, 0.0), Cloth::new("cloth/flag.cloth.toml"))).id();
    ready(&mut app, entity);
    let start = status(&app, entity);
    assert_eq!((start.vertices, start.triangles, start.pinned, start.solver.as_str()), (45, 64, 5, "jolt"));
    // It draws a copy: the model's own mesh is untouched.
    assert_ne!(app.world().get::<Mesh3d>(entity).unwrap().0, original);

    steps(&mut app, 300);
    let hung = status(&app, entity);
    assert!(hung.settled, "it hangs still: {hung:?}");
    assert!(hung.stretch < 0.08, "{hung:?}");
    let places = drawn(&app, entity);
    for column in 0..5 {
        assert!(places[column].distance(Vec3::new((column as f32 - 2.0) * 0.25, 5.0, 0.0)) < 1e-4, "the held row stays: {:?}", places[column]);
    }
    let bottom = places[8 * 5 + 2];
    assert!((bottom.y - 3.0).abs() < 0.12 && bottom.x.abs() < 0.05 && bottom.z.abs() < 0.05, "it hangs straight down two metres: {bottom:?}");
    assert!(normals(&app, entity).iter().all(|n| n.z > 0.95), "a flat sheet's normals face the way its triangles do: +Z");

    // Its entity moves: the held row goes with it every frame, the rest swings after.
    for _ in 0..30 {
        app.world_mut().get_mut::<Transform>(entity).unwrap().translation.z += 0.05;
        app.update();
        let places = drawn(&app, entity);
        let z = app.world().get::<Transform>(entity).unwrap().translation.z;
        assert!((places[2].z - z).abs() < 1e-4 && (places[2].y - 5.0).abs() < 1e-4, "held on its entity: {:?} at {z}", places[2]);
    }
    let places = drawn(&app, entity);
    assert!(places[8 * 5 + 2].z < 1.2, "the free end trails behind: {:?}", places[8 * 5 + 2]);
    assert!(!status(&app, entity).settled);
    steps(&mut app, 300);
    let places = drawn(&app, entity);
    assert!((places[8 * 5 + 2].z - 1.5).abs() < 0.05, "and catches up: {:?}", places[8 * 5 + 2]);

    // The cloth goes: the entity has its own mesh again.
    app.world_mut().entity_mut(entity).remove::<Cloth>();
    steps(&mut app, 2);
    assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0, original);
}

#[test]
fn wind_blows_it_and_holding_it_stops_it() {
    let mut app = app("wind", &[("flag.cloth.toml", FLAG)]);
    let entity = flag(&mut app, "flag.cloth.toml", Vec3::new(0.0, 5.0, 0.0));
    steps(&mut app, 120);
    *app.world_mut().resource_mut::<Wind>() = Wind { direction: Vec3::Z, speed: 8.0, gusts: 0.0, turbulence: 0.0, ..default() };
    steps(&mut app, 240);
    let blown = drawn(&app, entity)[8 * 5 + 2];
    assert!(blown.z > 0.8 && blown.y > 3.1, "the wind lifts its free end downwind: {blown:?}");

    // Held on its animation, it's the flat sheet again, wind or not.
    app.world_mut().get_mut::<Cloth>(entity).unwrap().enabled = false;
    steps(&mut app, 5);
    let held = drawn(&app, entity)[8 * 5 + 2];
    assert!(held.distance(Vec3::new(0.0, 3.0, 0.0)) < 1e-3, "{held:?}");
    app.world_mut().get_mut::<Cloth>(entity).unwrap().enabled = true;
    steps(&mut app, 120);
    assert!(drawn(&app, entity)[8 * 5 + 2].z > 0.5);

    // Asked to reset, it starts again from its animation, at rest.
    app.world_mut().trigger(ResetCloth { entity });
    app.update();
    let reset = drawn(&app, entity)[8 * 5 + 2];
    assert!(reset.z < 0.1, "{reset:?}");
}

#[test]
fn far_from_the_camera_it_sleeps_on_its_animation_and_wakes_at_rest() {
    // On Jolt's cloth and on z3d's solver.
    for solver in ["cpu", "gpu"] {
        let file = format!("solver = \"{solver}\"\nsleep_distance = 20.0\n{FLAG}");
        let mut app = app(&format!("sleep-{solver}"), &[("flag.cloth.toml", &file)]);
        let camera = app.world_mut().spawn((Camera::default(), Transform::from_xyz(0.0, 5.0, 10.0))).id();
        let entity = flag(&mut app, "flag.cloth.toml", Vec3::new(0.0, 5.0, 0.0));
        *app.world_mut().resource_mut::<Wind>() = Wind { direction: Vec3::Z, speed: 8.0, gusts: 0.0, turbulence: 0.0, ..default() };
        steps(&mut app, 240);
        let low = 8 * 5 + 2;
        assert!(drawn(&app, entity)[low].z > 0.8 && !status(&app, entity).asleep, "{solver}: near the camera the wind blows it");

        // The camera goes 30 m off: the cloth is the flat sheet its entity holds, and no
        // more steps are run for it.
        app.world_mut().get_mut::<Transform>(camera).unwrap().translation.z = 30.0;
        steps(&mut app, 3);
        let asleep = status(&app, entity);
        assert!(asleep.asleep && asleep.stretch == 0.0, "{solver}: {asleep:?}");
        assert!(drawn(&app, entity)[low].distance(Vec3::new(0.0, 3.0, 0.0)) < 1.0e-3, "{solver}: {}", drawn(&app, entity)[low]);
        steps(&mut app, 60);
        assert_eq!(status(&app, entity).steps, asleep.steps, "{solver}");
        // It goes where its entity goes meanwhile.
        app.world_mut().get_mut::<Transform>(entity).unwrap().translation.x = 1.0;
        steps(&mut app, 3);
        assert!(drawn(&app, entity)[low].distance(Vec3::new(1.0, 3.0, 0.0)) < 1.0e-3, "{solver}: {}", drawn(&app, entity)[low]);

        // Back to 19 m: not yet (it wakes within nine tenths of the distance). To 15 m: it
        // starts from where its entity holds it, and the wind takes it again.
        app.world_mut().get_mut::<Transform>(camera).unwrap().translation.z = 19.0;
        steps(&mut app, 3);
        assert!(status(&app, entity).asleep, "{solver}");
        app.world_mut().get_mut::<Transform>(camera).unwrap().translation.z = 15.0;
        steps(&mut app, 2);
        let woken = drawn(&app, entity)[low];
        assert!(!status(&app, entity).asleep && woken.distance(Vec3::new(1.0, 3.0, 0.0)) < 0.05, "{solver}: it wakes where it slept: {woken}");
        steps(&mut app, 240);
        assert!(drawn(&app, entity)[low].z > 0.8 && status(&app, entity).steps > asleep.steps + 200, "{solver}: {}", drawn(&app, entity)[low]);
    }
}

#[test]
fn it_drapes_over_its_colliders_and_the_games_bodies() {
    let with_ball = "weight = 0.3\ndamping = 1.5\nthickness = 0.02\n[pin]\nedge = \"top\"\n[[collider]]\nshape = \"sphere\"\nradius = 0.5\noffset = [0, -1.0, -0.6]\n";
    let mut app = app("drape", &[("ball.cloth.toml", with_ball), ("flag.cloth.toml", FLAG)]);
    // A sheet lying flat (turned to face up), held by one end, over a ball of its own under
    // its middle.
    let lying = Transform::from_xyz(0.0, 5.0, 0.0).with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(4, 8, 0.25));
    let own = app.world_mut().spawn((Mesh3d(mesh.clone()), lying, Cloth::new("cloth/ball.cloth.toml"))).id();
    // Another over a static ball in the game's physics world.
    let other = lying.with_translation(Vec3::new(10.0, 5.0, 0.0));
    let world = app.world_mut().spawn((Mesh3d(mesh), other, Cloth::new("cloth/flag.cloth.toml"))).id();
    app.world_mut().spawn((RigidBody::Static, Collider::Sphere { radius: 0.5 }, Transform::from_xyz(10.0, 4.4, 1.0)));
    ready(&mut app, own);
    ready(&mut app, world);
    assert_eq!(status(&app, own).colliders, 1);
    steps(&mut app, 400);
    for (entity, ball) in [(own, Vec3::new(0.0, 4.4, 1.0)), (world, Vec3::new(10.0, 4.4, 1.0))] {
        let places = drawn(&app, entity);
        let nearest = places.iter().map(|p| p.distance(ball)).fold(f32::MAX, f32::min);
        assert!(nearest > 0.49, "no vertex is inside the ball: {nearest}");
        assert!(nearest < 0.6, "and it rests on it: {nearest}");
        let lowest = places.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        assert!(lowest < 4.5, "its free end hangs down the ball's far side: {lowest}");
    }
    assert_eq!(status(&app, own).inside_body, 0);
}

#[test]
fn a_cloth_that_keeps_off_itself_runs_on_z3ds_solver_and_stays_out_of_itself() {
    // Two sheets lying flat, held by one end, over a ball of their own that their free
    // half folds down around. Jolt's cloth can't keep off itself, so in this game (on Jolt)
    // the one that does runs on z3d's solver.
    let ball = "weight = 0.3\ndamping = 1.5\nthickness = 0.02\n[pin]\nedge = \"top\"\n[[collider]]\nshape = \"sphere\"\nradius = 0.25\noffset = [0, -0.6, -0.35]\n";
    let own = format!("{ball}[collide]\nself = true\n");
    let mut app = app("self", &[("self.cloth.toml", &own), ("through.cloth.toml", &format!("solver = \"gpu\"\n{ball}"))]);
    let lying = Transform::from_xyz(0.0, 5.0, 0.0).with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(10, 30, 0.1));
    let keeps = app.world_mut().spawn((Mesh3d(mesh.clone()), lying, Cloth::new("cloth/self.cloth.toml"))).id();
    let through = app.world_mut().spawn((Mesh3d(mesh), lying.with_translation(Vec3::new(10.0, 5.0, 0.0)), Cloth::new("cloth/through.cloth.toml"))).id();
    ready(&mut app, keeps);
    ready(&mut app, through);
    let (a, b) = (status(&app, keeps), status(&app, through));
    assert_eq!((a.solver.as_str(), a.world, b.solver.as_str()), ("z3d", false, "z3d"));
    // The average side of its triangles: two of 0.1 m and one of 0.141 m.
    assert!((a.self_distance - 0.1138).abs() < 0.002 && b.self_distance == 0.0, "{} and {}", a.self_distance, b.self_distance);
    steps(&mut app, 420);
    // The nearest two vertices that aren't neighbours in the mesh.
    let rest = sheet(10, 30, 0.1).positions;
    let nearest = |entity: Entity, origin: Vec3| {
        let places: Vec<Vec3> = drawn(&app, entity).iter().map(|p| *p - origin).collect();
        let mut nearest = f32::MAX;
        for i in 0..places.len() {
            for j in 0..i {
                if rest[i].distance(rest[j]) > a.self_distance {
                    nearest = nearest.min(places[i].distance(places[j]));
                }
            }
        }
        nearest
    };
    let (kept, passed) = (nearest(keeps, Vec3::ZERO), nearest(through, Vec3::new(10.0, 0.0, 0.0)));
    assert!(kept > a.self_distance * 0.9, "its vertices got as near as {kept}, of {}", a.self_distance);
    assert!(passed < kept, "the other one, which may pass through itself, got as near as {passed}");
    assert_eq!(status(&app, keeps).inside_body, 0);
}

/// A sheet skinned to two joints: the top row to `Top`, the rest to `Tail`, with the
/// skeleton scaled by `scale` (and the mesh made that much bigger, as exported models are).
/// A skinned sheet and its two bones under `root`: the top row on `Top`, the rest on `Tail`.
fn skinned_model(app: &mut App, root: Entity, scale: f32) -> (Entity, Entity, Entity, Entity) {
    let mut mesh = sheet_mesh(4, 8, 0.25);
    let count = mesh.count_vertices();
    if let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
        for p in positions.iter_mut() {
            *p = (Vec3::from_array(*p) / scale).to_array();
        }
    }
    let joints: Vec<[u16; 4]> = (0..count).map(|v| if v < 5 { [0, 0, 0, 0] } else { [1, 0, 0, 0] }).collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(joints));
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1.0f32, 0.0, 0.0, 0.0]; count]);
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    // The joints sit at the armature's origin at rest, so their inverse bind matrices are
    // plain: the armature's scale alone takes the big mesh to its size in the world.
    let binds = app.world_mut().resource_mut::<Assets<SkinnedMeshInverseBindposes>>().add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; 2]));
    let armature = app.world_mut().spawn((Name::new("Armature"), Transform::from_scale(Vec3::splat(scale)), ChildOf(root))).id();
    let top = app.world_mut().spawn((Name::new("Top"), Transform::default(), ChildOf(armature))).id();
    let tail = app.world_mut().spawn((Name::new("Tail"), Transform::default(), ChildOf(armature))).id();
    let cape = app.world_mut().spawn((Name::new("Cape"), Mesh3d(mesh), SkinnedMesh { inverse_bindposes: binds, joints: vec![top, tail] }, Transform::default(), ChildOf(root))).id();
    (armature, top, tail, cape)
}

fn skinned(app: &mut App, scale: f32, file: &str) -> (Entity, Entity, Entity, Entity) {
    let root = app.world_mut().spawn((Name::new("Hero"), Transform::from_xyz(0.0, 5.0, 0.0), Cloth::new(format!("cloth/{file}")).mesh("Cape"))).id();
    let (_, top, tail, cape) = skinned_model(app, root, scale);
    ready(app, root);
    (root, top, tail, cape)
}

const CAPE: &str = "weight = 0.3\ndamping = 1.5\n[pin]\nbones = [\"Top\"]\n[collide]\nbody = false\n";

fn places_of(mesh: &Mesh) -> Vec<Vec3> {
    let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("no positions") };
    positions.iter().map(|p| Vec3::from_array(*p)).collect()
}

#[test]
fn a_detailed_mesh_rides_a_coarser_simulated_one() {
    let file = "solver = \"gpu\"\nweight = 0.3\ndamping = 1.5\n[pin]\nedge = \"top\"\n";
    let mut app = app("proxy", &[("cape.cloth.toml", file)]);
    // A sheet of 17 by 33 vertices over one of 5 by 9 the same size: every fourth vertex of
    // the fine one is where a vertex of the coarse one is.
    let fine_mesh = sheet_mesh(16, 32, 0.0625);
    let fine_rest = places_of(&fine_mesh);
    let fine = app.world_mut().resource_mut::<Assets<Mesh>>().add(fine_mesh);
    let coarse = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(4, 8, 0.25));
    let worn = app.world_mut().spawn((Name::new("Worn"), Transform::from_xyz(0.0, 5.0, 0.0), Visibility::default(), Cloth::new("cloth/cape.cloth.toml").mesh("Fine").sim("Coarse"))).id();
    let shown = app.world_mut().spawn((Name::new("Fine"), Mesh3d(fine.clone()), Transform::default(), ChildOf(worn))).id();
    let simulated = app.world_mut().spawn((Name::new("Coarse"), Mesh3d(coarse.clone()), Transform::default(), Visibility::Visible, ChildOf(worn))).id();
    // Its twin: the coarse sheet alone, simulated and drawn as it is.
    let twin = app.world_mut().spawn((Mesh3d(coarse), Transform::from_xyz(10.0, 5.0, 0.0), Cloth::new("cloth/cape.cloth.toml"))).id();
    ready(&mut app, worn);
    ready(&mut app, twin);
    let (ours, theirs) = (status(&app, worn), status(&app, twin));
    assert_eq!((ours.vertices, ours.shown_vertices, theirs.vertices, theirs.shown_vertices), (45, 561, 45, 0));
    assert_eq!(app.world().get::<Visibility>(simulated), Some(&Visibility::Hidden), "the simulated mesh isn't drawn");
    assert_ne!(app.world().get::<Mesh3d>(shown).unwrap().0, fine, "the fine mesh is drawn from a copy the cloth writes");
    // Before any step it is drawn where it was modelled.
    for (now, rest) in drawn(&app, shown).iter().zip(&fine_rest) {
        assert!(now.distance(*rest + Vec3::new(0.0, 5.0, 0.0)) < 1.0e-4, "it starts where it was modelled: {now} for {rest}");
    }

    // Wind: the fine mesh goes where the simulated one does.
    *app.world_mut().resource_mut::<Wind>() = Wind { direction: Vec3::Z, speed: 8.0, gusts: 0.0, turbulence: 0.0, drift: 0.0, ..default() };
    steps(&mut app, 240);
    let (fine_now, coarse_now) = (drawn(&app, shown), drawn(&app, twin));
    for row in 0..9 {
        for column in 0..5 {
            let (ours, theirs) = (fine_now[row * 4 * 17 + column * 4], coarse_now[row * 5 + column] - Vec3::new(10.0, 0.0, 0.0));
            assert!(ours.distance(theirs) < 2.0e-3, "row {row}, column {column}: {ours} against {theirs}");
        }
    }
    assert!(fine_now[32 * 17 + 8].z > 0.8, "the wind lifts its free end: {}", fine_now[32 * 17 + 8]);
    // Between the coarse mesh's vertices it bends with it: no vertex is far from the middle
    // of the four coarse ones around it.
    for row in 0..32usize {
        for column in 0..16usize {
            let corner = |r: usize, c: usize| coarse_now[r * 5 + c] - Vec3::new(10.0, 0.0, 0.0);
            let (r, c) = (row / 4, column / 4);
            let middle = (corner(r, c) + corner(r + 1, c) + corner(r, c + 1) + corner(r + 1, c + 1)) / 4.0;
            let far = fine_now[row * 17 + column].distance(middle);
            assert!(far < 0.25, "row {row}, column {column} is {far} from the middle of its square");
        }
    }
    let fine_normals = normals(&app, shown);
    let coarse_normals = normals(&app, twin);
    for row in 0..9 {
        for column in 0..5 {
            let (ours, theirs) = (fine_normals[row * 4 * 17 + column * 4], coarse_normals[row * 5 + column]);
            assert!(ours.dot(theirs) > 0.95, "row {row}, column {column}: its normal is {ours}, the simulated mesh's {theirs}");
        }
    }

    // The cloth taken away: the fine mesh is the model's own again, and the coarse one shows.
    app.world_mut().entity_mut(worn).remove::<Cloth>();
    steps(&mut app, 2);
    assert_eq!(app.world().get::<Mesh3d>(shown).unwrap().0, fine);
    assert_eq!(app.world().get::<Visibility>(simulated), Some(&Visibility::Visible));
}

#[test]
fn a_skinned_detailed_mesh_rides_a_skinned_coarser_one() {
    let mut app = app("proxy-skinned", &[("cape.cloth.toml", CAPE)]);
    let scale = 0.01;
    let root = app.world_mut().spawn((Name::new("Hero"), Transform::from_xyz(0.0, 5.0, 0.0), Cloth::new("cloth/cape.cloth.toml").mesh("Detail").sim("Cape"))).id();
    let (_, top, tail, cape) = skinned_model(&mut app, root, scale);
    // The detailed mesh, on the same two joints but bound its own way: its vertices are kept
    // a long way up (as a mesh with its own origin is), and its bind matrices bring them back.
    let mut fine_mesh = sheet_mesh(16, 32, 0.0625);
    let fine_rest = places_of(&fine_mesh);
    let up = Vec3::new(30.0, 200.0, -10.0);
    let count = fine_mesh.count_vertices();
    if let Some(VertexAttributeValues::Float32x3(positions)) = fine_mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
        for p in positions.iter_mut() {
            *p = (Vec3::from_array(*p) / scale + up).to_array();
        }
    }
    fine_mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[0, 0, 0, 0]; count]));
    fine_mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1.0f32, 0.0, 0.0, 0.0]; count]);
    let fine = app.world_mut().resource_mut::<Assets<Mesh>>().add(fine_mesh);
    // (Its joints the other way round, too.)
    let binds = app.world_mut().resource_mut::<Assets<SkinnedMeshInverseBindposes>>().add(SkinnedMeshInverseBindposes::from(vec![Mat4::from_translation(-up); 2]));
    let detail = app.world_mut().spawn((Name::new("Detail"), Mesh3d(fine), SkinnedMesh { inverse_bindposes: binds, joints: vec![tail, top] }, Transform::default(), ChildOf(root))).id();
    ready(&mut app, root);
    let status = status(&app, root);
    assert_eq!((status.vertices, status.shown_vertices, status.pinned), (45, 561, 5));
    assert_eq!(app.world().get::<Visibility>(cape), Some(&Visibility::Hidden));
    assert!(app.world().get::<SkinnedMesh>(detail).is_none(), "the cloth places its vertices, not its skeleton");
    // Before any step it is drawn where it was modelled.
    for (now, rest) in drawn(&app, detail).iter().zip(&fine_rest) {
        assert!(now.distance(*rest + Vec3::new(0.0, 5.0, 0.0)) < 1.0e-4, "it starts where it was modelled: {now} for {rest}");
    }
    // The bone that holds the cloth's top moves: the detailed mesh's top row goes with it.
    for _ in 0..30 {
        app.world_mut().get_mut::<Transform>(top).unwrap().translation.x += 0.5 / 30.0 / scale;
        steps(&mut app, 1);
    }
    steps(&mut app, 300);
    let now = drawn(&app, detail);
    for column in 0..17 {
        assert!(now[column].distance(fine_rest[column] + Vec3::new(0.5, 5.0, 0.0)) < 2.0e-3, "column {column}: {}", now[column]);
    }
    let lowest = now[32 * 17 + 8];
    assert!(lowest.y < 3.1 && (lowest.x - 0.5).abs() < 0.1, "the rest hangs under it: {lowest}");
}

#[test]
fn a_skinned_mesh_follows_its_bones_at_any_scale() {
    for scale in [1.0, 0.01] {
        let mut app = app(&format!("skinned-{scale}"), &[("cape.cloth.toml", CAPE)]);
        let (root, top, _, cape) = skinned(&mut app, scale, "cape.cloth.toml");
        assert_eq!(status(&app, root).pinned, 5);
        assert!(app.world().get::<SkinnedMesh>(cape).is_none(), "its mesh is drawn from the simulation, not skinned");
        steps(&mut app, 300);
        let places = drawn(&app, cape);
        assert!(places[2].distance(Vec3::new(0.0, 5.0, 0.0)) < 1e-3, "scale {scale}: held at the bone: {:?}", places[2]);
        assert!((places[8 * 5 + 2].y - 3.0).abs() < 0.12, "scale {scale}: two metres long in the world: {:?}", places[8 * 5 + 2]);
        assert!(status(&app, root).stretch < 0.08, "scale {scale}: {:?}", status(&app, root));
        let facing = normals(&app, cape);
        assert!(facing.iter().all(|n| n.z > 0.95), "scale {scale}: its normals face the way its triangles do: {:?}", facing[22]);

        // The bone that holds it moves (an animation): the held row is on it the same frame.
        app.world_mut().get_mut::<Transform>(top).unwrap().translation.z += 0.3 / scale;
        app.update();
        let places = drawn(&app, cape);
        assert!(places[2].distance(Vec3::new(0.0, 5.0, 0.3)) < 2e-3, "scale {scale}: {:?}", places[2]);
        assert!(places[8 * 5 + 2].z < 0.05, "the free end hasn't swung yet");

        // Its wearer jumps far away: the cloth is there with it, hanging as it was.
        steps(&mut app, 200);
        let before: Vec<Vec3> = drawn(&app, cape).iter().map(|p| *p - Vec3::new(0.0, 5.0, 0.0)).collect();
        let far = Vec3::new(200.0, 50.0, -30.0);
        app.world_mut().get_mut::<Transform>(root).unwrap().translation = far;
        steps(&mut app, 2);
        let after: Vec<Vec3> = drawn(&app, cape).iter().map(|p| *p - far).collect();
        let most = before.iter().zip(&after).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
        assert!(most < 0.02, "scale {scale}: it moved {most} against its wearer in the jump");
        assert!(status(&app, root).stretch < 0.05, "scale {scale}: {:?}", status(&app, root));

        // The cloth goes: the mesh is skinned again.
        app.world_mut().entity_mut(root).remove::<Cloth>();
        steps(&mut app, 2);
        assert!(app.world().get::<SkinnedMesh>(cape).is_some());
    }
}

#[test]
fn it_starts_again_on_a_model_that_is_spawned_again() {
    let mut app = app("respawn", &[("cape.cloth.toml", CAPE)]);
    let root = app.world_mut().spawn((Name::new("Hero"), Transform::from_xyz(0.0, 5.0, 0.0), Cloth::new("cloth/cape.cloth.toml").mesh("Cape"))).id();
    let (armature, _, _, cape) = skinned_model(&mut app, root, 1.0);
    ready(&mut app, root);
    steps(&mut app, 60);

    // The model goes and comes back (its scene loaded again): other entities, same names.
    app.world_mut().entity_mut(armature).despawn();
    app.world_mut().entity_mut(cape).despawn();
    steps(&mut app, 3);
    assert!(!status(&app, root).ready, "it waits for a model: {:?}", status(&app, root));
    let (_, top, _, cape) = skinned_model(&mut app, root, 1.0);
    ready(&mut app, root);
    assert!(app.world().get::<SkinnedMesh>(cape).is_none(), "the new mesh is the cloth now");
    steps(&mut app, 300);
    let hung = status(&app, root);
    assert!(hung.settled && hung.stretch < 0.08, "{hung:?}");
    app.world_mut().get_mut::<Transform>(top).unwrap().translation.z += 0.3;
    app.update();
    assert!(drawn(&app, cape)[2].distance(Vec3::new(0.0, 5.0, 0.3)) < 2e-3, "it follows the new bones");
}

#[test]
fn it_passes_through_the_body_that_wears_it() {
    let mut app = app("wearer", &[("cape.cloth.toml", CAPE)]);
    // The wearer's own capsule is around most of the cape.
    let capsule = Collider::Capsule { radius: 0.5, half_length: 1.0 };
    let root = app.world_mut().spawn((Name::new("Hero"), Transform::from_xyz(0.0, 5.0, 0.0), capsule.clone(), Cloth::new("cloth/cape.cloth.toml").mesh("Cape"))).id();
    let (_, _, _, cape) = skinned_model(&mut app, root, 1.0);
    ready(&mut app, root);
    steps(&mut app, 300);
    let hung = drawn(&app, cape);
    assert!(status(&app, root).settled, "{:?}", status(&app, root));
    assert!(hung.iter().all(|p| p.z.abs() < 0.05), "it hangs straight down through its wearer's capsule");

    // The wearer's body is made again: the cloth passes through the new one from its first step.
    app.world_mut().entity_mut(root).remove::<Collider>();
    steps(&mut app, 2);
    app.world_mut().entity_mut(root).insert(capsule);
    steps(&mut app, 30);
    let most = hung.iter().zip(drawn(&app, cape)).map(|(a, b)| a.distance(b)).fold(0.0, f32::max);
    assert!(most < 0.02, "it moved {most} when its wearer's body was made again");

    // Another body there does push it out.
    app.world_mut().spawn((Transform::from_xyz(0.0, 4.0, 0.0), Collider::Sphere { radius: 0.4 }));
    steps(&mut app, 60);
    let most = hung.iter().zip(drawn(&app, cape)).map(|(a, b)| a.distance(b)).fold(0.0, f32::max);
    assert!(most > 0.2, "a body that isn't its wearer pushes it: it moved {most}");
}

#[test]
fn shapes_are_fitted_to_the_body_it_is_worn_on() {
    let mut app = app("body", &[("cape.cloth.toml", "weight = 0.3\ndamping = 1.5\n[pin]\nbones = [\"Top\"]\n")]);
    // A body behind the cape: a tube around a bone of the same skeleton, 0.2 thick, its
    // surface a hand's width behind where the cape hangs.
    let mut positions = Vec::new();
    for ring in 0..=20 {
        for step in 0..12 {
            let angle = step as f32 / 12.0 * std::f32::consts::TAU;
            positions.push([0.2 * angle.cos(), -(ring as f32) * 0.1, -0.3 + 0.2 * angle.sin()]);
        }
    }
    let mut indices = Vec::new();
    for ring in 0..20u32 {
        for step in 0..12u32 {
            let (a, b) = (ring * 12 + step, ring * 12 + (step + 1) % 12);
            indices.extend([a, b, a + 12, b, b + 12, a + 12]);
        }
    }
    let count = positions.len();
    let tube = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[0, 0, 0, 0]; count]))
        .with_inserted_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1.0f32, 0.0, 0.0, 0.0]; count])
        .with_inserted_indices(Indices::U32(indices));
    let tube = app.world_mut().resource_mut::<Assets<Mesh>>().add(tube);
    let binds = app.world_mut().resource_mut::<Assets<SkinnedMeshInverseBindposes>>().add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; 2]));

    // The cape first, held off starting until the body is there too.
    let mut mesh = sheet_mesh(4, 8, 0.25);
    let vertices = mesh.count_vertices();
    let joints: Vec<[u16; 4]> = (0..vertices).map(|v| if v < 5 { [0, 0, 0, 0] } else { [1, 0, 0, 0] }).collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(joints));
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1.0f32, 0.0, 0.0, 0.0]; vertices]);
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    let cape_binds = app.world_mut().resource_mut::<Assets<SkinnedMeshInverseBindposes>>().add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; 2]));
    let root = app.world_mut().spawn((Name::new("Hero"), Transform::from_xyz(0.0, 5.0, 0.0))).id();
    let top = app.world_mut().spawn((Name::new("Top"), Transform::default(), ChildOf(root))).id();
    let tail = app.world_mut().spawn((Name::new("Tail"), Transform::default(), ChildOf(root))).id();
    let spine = app.world_mut().spawn((Name::new("Spine"), Transform::default(), ChildOf(root))).id();
    app.world_mut().spawn((Name::new("Body"), Mesh3d(tube), SkinnedMesh { inverse_bindposes: binds, joints: vec![spine, top] }, Transform::default(), ChildOf(root)));
    let cape = app.world_mut().spawn((Name::new("Cape"), Mesh3d(mesh), SkinnedMesh { inverse_bindposes: cape_binds, joints: vec![top, tail] }, Transform::default(), ChildOf(root))).id();
    app.world_mut().entity_mut(root).insert(Cloth::new("cloth/cape.cloth.toml").mesh("Cape"));
    ready(&mut app, root);
    assert_eq!(status(&app, root).colliders, 1, "one shape, around the body's bone");

    // Wind presses the cape against the body: it lies on it, never in it.
    *app.world_mut().resource_mut::<Wind>() = Wind { direction: Vec3::NEG_Z, speed: 6.0, gusts: 0.0, turbulence: 0.0, ..default() };
    steps(&mut app, 300);
    let places = drawn(&app, cape);
    let nearest = places.iter().filter(|p| p.y < 4.8 && p.y > 3.2).map(|p| Vec2::new(p.x, p.z + 0.3).length()).fold(f32::MAX, f32::min);
    assert!(nearest > 0.19 && nearest < 0.3, "pressed onto the body's surface: {nearest}");
    assert_eq!(status(&app, root).inside_body, 0);

    // The spine leans back, and the shape with it: the cape is pushed along.
    app.world_mut().get_mut::<Transform>(spine).unwrap().translation.z = 0.4;
    steps(&mut app, 120);
    let places = drawn(&app, cape);
    let nearest = places.iter().filter(|p| p.y < 4.8 && p.y > 3.2).map(|p| Vec2::new(p.x, p.z - 0.1).length()).fold(f32::MAX, f32::min);
    assert!(nearest > 0.19, "still outside the body where it is now: {nearest}");
    assert_eq!(status(&app, root).inside_body, 0);
}

#[test]
fn problems_are_reported() {
    let mut app = app("problems", &[("cape.cloth.toml", "[pin]\nbones = [\"Neck\"]\n"), ("bad.cloth.toml", "wieght = 1\n")]);
    let wait = |app: &mut App, entity: Entity| {
        let start = std::time::Instant::now();
        loop {
            app.update();
            if let Some(error) = &app.world().get::<ClothStatus>(entity).unwrap().error {
                return error.clone();
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no error came");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(2, 2, 0.5));
    let no_bones = app.world_mut().spawn((Mesh3d(mesh.clone()), Transform::default(), Cloth::new("cloth/cape.cloth.toml"))).id();
    assert!(wait(&mut app, no_bones).contains("no skeleton"));
    let bad_file = app.world_mut().spawn((Mesh3d(mesh.clone()), Transform::default(), Cloth::new("cloth/bad.cloth.toml"))).id();
    assert!(wait(&mut app, bad_file).contains("didn't load"));
    let no_file = app.world_mut().spawn((Mesh3d(mesh.clone()), Transform::default(), Cloth::default())).id();
    assert!(wait(&mut app, no_file).contains("no cloth file"));
    let parent = app.world_mut().spawn((Name::new("Model"), Transform::default(), Cloth::new("cloth/cape.cloth.toml").mesh("Skirt"))).id();
    app.world_mut().spawn((Name::new("Coat"), Mesh3d(mesh), Transform::default(), ChildOf(parent)));
    let error = wait(&mut app, parent);
    assert!(error.contains("Skirt") && error.contains("Coat"), "{error}");
}

#[test]
fn a_flag_with_no_wind_droops_and_comes_to_rest() {
    // Held by its side it balances on its edge, flat. Still air's drift tips it over; its own
    // friction then brings it to rest (a solver alone keeps a limp cloth turning slowly).
    let file = "weight = 0.12\nbend = 0.85\ndamping = 0.15\n[pin]\nedge = \"left\"\namount = 0.03\n[collide]\nworld = false\nbody = false\n[wind]\ndrag = 1.0\nlift = 0.6\n";
    let mut app = app("still-flag", &[("flag.cloth.toml", file)]);
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(20, 13, 0.075));
    let entity = app.world_mut().spawn((Mesh3d(mesh), Transform::from_xyz(0.0, 5.0, 0.0), Cloth::new("cloth/flag.cloth.toml"))).id();
    ready(&mut app, entity);
    let mut speeds = Vec::new();
    for _ in 0..10 {
        steps(&mut app, 120);
        speeds.push(status(&app, entity).speed);
    }
    let hung = status(&app, entity);
    let corner = drawn(&app, entity)[13 * 21 + 20];
    assert!(corner.y < 3.6 && corner.x < 0.0, "its far corner hangs down by the pole: {corner:?}");
    assert!(hung.settled, "{hung:?}, speeds every 2 s: {speeds:?}");
}

/// The same sheet twice, 10 m apart: the first on Jolt, the second on z3d's own solver (what
/// `solver = "gpu"` runs on where there is no GPU to run it, as in these tests).
fn both(app: &mut App, at: Transform, columns: u32, rows: u32) -> (Entity, Entity) {
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(columns, rows, 0.1));
    let jolt = app.world_mut().spawn((Mesh3d(mesh.clone()), at, Cloth::new("cloth/jolt.cloth.toml"))).id();
    let own = app.world_mut().spawn((Mesh3d(mesh), at.with_translation(at.translation + Vec3::X * 10.0), Cloth::new("cloth/own.cloth.toml"))).id();
    ready(app, jolt);
    ready(app, own);
    assert_eq!((status(app, jolt).solver.as_str(), status(app, own).solver.as_str()), ("jolt", "z3d"));
    (jolt, own)
}

/// How far apart the two sheets' vertices are, each against its own entity: the furthest
/// and the average, in metres.
fn apart(app: &App, a: Entity, b: Entity) -> (f32, f32) {
    let place = |e: Entity| app.world().get::<GlobalTransform>(e).unwrap().translation();
    let (first, second) = (drawn(app, a), drawn(app, b));
    assert_eq!(first.len(), second.len());
    let distances: Vec<f32> = first.iter().zip(&second).map(|(p, q)| (*p - place(a)).distance(*q - place(b))).collect();
    (distances.iter().copied().fold(0.0, f32::max), distances.iter().sum::<f32>() / distances.len() as f32)
}

#[test]
fn z3ds_solver_hangs_and_swings_as_jolts_does() {
    let text = "weight = 0.25\nstretch = 0.02\nbend = 0.5\ndamping = 0.5\n[pin]\nedge = \"top\"\n[wind]\ndrag = 0.0\nlift = 0.0\n";
    let own = format!("solver = \"gpu\"\n{text}");
    let mut app = app("own-hang", &[("jolt.cloth.toml", text), ("own.cloth.toml", &own)]);
    // 1 m wide, 1.4 m long, let go lying out flat in the air from its held edge.
    let flat = Transform::from_xyz(0.0, 5.0, 0.0).with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
    let (jolt, z3d) = both(&mut app, flat, 10, 14);
    // As it swings down, they stay together: half a second in they are a few centimetres
    // apart at most (a swing of 1.4 m).
    steps(&mut app, 30);
    let (furthest, mean) = apart(&app, jolt, z3d);
    assert!(furthest < 0.08 && mean < 0.03, "swinging: {furthest} at most, {mean} on average");
    let low = |app: &App, e: Entity| drawn(app, e).iter().map(|p| p.y).fold(f32::MAX, f32::min);
    assert!(low(&app, jolt) < 4.6 && low(&app, z3d) < 4.6, "it fell: {} and {}", low(&app, jolt), low(&app, z3d));
    // At rest they hang the same: to within a few millimetres, and as stretched.
    steps(&mut app, 900);
    let (a, b) = (status(&app, jolt), status(&app, z3d));
    assert!(a.settled && b.settled, "{a:?} {b:?}");
    let (furthest, mean) = apart(&app, jolt, z3d);
    assert!(furthest < 0.01 && mean < 0.004, "hanging: {furthest} at most, {mean} on average");
    assert!((a.stretch - b.stretch).abs() < 0.005 && (a.mean_stretch - b.mean_stretch).abs() < 0.002, "{} and {} at most, {} and {} on average", a.stretch, b.stretch, a.mean_stretch, b.mean_stretch);
    assert!((low(&app, jolt) - low(&app, z3d)).abs() < 0.004);
}

#[test]
fn z3ds_solver_meets_wind_folds_and_shapes_as_jolts_does() {
    // Wind on a sheet that keeps its folds, with a ball of its own behind it.
    let text = "weight = 0.3\nstretch = 0.01\nbend = 0.3\nkeep_folds = true\ndamping = 1.0\nthickness = 0.02\ntether = \"straight\"\n[pin]\nedge = \"top\"\n[[collider]]\nshape = \"sphere\"\nradius = 0.4\noffset = [0, -0.8, -0.5]\n[[collider]]\nshape = \"capsule\"\nradius = 0.1\nlength = 1.2\noffset = [0, -1.3, -0.2]\nrotation = [0, 0, 90]\n[wind]\ndrag = 1.0\nlift = 0.2\n";
    let own = format!("solver = \"gpu\"\n{text}");
    let mut app = app("own-wind", &[("jolt.cloth.toml", text), ("own.cloth.toml", &own)]);
    app.insert_resource(Wind { direction: Vec3::NEG_Z, speed: 6.0, gusts: 0.0, turbulence: 0.0, drift: 0.0, ..default() });
    let (jolt, z3d) = both(&mut app, Transform::from_xyz(0.0, 5.0, 0.0), 10, 14);
    steps(&mut app, 600);
    for entity in [jolt, z3d] {
        let at = app.world().get::<GlobalTransform>(entity).unwrap().translation();
        let places = drawn(&app, entity);
        let ball = at + Vec3::new(0.0, -0.8, -0.5);
        let nearest = places.iter().map(|p| p.distance(ball)).fold(f32::MAX, f32::min);
        assert!(nearest > 0.4 && nearest < 0.45, "it lies on the ball, not in it: {nearest}");
        assert_eq!(status(&app, entity).inside_body, 0);
    }
    // The wind holds both against the shapes much the same way. (Under a load like this,
    // seven times the cloth's weight, the order z3d's solver runs its constraints in
    // leaves it a few percent more stretched than Jolt's.)
    let (furthest, mean) = apart(&app, jolt, z3d);
    assert!(furthest < 0.08 && mean < 0.045, "{furthest} at most, {mean} on average");
    let (a, b) = (status(&app, jolt), status(&app, z3d));
    assert!(a.settled && b.settled, "{a:?} {b:?}");
    assert!((a.stretch - b.stretch).abs() < 0.04, "{} and {}", a.stretch, b.stretch);
}

#[test]
fn z3ds_solver_follows_holds_and_jumps_as_jolts_does() {
    let text = "weight = 0.25\ndamping = 0.5\n[pin]\nedge = \"top\"\n";
    let own = format!("solver = \"gpu\"\n{text}");
    let mut app = app("own-follow", &[("jolt.cloth.toml", text), ("own.cloth.toml", &own)]);
    let (jolt, z3d) = both(&mut app, Transform::from_xyz(0.0, 5.0, 0.0), 6, 10);
    steps(&mut app, 120);
    // Carried along, the way it faces, at 3 m/s: the held row stays on its entity and the
    // rest trails the same way on both.
    for n in 0..90 {
        for entity in [jolt, z3d] {
            app.world_mut().get_mut::<Transform>(entity).unwrap().translation.z += 0.05;
        }
        app.update();
        if n == 20 || n == 89 {
            let (furthest, mean) = apart(&app, jolt, z3d);
            assert!(furthest < 0.06 && mean < 0.025, "step {n}: {furthest} at most, {mean} on average");
            for entity in [jolt, z3d] {
                let at = app.world().get::<GlobalTransform>(entity).unwrap().translation();
                let places = drawn(&app, entity);
                assert!(places[..7].iter().all(|p| (p.y - at.y).abs() < 1.0e-3 && (p.z - at.z).abs() < 1.0e-3), "the held row left its entity");
                if n == 20 {
                    assert!(places.last().unwrap().z < at.z - 0.1, "it doesn't trail");
                }
            }
        }
    }
    // Held: every vertex where the mesh has it. Let go: it falls back the same.
    for entity in [jolt, z3d] {
        app.world_mut().get_mut::<Cloth>(entity).unwrap().enabled = false;
    }
    steps(&mut app, 5);
    for entity in [jolt, z3d] {
        let at = app.world().get::<GlobalTransform>(entity).unwrap().translation();
        assert!(drawn(&app, entity).iter().all(|p| (p.z - at.z).abs() < 1.0e-3), "held, it lies in its mesh's plane");
        app.world_mut().get_mut::<Cloth>(entity).unwrap().enabled = true;
    }
    // A jump of 300 m: both go along as they hang.
    steps(&mut app, 240);
    for entity in [jolt, z3d] {
        app.world_mut().get_mut::<Transform>(entity).unwrap().translation += Vec3::new(300.0, 20.0, -40.0);
    }
    steps(&mut app, 2);
    let (furthest, _) = apart(&app, jolt, z3d);
    assert!(furthest < 0.01, "after the jump: {furthest}");
    for entity in [jolt, z3d] {
        let at = app.world().get::<GlobalTransform>(entity).unwrap().translation();
        let low = drawn(&app, entity).iter().map(|p| p.y).fold(f32::MAX, f32::min);
        assert!((low - (at.y - 1.0)).abs() < 0.03, "it hangs under its entity after the jump: {low} under {}", at.y);
    }
}
