//! Sounds, music, buses and ducking, played silently (no sound device): the same states and
//! timing as with one, on game time.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use z3d_engine::audio::{Audio, AudioConfig, AudioMixer, AudioPlugin, MusicTrack, PauseSound, Sound, SoundState, SoundStatus};

/// A WAV file of silence, `seconds` long.
fn wav(seconds: f32) -> Vec<u8> {
    let rate = 8000u32;
    let samples = (seconds * rate as f32) as u32;
    let data = samples * 2;
    let mut bytes = Vec::new();
    bytes.extend(b"RIFF");
    bytes.extend((36 + data).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes()); // PCM
    bytes.extend(1u16.to_le_bytes()); // mono
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(data.to_le_bytes());
    bytes.resize(bytes.len() + data as usize, 0);
    bytes
}

fn assets(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("audio-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("audio")).unwrap();
    std::fs::write(dir.join("audio/beep.wav"), wav(0.5)).unwrap();
    std::fs::write(dir.join("audio/song.wav"), wav(3.0)).unwrap();
    std::fs::write(dir.join("audio/talk.wav"), wav(1.0)).unwrap();
    std::fs::write(dir.join("audio/broken.wav"), b"not a sound").unwrap();
    dir
}

fn game(dir: &Path, config: &str) -> App {
    let config = AudioConfig::from_table(&config.parse().unwrap()).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        TransformPlugin,
        AudioPlugin { config, save_to: Some(dir.join("data/audio.toml")), silent: true },
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(100)));
    app.update();
    app
}

/// Runs frames until `done`, or panics after a few seconds (files load on other threads).
fn until(app: &mut App, what: &str, done: impl Fn(&mut App) -> bool) {
    for _ in 0..300 {
        app.update();
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what} never happened");
}

fn state(app: &App, entity: Entity) -> Option<SoundState> {
    app.world().get::<SoundStatus>(entity).map(|s| s.state)
}

#[test]
fn a_sound_plays_then_finishes() {
    let dir = assets("plays");
    let mut app = game(&dir, "");
    let beep = app.world_mut().spawn(Sound::new("audio/beep.wav")).id();
    until(&mut app, "the beep starting", |app| state(app, beep) == Some(SoundState::Playing));
    assert!((app.world().get::<SoundStatus>(beep).unwrap().duration - 0.5).abs() < 0.01, "its length");
    assert_eq!(app.world().resource::<AudioMixer>().times_played("audio/beep.wav"), 1);
    // 0.5 s at 0.1 s a frame.
    for _ in 0..7 {
        app.update();
    }
    assert_eq!(state(&app, beep), Some(SoundState::Finished));
    assert!(app.world().get_entity(beep).is_ok(), "not a one-shot: the entity stays");
}

#[test]
fn one_shots_despawn_and_music_crossfades() {
    let dir = assets("music");
    let mut app = game(&dir, "");
    app.world_mut().run_system_once(|mut audio: Audio| {
        audio.play("audio/beep.wav");
        audio.play_music("audio/song.wav", 1.0);
    })
    .unwrap();
    let music = |app: &mut App| app.world_mut().query_filtered::<Entity, With<MusicTrack>>().iter(app.world()).collect::<Vec<_>>();
    until(&mut app, "the music starting", |app| music(app).first().is_some_and(|m| state(app, *m) == Some(SoundState::Playing)));
    let first = music(&mut app)[0];
    for _ in 0..8 {
        app.update();
    }
    let sounds = app.world_mut().query::<&Sound>().iter(app.world()).count();
    assert_eq!(sounds, 1, "the beep despawned when done; the music loops on");

    // New music: the old fades out over 1 s and goes; the new one plays.
    app.world_mut().run_system_once(|mut audio: Audio| {
        audio.play_music("audio/talk.wav", 1.0);
    })
    .unwrap();
    app.update();
    assert_eq!(state(&app, first), Some(SoundState::Stopping));
    until(&mut app, "the old music going", |app| app.world().get_entity(first).is_err());
    let now = music(&mut app);
    assert_eq!(now.len(), 1);
    assert_ne!(now[0], first);
}

#[test]
fn voices_duck_the_music_and_pausing_holds_a_sound() {
    let dir = assets("duck");
    let mut app = game(&dir, "[buses]\nmusic = { ducked_by = \"voice\", duck = 0.25 }\nvoice = {}\neffects = {}");
    let song = app.world_mut().spawn(Sound::new("audio/song.wav").on("music").looped()).id();
    until(&mut app, "the song starting", |app| state(app, song) == Some(SoundState::Playing));
    assert!(!app.world().resource::<AudioMixer>().bus("music").unwrap().ducked);

    let talk = app.world_mut().spawn(Sound::new("audio/talk.wav").on("voice")).id();
    until(&mut app, "the voice starting", |app| state(app, talk) == Some(SoundState::Playing));
    app.update();
    let music = app.world().resource::<AudioMixer>().bus("music").unwrap().clone();
    assert!(music.ducked && (music.level() - 0.25).abs() < 1e-6, "ducked to a quarter");
    until(&mut app, "the voice ending", |app| state(app, talk) == Some(SoundState::Finished));
    app.update();
    assert!(!app.world().resource::<AudioMixer>().bus("music").unwrap().ducked, "back up after");

    // Paused: its position holds.
    app.world_mut().entity_mut(song).insert(PauseSound);
    app.update();
    let held = app.world().get::<SoundStatus>(song).unwrap().position;
    for _ in 0..5 {
        app.update();
    }
    assert_eq!(state(&app, song), Some(SoundState::Paused));
    assert_eq!(app.world().get::<SoundStatus>(song).unwrap().position, held);
}

#[test]
fn players_volumes_are_kept_and_bad_files_say_so() {
    let dir = assets("volumes");
    let mut app = game(&dir, "");
    let mut mixer = app.world_mut().resource_mut::<AudioMixer>();
    mixer.set_volume("music", 0.4).unwrap();
    mixer.set_volume("master", 0.9).unwrap();
    assert!(mixer.set_volume("drums", 0.5).unwrap_err().contains("there's no bus"));
    let next = game(&dir, "");
    let mixer = next.world().resource::<AudioMixer>();
    assert_eq!((mixer.volume("music"), mixer.volume("master")), (Some(0.4), Some(0.9)), "the next game has them");

    let broken = app.world_mut().spawn(Sound::new("audio/broken.wav")).id();
    until(&mut app, "the broken file failing", |app| state(app, broken) == Some(SoundState::Failed));
    assert!(app.world().get::<SoundStatus>(broken).unwrap().error.is_some());
}
