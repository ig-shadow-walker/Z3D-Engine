//! Animation in a running app: tweens on fields, and a sprite animator's state machine
//! showing frames and firing events. (Models' skeletal animation needs a model spawned and
//! is checked in a running game: `z3d anim`, playtests.)

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::curve::EaseFunction;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use z3d_engine::animation::{AnimationPlugin, Animator, AnimatorEvent, AnimatorStatus, Tween, TweenDone, TweenEnd, TweenRepeat, TweenValue, Tweens};

fn dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("animation-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn app(dir: &Path) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        bevy::image::ImagePlugin::default(),
        TransformPlugin,
        bevy::animation::AnimationPlugin,
        AnimationPlugin,
    ))
    .init_asset::<TextureAtlasLayout>()
    // The image loader comes with rendering, which a test hasn't.
    .register_asset_loader(bevy::image::ImageLoader::new(bevy::image::CompressedImageFormats::empty()))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(50)));
    app.finish();
    app.cleanup();
    app.update();
    app
}

fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

#[test]
fn tweens_take_fields_to_values() {
    let mut app = app(&dir("tweens"));
    let done = Arc::new(Mutex::new(Vec::new()));
    let seen = done.clone();
    app.add_observer(move |event: On<TweenDone>| seen.lock().unwrap().push(event.field.clone()));
    let door = app
        .world_mut()
        .spawn((Transform::default(), Tween { then: TweenEnd::Remove, ease: EaseFunction::Linear, ..Tween::new("Transform.translation.y", TweenValue::Float(2.0), 1.0) }))
        .id();
    let coin = app
        .world_mut()
        .spawn((
            Transform::default(),
            Tweens(vec![
                Tween { repeat: TweenRepeat::PingPong, times: 2, ease: EaseFunction::Linear, ..Tween::new("Transform.scale", TweenValue::Vec3(Vec3::splat(3.0)), 1.0) },
                Tween { ease: EaseFunction::Linear, ..Tween::new("Transform.rotation", TweenValue::Angles(Vec3::new(0.0, 90.0, 0.0)), 1.0) },
                Tween::new("Transform.translation.q", TweenValue::Float(1.0), 1.0),
                Tween::new("Transform.translation.x", TweenValue::Vec2(Vec2::ONE), 1.0),
            ]),
        ))
        .id();
    frames(&mut app, 10); // 0.5 s
    let y = app.world().get::<Transform>(door).unwrap().translation.y;
    assert!((y - 1.0).abs() < 0.06, "half way: {y}");
    frames(&mut app, 12);
    assert_eq!(app.world().get::<Transform>(door).unwrap().translation.y, 2.0);
    assert!(app.world().get::<Tween>(door).is_none(), "then: Remove");
    let transform = *app.world().get::<Transform>(coin).unwrap();
    assert!((transform.rotation.to_euler(EulerRot::YXZ).0.to_degrees() - 90.0).abs() < 0.1);
    // Ping-pong: at 1.1 s it's on its way back.
    assert!(transform.scale.x < 3.0 && transform.scale.x > 2.0, "{}", transform.scale);
    let tweens = &app.world().get::<Tweens>(coin).unwrap().0;
    assert!(tweens[2].error.as_ref().unwrap().contains("no `translation.q`"), "{:?}", tweens[2].error);
    assert!(tweens[3].error.as_ref().unwrap().contains("is a number, but `to` is a Vec2"), "{:?}", tweens[3].error);
    frames(&mut app, 20);
    assert_eq!(app.world().get::<Transform>(coin).unwrap().scale, Vec3::ONE, "there and back, twice");
    let mut fired = done.lock().unwrap().clone();
    fired.sort();
    assert_eq!(fired, vec!["Transform.rotation", "Transform.scale", "Transform.translation.y"]);
}

#[test]
fn a_sprite_animator_plays_its_states() {
    let dir = dir("sprite");
    let sheet = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../ZettaBevy/assets/textures/rpg/chars/gabe/gabe-idle-run.png");
    std::fs::copy(sheet, dir.join("gabe.png")).unwrap();
    std::fs::write(
        dir.join("gabe.anim.toml"),
        r#"
start = "idle"
[sheet]
image = "gabe.png"
frame = [24, 24]
[params]
running = false
[clips.idle]
frames = "0"
[clips.run]
frames = "1-6"
fps = 10
events = { "2" = "step" }
[states]
idle = "idle"
run = "run"
[[transitions]]
from = "idle"
to = "run"
when = "running"
[[transitions]]
from = "run"
to = "idle"
when = "not running"
"#,
    )
    .unwrap();
    let mut app = app(&dir);
    let steps = Arc::new(Mutex::new(0));
    let count = steps.clone();
    app.add_observer(move |event: On<AnimatorEvent>| {
        assert_eq!((event.name.as_str(), event.clip.as_str(), event.state.as_str()), ("step", "run", "run"));
        *count.lock().unwrap() += 1;
    });
    let gabe = app.world_mut().spawn((Animator::new("gabe.anim.toml"), Transform::default())).id();
    for _ in 0..200 {
        app.update();
        if app.world().get::<AnimatorStatus>(gabe).unwrap().ready {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = app.world().get::<AnimatorStatus>(gabe).unwrap().clone();
    assert!(status.ready, "{:?}", status.error);
    assert_eq!(status.state("base"), Some("idle"));
    let frame = |app: &App| app.world().get::<Sprite>(gabe).unwrap().texture_atlas.as_ref().unwrap().index;
    assert_eq!(frame(&app), 0);

    app.world_mut().get_mut::<Animator>(gabe).unwrap().set_bool("running", true);
    frames(&mut app, 1);
    assert_eq!(app.world().get::<AnimatorStatus>(gabe).unwrap().state("base"), Some("run"));
    // 10 frames a second, 0.05 s a step: the sheet's frames 1 to 6, then round again.
    let mut seen = Vec::new();
    for _ in 0..12 {
        frames(&mut app, 1);
        seen.push(frame(&app));
    }
    assert_eq!(seen, vec![1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 1]);
    assert_eq!(*steps.lock().unwrap(), 1, "the step at the run's third frame, once round");
    app.world_mut().get_mut::<Animator>(gabe).unwrap().set_bool("running", false);
    frames(&mut app, 2);
    assert_eq!(frame(&app), 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// A model of three nodes; with `clips`, a turn of the arm by that many degrees in one second.
fn model(dir: &Path, name: &str, clips: &[(&str, f32)]) {
    let mut bin: Vec<u8> = [0.0f32, 1.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    let (mut views, mut accessors, mut animations) = (vec![r#"{"buffer":0,"byteOffset":0,"byteLength":8}"#.to_string()], vec![r#"{"bufferView":0,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]}"#.to_string()], Vec::new());
    for (i, (clip, degrees)) in clips.iter().enumerate() {
        views.push(format!(r#"{{"buffer":0,"byteOffset":{},"byteLength":32}}"#, bin.len()));
        accessors.push(format!(r#"{{"bufferView":{},"componentType":5126,"count":2,"type":"VEC4"}}"#, i + 1));
        animations.push(format!(r#"{{"name":"{clip}","channels":[{{"sampler":0,"target":{{"node":1,"path":"rotation"}}}}],"samplers":[{{"input":0,"output":{}}}]}}"#, i + 1));
        for q in [Quat::IDENTITY, Quat::from_rotation_z(degrees.to_radians())] {
            bin.extend(q.to_array().iter().flat_map(|v| v.to_le_bytes()));
        }
    }
    let data = if clips.is_empty() {
        String::new()
    } else {
        std::fs::write(dir.join(format!("{name}.bin")), &bin).unwrap();
        format!(r#","buffers":[{{"uri":"{name}.bin","byteLength":{}}}],"bufferViews":[{}],"accessors":[{}],"animations":[{}]"#, bin.len(), views.join(","), accessors.join(","), animations.join(","))
    };
    let text = format!(r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0,2]}}],"nodes":[{{"name":"Hips","children":[1]}},{{"name":"Arm","translation":[0,1,0]}},{{"name":"Body"}}]{data}}}"#);
    std::fs::write(dir.join(format!("{name}.gltf")), text).unwrap();
}

fn until(app: &mut App, what: &str, done: impl Fn(&mut App) -> bool) {
    for _ in 0..400 {
        app.update();
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("never {what}");
}

#[test]
fn a_model_without_animations_plays_another_files_and_sees_it_change() {
    use bevy::gltf::Gltf;
    let dir = dir("model");
    model(&dir, "hero", &[]);
    model(&dir, "moves", &[("Wave", 90.0)]);
    std::fs::write(dir.join("hero.anim.toml"), "model = \"hero.gltf\"\nclips = [\"moves.gltf\"]\nstart = \"stand\"\ntransitions = []\n[states]\nstand = \"moves/Wave\"\nwave = \"Wave\"\n").unwrap();
    std::fs::write(dir.join("gone.anim.toml"), "model = \"gone.gltf\"\nclips = [\"moves.gltf\"]\nstart = \"wave\"\ntransitions = []\n[states]\nwave = \"Wave\"\n").unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        bevy::image::ImagePlugin::default(),
        TransformPlugin,
        bevy::mesh::MeshPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
        bevy::gltf::GltfPlugin::default(),
        bevy::animation::AnimationPlugin,
        AnimationPlugin,
    ))
    .init_asset::<TextureAtlasLayout>()
    .init_asset::<StandardMaterial>()
    .register_type::<(Visibility, InheritedVisibility, ViewVisibility)>()
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(50)));
    app.finish();
    app.cleanup();
    let hero = app.world_mut().spawn((Name::new("Hero"), Animator::new("hero.anim.toml"), Transform::default(), Visibility::default())).id();
    let gone = app.world_mut().spawn((Animator::new("gone.anim.toml"), Transform::default(), Visibility::default())).id();
    until(&mut app, "ready", |app| {
        let status = app.world().get::<AnimatorStatus>(hero).unwrap();
        assert_eq!(status.error, None);
        status.ready
    });
    // A model that can't be read says so, instead of loading for ever.
    until(&mut app, "an error for a missing model", |app| app.world().get::<AnimatorStatus>(gone).unwrap().error.as_ref().is_some_and(|e| e.contains("gone.gltf")));

    let arm = |app: &mut App| {
        let mut names = app.world_mut().query::<(&Name, &Transform)>();
        names.iter(app.world()).find(|(n, _)| n.as_str() == "Arm").unwrap().1.rotation.to_euler(EulerRot::ZYX).0.to_degrees()
    };
    let through = |app: &App| app.world().get::<AnimatorStatus>(hero).unwrap().layers[0].time.fract();
    frames(&mut app, 7);
    let (angle, time) = (arm(&mut app), through(&app));
    assert!((angle - time * 90.0).abs() < 5.0 && angle > 1.0, "{angle} at {time}");

    // The file changes while it plays: the new motion shows, from the state it's in.
    model(&dir, "moves", &[("Wave", 45.0), ("Bow", 10.0)]);
    let assets = app.world().resource::<AssetServer>().clone();
    assets.reload("moves.gltf");
    until(&mut app, "the new clip", |app| app.world().get::<AnimatorStatus>(hero).unwrap().clips.contains(&"moves/Bow".to_string()));
    assert!(app.world().resource::<Assets<Gltf>>().len() >= 2);
    assert_eq!(app.world().get::<AnimatorStatus>(hero).unwrap().state("base"), Some("stand"));
    frames(&mut app, 3);
    let (angle, time) = (arm(&mut app), through(&app));
    assert!((angle - time * 45.0).abs() < 5.0 && time > 0.0, "{angle} at {time}");
}
