//! `z3d shot`: a picture of what the game's cameras see, saved as a PNG.
//!
//! The cameras are pointed at an image for the capture (and back afterwards), so this works
//! the same with a window, without one (headless), and while the display sleeps. The capture
//! waits until Bevy has no shaders still compiling, so the picture shows the scene rather
//! than an empty first frame (and, with raytraced lighting, a second more, for the light to
//! settle). With a visible window, the window can blink for a frame.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::camera::RenderTarget;
use bevy::window::WindowRef;
use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use bevy::render::render_resource::{PipelineCache, TextureFormat};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::window::PrimaryWindow;
use serde_json::{Value, json};

/// How many shaders the renderer is still compiling, shared from the render world.
#[derive(Resource, Clone, Default)]
struct ShadersCompiling(Arc<AtomicUsize>);

/// Finished captures: their id, and the file or an error.
type Finished = Arc<Mutex<HashMap<u64, Result<String, String>>>>;

#[derive(Resource, Default)]
pub struct Shots {
    next_id: u64,
    pending: Vec<Shot>,
    finished: Finished,
}

struct Shot {
    id: u64,
    path: PathBuf,
    camera: Option<Entity>,
    size: UVec2,
    started: Instant,
    image: Option<Handle<Image>>,
    /// Cameras pointed at the image, with where they pointed before.
    restore: Vec<(Entity, Option<RenderTarget>)>,
    /// The camera made to draw the game's interface for the picture (Bevy's interface
    /// follows cameras showing the window, which none is while pictured).
    ui_camera: Option<Entity>,
    ready_frames: u32,
    capturing: bool,
    /// A viewpoint for the picture: the camera is moved there (from, looking at) for it.
    viewpoint: Option<(Vec3, Vec3)>,
    /// The camera moved for the viewpoint, and where it was.
    moved: Option<(Entity, Transform)>,
    /// A camera switched on for the picture (it was inactive), to switch off again.
    switched_on: Option<Entity>,
}

pub struct ShotPlugin;

impl Plugin for ShotPlugin {
    fn build(&self, app: &mut App) {
        let compiling = ShadersCompiling::default();
        app.insert_resource(compiling.clone())
            .init_resource::<Shots>()
            .add_systems(Update, take_shots)
            .add_systems(PostUpdate, hold_viewpoints.before(bevy::transform::TransformSystems::Propagate));
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app.insert_resource(compiling).add_systems(Render, count_compiling.in_set(RenderSystems::Cleanup));
        }
    }
}

fn count_compiling(cache: Res<PipelineCache>, compiling: Res<ShadersCompiling>) {
    compiling.0.store(cache.waiting_pipelines().count(), Ordering::Relaxed);
}

/// `z3d.shot`: `{ "path": "/abs/file.png", "camera": "address", "width": 1280, "height": 720,
/// "from": [x, y, z], "at": [x, y, z] }` → `{ "id": n }`. The picture is taken over the next
/// frames; ask `z3d.shot_status` for it. With `from` (and `at`, what to look at), the camera
/// (the one asked for, or the game's) is moved there for the picture, then put back. A
/// camera that's switched off is switched on for the picture.
pub fn shot(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    let path = params["path"].as_str().ok_or_else(|| BrpError::internal("give a `path` for the picture"))?;
    let camera = match params["camera"].as_str() {
        Some(address) => {
            let entity = super::find_entity(world, address).map_err(BrpError::internal)?;
            if world.get::<Camera>(entity).is_none() {
                return Err(BrpError::internal(format!("`{address}` isn't a camera")));
            }
            Some(entity)
        }
        None => None,
    };
    let point = |name: &str| -> Result<Option<Vec3>, BrpError> {
        match &params[name] {
            Value::Null => Ok(None),
            Value::Array(v) if v.len() == 3 && v.iter().all(Value::is_number) => {
                Ok(Some(Vec3::new(v[0].as_f64().unwrap_or(0.0) as f32, v[1].as_f64().unwrap_or(0.0) as f32, v[2].as_f64().unwrap_or(0.0) as f32)))
            }
            _ => Err(BrpError::internal(format!("`{name}` is three numbers: [x, y, z]"))),
        }
    };
    let viewpoint = match (point("from")?, point("at")?) {
        (Some(from), at) => Some((from, at.unwrap_or(Vec3::ZERO))),
        (None, Some(_)) => return Err(BrpError::internal("`at` goes with `from`: where the camera is, and what it looks at")),
        (None, None) => None,
    };
    // A viewpoint without a camera named: the game's own (the topmost showing the window).
    let camera = match (camera, viewpoint) {
        (None, Some(_)) => {
            let mut cameras = world.query::<(Entity, &Camera, Option<&RenderTarget>)>();
            let main = cameras
                .iter(world)
                .filter(|(_, c, t)| c.is_active && matches!(t, None | Some(RenderTarget::Window(WindowRef::Primary))))
                .max_by_key(|(_, c, _)| c.order)
                .map(|(e, ..)| e);
            Some(main.ok_or_else(|| BrpError::internal("the game has no active camera to move for the picture; name one with `camera`"))?)
        }
        (camera, _) => camera,
    };
    // The window's size, or the size asked for, or 1280×720 without a window.
    let mut windows = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let window_size = windows.iter(world).next().map(|w| UVec2::new(w.physical_width(), w.physical_height()));
    let size = UVec2::new(
        params["width"].as_u64().map(|w| w as u32).or(window_size.map(|s| s.x)).unwrap_or(1280).max(1),
        params["height"].as_u64().map(|h| h as u32).or(window_size.map(|s| s.y)).unwrap_or(720).max(1),
    );
    let mut shots = world.resource_mut::<Shots>();
    shots.next_id += 1;
    let id = shots.next_id;
    shots.pending.push(Shot {
        id,
        path: PathBuf::from(path),
        camera,
        size,
        started: Instant::now(),
        image: None,
        restore: Vec::new(),
        ui_camera: None,
        ready_frames: 0,
        capturing: false,
        viewpoint,
        moved: None,
        switched_on: None,
    });
    Ok(json!({ "id": id, "width": size.x, "height": size.y }))
}

/// `z3d.shot_status`: `{ "id": n }` → `{ "done": bool, "path": ..., "error": ... }`.
pub fn shot_status(In(params): In<Option<Value>>, shots: Res<Shots>) -> BrpResult {
    let id = params.as_ref().and_then(|p| p["id"].as_u64()).ok_or_else(|| BrpError::internal("give the shot's `id`"))?;
    let finished = shots.finished.lock().map_err(|_| BrpError::internal("the shot list is unavailable"))?;
    Ok(match finished.get(&id) {
        Some(Ok(path)) => json!({ "done": true, "path": path }),
        Some(Err(error)) => json!({ "done": true, "error": error }),
        None => json!({ "done": false }),
    })
}

fn take_shots(
    mut commands: Commands,
    mut shots: ResMut<Shots>,
    mut images: ResMut<Assets<Image>>,
    compiling: Res<ShadersCompiling>,
    cameras: Query<(Entity, &Camera, Option<&RenderTarget>, Option<&Transform>)>,
    ui_cameras: Query<(), With<IsDefaultUiCamera>>,
    presets: Option<Res<crate::render::RenderPresets>>,
    raytracing: Option<Res<crate::render::RaytracingSupport>>,
) {
    let finished = shots.finished.clone();
    // Raytraced lighting builds up over frames (and a camera without a window draws only for
    // the picture), so it gets a second to settle.
    let raytraced = raytracing.is_some_and(|r| r.0) && presets.is_some_and(|p| p.settings().raytracing);
    let settle = if raytraced { 60 } else { 3 };
    let mut done = Vec::new();
    for shot in &mut shots.pending {
        if shot.image.is_none() {
            let image = images.add(Image::new_target_texture(shot.size.x, shot.size.y, TextureFormat::Rgba8UnormSrgb, None));
            // The camera asked for, or every active camera showing the window (or nothing).
            for (entity, camera, target, transform) in &cameras {
                let shows_window = matches!(target, None | Some(RenderTarget::Window(WindowRef::Primary)));
                let wanted = match shot.camera {
                    Some(chosen) => chosen == entity,
                    None => camera.is_active && shows_window,
                };
                if wanted {
                    shot.restore.push((entity, target.cloned()));
                    commands.entity(entity).insert(RenderTarget::Image(image.clone().into()));
                    // A camera that's off draws nothing: on for the picture.
                    if !camera.is_active {
                        commands.entity(entity).insert(Camera { is_active: true, ..camera.clone() });
                        shot.switched_on = Some(entity);
                    }
                    if shot.viewpoint.is_some() {
                        shot.moved = Some((entity, transform.copied().unwrap_or_default()));
                    }
                }
            }
            // The interface on the topmost camera pictured, unless the game picked one itself.
            if ui_cameras.is_empty()
                && let Some((top, _)) = shot.restore.iter().filter_map(|(e, _)| cameras.get(*e).ok().map(|(e, c, ..)| (e, c.order))).max_by_key(|(_, order)| *order)
            {
                commands.entity(top).insert(IsDefaultUiCamera);
                shot.ui_camera = Some(top);
            }
            shot.image = Some(image);
            if shot.restore.is_empty() {
                finished.lock().map(|mut f| f.insert(shot.id, Err("the game has no active camera to take a picture with".into()))).ok();
                done.push(shot.id);
            }
            continue;
        }
        if !shot.capturing {
            // Capture once nothing has been compiling for a few frames (or after 10 seconds).
            if compiling.0.load(Ordering::Relaxed) == 0 {
                shot.ready_frames += 1;
            } else {
                shot.ready_frames = 0;
            }
            if shot.ready_frames >= settle || shot.started.elapsed() > Duration::from_secs(10) {
                shot.capturing = true;
                let (id, path, finished) = (shot.id, shot.path.clone(), finished.clone());
                let image = shot.image.clone().expect("made above");
                commands.spawn(Screenshot::image(image)).observe(move |captured: On<ScreenshotCaptured>| {
                    let result = save(&captured.image, &path).map(|()| path.to_string_lossy().into_owned());
                    finished.lock().map(|mut f| f.insert(id, result)).ok();
                });
            }
            continue;
        }
        if finished.lock().is_ok_and(|f| f.contains_key(&shot.id)) {
            for (entity, target) in shot.restore.drain(..) {
                if let Ok(mut camera) = commands.get_entity(entity) {
                    match target {
                        Some(target) => camera.insert(target),
                        None => camera.remove::<RenderTarget>(),
                    };
                }
            }
            if let Some(camera) = shot.ui_camera.take()
                && let Ok(mut camera) = commands.get_entity(camera)
            {
                camera.remove::<IsDefaultUiCamera>();
            }
            if let Some((entity, transform)) = shot.moved.take()
                && let Ok(mut camera) = commands.get_entity(entity)
            {
                camera.insert(transform);
            }
            if let Some(entity) = shot.switched_on.take()
                && let Ok((_, camera, ..)) = cameras.get(entity)
            {
                commands.entity(entity).insert(Camera { is_active: false, ..camera.clone() });
            }
            done.push(shot.id);
        }
    }
    shots.pending.retain(|shot| !done.contains(&shot.id));
}

/// Keeps cameras at the viewpoints asked for while their pictures are taken, after the game's
/// own systems (a follow camera) have moved them.
fn hold_viewpoints(shots: Res<Shots>, mut transforms: Query<&mut Transform>) {
    for shot in &shots.pending {
        if let (Some((from, at)), Some((camera, _))) = (shot.viewpoint, shot.moved)
            && let Ok(mut transform) = transforms.get_mut(camera)
        {
            let up = if (at - from).normalize_or_zero().y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
            *transform = Transform::from_translation(from).looking_at(at, up);
        }
    }
}

fn save(image: &Image, path: &std::path::Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
    }
    let picture = image.clone().try_into_dynamic().map_err(|e| format!("couldn't read the picture: {e}"))?;
    picture.to_rgb8().save(path).map_err(|e| format!("couldn't save {}: {e}", path.display()))
}
