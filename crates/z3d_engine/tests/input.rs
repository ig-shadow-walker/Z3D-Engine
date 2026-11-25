//! Actions from keys and gamepads, without real devices: the tests send Bevy the same events a
//! keyboard or a controller does.

use std::time::Duration;

use bevy::input::ButtonState;
use bevy::input::gamepad::{GamepadAxis, GamepadButton, GamepadConnection, GamepadConnectionEvent, RawGamepadAxisChangedEvent, RawGamepadButtonChangedEvent, RawGamepadEvent};
use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use z3d_engine::input::{Actions, Binding, InputConfig, InputPlugin};

const CONFIG: &str = r#"
players = 2

[actions]
jump = ["Space", "gamepad:South"]
move = ["WASD", "gamepad:LeftStick"]
interact = { bind = ["E"], hold = 0.3 }
dodge = { bind = ["Q"], double_tap = 0.3 }
throw = { bind = ["T"], tap = 0.2 }
aim = ["mouse:Right"]
fire = { bind = ["F"], chord = "aim" }
select = { bind = ["Enter"], context = "menu" }

[contexts]
menu = false
"#;

fn game(save_to: Option<std::path::PathBuf>) -> App {
    let config = InputConfig::from_table(&CONFIG.parse().unwrap()).unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, InputPlugin { config, save_to }))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(100)));
    app.update();
    app
}

fn key(app: &mut App, key_code: KeyCode, down: bool) {
    app.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key: Key::Unidentified(NativeKey::Unidentified),
        state: if down { ButtonState::Pressed } else { ButtonState::Released },
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
}

fn actions(app: &App) -> &Actions {
    app.world().resource::<Actions>()
}

/// A controller, as the gamepad backends announce one.
fn connect_gamepad(app: &mut App) -> Entity {
    let gamepad = app.world_mut().spawn_empty().id();
    let event = GamepadConnectionEvent::new(gamepad, GamepadConnection::Connected { name: "Test pad".into(), vendor_id: None, product_id: None });
    app.world_mut().write_message(RawGamepadEvent::from(event.clone()));
    app.world_mut().write_message(event);
    app.update();
    gamepad
}

fn gamepad_button(app: &mut App, gamepad: Entity, button: GamepadButton, value: f32) {
    app.world_mut().write_message(RawGamepadEvent::from(RawGamepadButtonChangedEvent::new(gamepad, button, value)));
}

fn gamepad_axis(app: &mut App, gamepad: Entity, axis: GamepadAxis, value: f32) {
    app.world_mut().write_message(RawGamepadEvent::from(RawGamepadAxisChangedEvent::new(gamepad, axis, value)));
}

#[test]
fn keys_drive_buttons_and_directions() {
    let mut app = game(None);
    key(&mut app, KeyCode::Space, true);
    key(&mut app, KeyCode::KeyW, true);
    key(&mut app, KeyCode::KeyD, true);
    app.update();
    assert!(actions(&app).just_pressed("jump") && actions(&app).pressed("jump"));
    let direction = actions(&app).axis("move");
    assert!((direction - Vec2::new(1.0, 1.0).normalize()).length() < 1e-3, "W and D: up-right, {direction}");
    app.update();
    assert!(!actions(&app).just_pressed("jump") && actions(&app).pressed("jump"), "pressed, no longer just pressed");
    key(&mut app, KeyCode::Space, false);
    app.update();
    assert!(actions(&app).just_released("jump"));
}

#[test]
fn each_player_has_their_own_gamepad() {
    let mut app = game(None);
    let first = connect_gamepad(&mut app);
    let second = connect_gamepad(&mut app);
    gamepad_button(&mut app, second, GamepadButton::South, 1.0);
    gamepad_axis(&mut app, first, GamepadAxis::LeftStickX, 1.0);
    app.update();
    assert!(!actions(&app).pressed("jump") && actions(&app).player(1).pressed("jump"), "the second pad is player 2's");
    assert!(actions(&app).axis("move").x > 0.9, "the first pad is player 1's: {}", actions(&app).axis("move"));
    assert_eq!(actions(&app).player(1).axis("move"), Vec2::ZERO);
    // The keyboard is player 1's only.
    key(&mut app, KeyCode::Space, true);
    app.update();
    assert!(actions(&app).pressed("jump"));
}

#[test]
fn hold_tap_double_tap_and_chords() {
    let mut app = game(None);
    // Held 0.3 s (100 ms frames): triggered once.
    key(&mut app, KeyCode::KeyE, true);
    let mut fired = 0;
    for _ in 0..6 {
        app.update();
        fired += actions(&app).triggered("interact") as u32;
    }
    assert_eq!(fired, 1, "a hold triggers once");

    // Two presses close together: the second triggers.
    for (down, expect) in [(true, false), (false, false), (true, true)] {
        key(&mut app, KeyCode::KeyQ, down);
        app.update();
        assert_eq!(actions(&app).triggered("dodge"), expect);
    }

    // A quick press and release: a tap; a long one isn't.
    key(&mut app, KeyCode::KeyT, true);
    app.update();
    key(&mut app, KeyCode::KeyT, false);
    app.update();
    assert!(actions(&app).triggered("throw"));
    key(&mut app, KeyCode::KeyT, true);
    for _ in 0..4 {
        app.update();
    }
    key(&mut app, KeyCode::KeyT, false);
    app.update();
    assert!(!actions(&app).triggered("throw"), "held too long for a tap");

    // Fire only while aiming.
    key(&mut app, KeyCode::KeyF, true);
    app.update();
    assert!(!actions(&app).pressed("fire"), "not aiming");
    app.world_mut().resource_mut::<Actions>().set(0, "aim", Vec2::X);
    app.update();
    assert!(actions(&app).pressed("fire"), "aiming");
}

#[test]
fn contexts_turn_actions_on_and_off() {
    let mut app = game(None);
    key(&mut app, KeyCode::Enter, true);
    app.update();
    assert!(!actions(&app).pressed("select"), "the menu context starts off");
    app.world_mut().resource_mut::<Actions>().set_context("menu", true);
    app.update();
    assert!(actions(&app).pressed("select"));
}

#[test]
fn players_rebind_and_their_bindings_are_kept() {
    let dir = std::env::temp_dir().join(format!("z3d-input-{}", std::process::id()));
    let file = dir.join("input.toml");
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = game(Some(file.clone()));

    // "Press a key": the next key pressed becomes the binding.
    app.world_mut().resource_mut::<Actions>().listen("jump", 0);
    key(&mut app, KeyCode::KeyK, true);
    app.update();
    assert_eq!(actions(&app).bindings("jump")[0], Binding::Key(KeyCode::KeyK));
    assert!(actions(&app).listening().is_none());
    key(&mut app, KeyCode::KeyK, false);
    app.update();
    key(&mut app, KeyCode::KeyK, true);
    app.update();
    assert!(actions(&app).pressed("jump"), "K jumps now");

    // The next game has it too.
    assert!(std::fs::read_to_string(&file).unwrap().contains("jump"));
    let next = game(Some(file.clone()));
    assert_eq!(actions(&next).bindings("jump")[0], Binding::Key(KeyCode::KeyK));
    assert!(actions(&next).is_rebound("jump") && !actions(&next).is_rebound("move"));

    // Reset: z3d.toml's again.
    app.world_mut().resource_mut::<Actions>().reset("jump");
    assert_eq!(actions(&app).bindings("jump")[0], Binding::Key(KeyCode::Space));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mistakes_in_z3d_toml_say_what_to_write() {
    let read = |text: &str| InputConfig::from_table(&text.parse().unwrap()).unwrap_err();
    assert!(read("[actions]\njump = [\"Spacebarr\"]").contains("isn't a key"));
    assert!(read("[actions]\nfire = { bind = [\"F\"], chord = \"aim\" }").contains("isn't an action"));
    assert!(read("[actions]\nwalk = { bind = [\"gamepad:LeftStick\"], axis = \"1d\" }").contains("is 2D"));
    assert!(read("[actions]\njump = { bind = [\"Space\"], hld = 0.3 }").contains("there's no `hld`"));
}



fn touch(app: &mut App, id: u64, phase: bevy::input::touch::TouchPhase, x: f32, y: f32) {
    app.world_mut().write_message(bevy::input::touch::TouchInput { phase, position: Vec2::new(x, y), window: Entity::PLACEHOLDER, force: None, id });
}

#[test]
fn on_screen_controls_drive_actions() {
    use bevy::input::touch::TouchPhase;
    use bevy::ui::{ComputedNode, UiGlobalTransform};
    use z3d_engine::input::{TouchButton, TouchStick};

    let mut app = game(None);
    let node = |size: f32| ComputedNode { size: Vec2::splat(size), inverse_scale_factor: 1.0, ..default() };
    // A stick 200 pixels across centred at (300, 300), a button at (600, 300).
    app.world_mut().spawn((TouchStick { action: "move".into(), floating: false }, node(200.0), UiGlobalTransform::from_translation(Vec2::new(300.0, 300.0))));
    app.world_mut().spawn((TouchButton { action: "jump".into() }, node(100.0), UiGlobalTransform::from_translation(Vec2::new(600.0, 300.0))));

    touch(&mut app, 1, TouchPhase::Started, 300.0, 300.0);
    touch(&mut app, 2, TouchPhase::Started, 600.0, 300.0);
    app.update();
    // The finger to the stick's top edge (screen y grows down): straight up.
    touch(&mut app, 1, TouchPhase::Moved, 300.0, 200.0);
    app.update();
    assert!((actions(&app).axis("move") - Vec2::Y).length() < 1e-3, "{}", actions(&app).axis("move"));
    assert!(actions(&app).pressed("jump"), "the button is held");

    touch(&mut app, 1, TouchPhase::Ended, 300.0, 200.0);
    touch(&mut app, 2, TouchPhase::Ended, 600.0, 300.0);
    app.update();
    app.update();
    assert_eq!(actions(&app).axis("move"), Vec2::ZERO, "let go of");
    assert!(!actions(&app).pressed("jump"));

    // A quick touch elsewhere is a tap.
    touch(&mut app, 3, TouchPhase::Started, 50.0, 50.0);
    app.update();
    touch(&mut app, 3, TouchPhase::Ended, 52.0, 51.0);
    app.update();
    assert_eq!(app.world().resource::<z3d_engine::input::Gestures>().taps.len(), 1);
}
