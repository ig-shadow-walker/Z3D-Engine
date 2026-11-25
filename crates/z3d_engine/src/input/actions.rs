//! Actions: what the player does ("jump", "move"), each driven by any number of bindings (keys,
//! mouse, gamepad), declared in z3d.toml and rebindable by players.
//!
//! ```toml
//! [input]
//! players = 1                        # local players; each gets a gamepad (player 1 also the keyboard)
//!
//! [input.actions]
//! jump = ["Space", "gamepad:South"]
//! fire = ["mouse:Left", "gamepad:RightTrigger"]
//! move = ["WASD", "Arrows", "gamepad:LeftStick"]                 # 2D: from its bindings
//! look = { bind = ["mouse:Motion", "gamepad:RightStick"], sensitivity = 0.5, invert_y = false }
//! zoom = { bind = [{ negative = "Q", positive = "E" }, "mouse:Wheel"], axis = "1d" }
//! interact = { bind = ["E", "gamepad:West"], hold = 0.5 }      # triggered after 0.5 s held
//! dodge = { bind = ["gamepad:East"], double_tap = 0.3 }
//! aim_fire = { bind = ["mouse:Left"], chord = "aim" }          # only while "aim" is pressed
//! select = { bind = ["Enter", "gamepad:South"], context = "menu" }
//!
//! [input.contexts]
//! menu = false                       # contexts start on, unless set false here
//! ```
//!
//! In game code:
//!
//! ```ignore
//! fn play(actions: Res<Actions>) {
//!     if actions.just_pressed("jump") { /* ... */ }
//!     let direction: Vec2 = actions.axis("move");
//!     let player_two = actions.player(1).axis("move");
//! }
//! ```

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use bevy::input::InputSystems;
use bevy::input::gamepad::{Gamepad, GamepadButton, GamepadConnection, GamepadConnectionEvent};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;

use super::bindings::{Binding, Stick};
use super::GamepadDetails;

/// Whether an action is a button or an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    /// Pressed or not (its value is 0 to 1, for analog triggers).
    Button,
    /// One value from -1 to 1.
    Axis1d,
    /// Two values (a direction), each -1 to 1 (the mouse's motion is in pixels).
    Axis2d,
}

impl ActionKind {
    pub fn key(self) -> &'static str {
        match self {
            ActionKind::Button => "button",
            ActionKind::Axis1d => "1d",
            ActionKind::Axis2d => "2d",
        }
    }
}

/// One action, as z3d.toml declares it.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionDef {
    pub name: String,
    pub kind: ActionKind,
    pub bindings: Vec<Binding>,
    /// Only active while this context is on.
    pub context: Option<String>,
    /// Multiplies the value (mouse look speed, say).
    pub sensitivity: f32,
    pub invert_x: bool,
    pub invert_y: bool,
    /// Values smaller than this count as 0 (gamepads already have a small dead zone).
    pub deadzone: f32,
    /// Triggered once it's been held this long, in seconds.
    pub hold: Option<f32>,
    /// Triggered when released within this long, in seconds.
    pub tap: Option<f32>,
    /// Triggered when pressed again within this long, in seconds.
    pub double_tap: Option<f32>,
    /// Only active while this other action is pressed.
    pub chord: Option<String>,
}

/// z3d.toml's `[input]`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InputConfig {
    /// Local players (at least 1).
    pub players: usize,
    pub actions: Vec<ActionDef>,
    /// Contexts that start off.
    pub contexts_off: BTreeSet<String>,
}

impl InputConfig {
    pub fn from_table(table: &toml::Table) -> Result<Self, String> {
        let mut config = InputConfig { players: 1, ..default() };
        for (key, value) in table {
            match key.as_str() {
                "players" => {
                    config.players = value.as_integer().filter(|n| (1..=16).contains(n)).ok_or("[input] players is a number from 1 to 16")? as usize;
                }
                "actions" => {
                    let actions = value.as_table().ok_or("[input.actions] is a table of actions")?;
                    for (name, value) in actions {
                        config.actions.push(read_action(name, value).map_err(|e| format!("[input.actions] {name}: {e}"))?);
                    }
                }
                "contexts" => {
                    let contexts = value.as_table().ok_or("[input.contexts] is a table: context = true or false")?;
                    for (name, on) in contexts {
                        if !on.as_bool().ok_or_else(|| format!("[input.contexts] {name} is true or false"))? {
                            config.contexts_off.insert(name.clone());
                        }
                    }
                }
                other => return Err(format!("[input] has no `{other}`: it has players, actions and contexts")),
            }
        }
        let names: HashSet<&str> = config.actions.iter().map(|a| a.name.as_str()).collect();
        for action in &config.actions {
            if let Some(chord) = &action.chord
                && !names.contains(chord.as_str())
            {
                return Err(format!("[input.actions] {}: chord = \"{chord}\" isn't an action", action.name));
            }
        }
        Ok(config)
    }
}

fn read_action(name: &str, value: &toml::Value) -> Result<ActionDef, String> {
    let mut action = ActionDef {
        name: name.to_string(),
        kind: ActionKind::Button,
        bindings: Vec::new(),
        context: None,
        sensitivity: 1.0,
        invert_x: false,
        invert_y: false,
        deadzone: 0.0,
        hold: None,
        tap: None,
        double_tap: None,
        chord: None,
    };
    let mut kind = None;
    let bindings = match value {
        toml::Value::String(_) => vec![value.clone()],
        toml::Value::Array(list) => list.clone(),
        toml::Value::Table(table) => {
            let number = |v: &toml::Value| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).map(|f| f as f32);
            let mut bind = Vec::new();
            for (key, v) in table {
                let seconds = || number(v).filter(|s| *s > 0.0).ok_or(format!("{key} is a time in seconds, more than 0"));
                match key.as_str() {
                    "bind" => {
                        bind = match v {
                            toml::Value::Array(list) => list.clone(),
                            single => vec![single.clone()],
                        }
                    }
                    "axis" => {
                        kind = Some(match v.as_str() {
                            Some("1d") => ActionKind::Axis1d,
                            Some("2d") => ActionKind::Axis2d,
                            Some("button") => ActionKind::Button,
                            _ => return Err("axis is \"1d\", \"2d\" or \"button\"".into()),
                        })
                    }
                    "context" => action.context = Some(v.as_str().ok_or("context is a name")?.to_string()),
                    "chord" => action.chord = Some(v.as_str().ok_or("chord is another action's name")?.to_string()),
                    "sensitivity" => action.sensitivity = number(v).ok_or("sensitivity is a number")?,
                    "deadzone" => action.deadzone = number(v).filter(|d| (0.0..1.0).contains(d)).ok_or("deadzone is from 0 to 1")?,
                    "invert_x" => action.invert_x = v.as_bool().ok_or("invert_x is true or false")?,
                    "invert_y" => action.invert_y = v.as_bool().ok_or("invert_y is true or false")?,
                    "hold" => action.hold = Some(seconds()?),
                    "tap" => action.tap = Some(seconds()?),
                    "double_tap" => action.double_tap = Some(seconds()?),
                    other => {
                        return Err(format!(
                            "there's no `{other}`: an action has bind, axis, context, chord, sensitivity, deadzone, invert_x, invert_y, hold, tap and double_tap"
                        ));
                    }
                }
            }
            bind
        }
        _ => return Err("an action is a binding, a list of them, or a table with bind = [...]".into()),
    };
    for binding in &bindings {
        action.bindings.push(Binding::from_toml(binding)?);
    }
    action.kind = kind.unwrap_or_else(|| kind_of(&action.bindings));
    check_bindings(&action)?;
    Ok(action)
}

/// What kind of action its bindings make: 2D with any 2D binding, 1D with any 1D one.
fn kind_of(bindings: &[Binding]) -> ActionKind {
    if bindings.iter().any(Binding::is_2d) {
        ActionKind::Axis2d
    } else if bindings.iter().any(|b| matches!(b, Binding::GamepadAxis(_) | Binding::Pair { .. })) {
        ActionKind::Axis1d
    } else {
        ActionKind::Button
    }
}

fn check_bindings(action: &ActionDef) -> Result<(), String> {
    if action.kind != ActionKind::Axis2d
        && let Some(binding) = action.bindings.iter().find(|b| b.is_2d() && !matches!(b, Binding::MouseWheel))
    {
        return Err(format!("{binding} is 2D; set axis = \"2d\" to use it"));
    }
    Ok(())
}

/// One action's state for one player, this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ActionState {
    /// The value: x for buttons and 1D axes, x and y for 2D ones.
    pub value: Vec2,
    pub pressed: bool,
    pub just_pressed: bool,
    pub just_released: bool,
    /// Its condition was met this frame (pressed, or held, tapped or double-tapped long
    /// enough, as the action says).
    pub triggered: bool,
    /// Seconds it's been pressed.
    pub held: f32,
    hold_done: bool,
    /// When it was last pressed (game time), for double taps.
    last_press: Option<f32>,
}

/// What a player used last: their prompts show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Device {
    #[default]
    KeyboardMouse,
    Gamepad(Entity),
    /// The touch screen's on-screen controls.
    Touch,
}

/// Every action's state for every player, and the bindings in effect.
#[derive(Resource)]
pub struct Actions {
    defs: Vec<ActionDef>,
    /// The bindings z3d.toml gives (rebinding changes `bindings`; reset brings these back).
    defaults: HashMap<String, Vec<Binding>>,
    bindings: HashMap<String, Vec<Binding>>,
    players: Vec<HashMap<String, ActionState>>,
    devices: Vec<Device>,
    contexts_off: HashSet<String>,
    /// Values set directly (by agents and tests), per player.
    forced: Vec<HashMap<String, Vec2>>,
    listening: Option<(String, usize)>,
    /// Gamepads in the order they were connected (which player has which).
    pad_order: Vec<Entity>,
    /// The on-screen touch controls' values this frame (player 1's).
    touch: HashMap<String, Vec2>,
    /// Where players' rebindings are kept, if anywhere.
    save_to: Option<PathBuf>,
    warned: Mutex<HashSet<String>>,
}

impl Actions {
    pub fn new(config: &InputConfig, save_to: Option<PathBuf>) -> Self {
        let defaults: HashMap<String, Vec<Binding>> = config.actions.iter().map(|a| (a.name.clone(), a.bindings.clone())).collect();
        let players = config.players.max(1);
        let mut actions = Actions {
            defs: config.actions.clone(),
            bindings: defaults.clone(),
            defaults,
            players: vec![HashMap::new(); players],
            devices: vec![Device::default(); players],
            contexts_off: config.contexts_off.iter().cloned().collect(),
            forced: vec![HashMap::new(); players],
            listening: None,
            pad_order: Vec::new(),
            touch: HashMap::new(),
            save_to,
            warned: Mutex::new(HashSet::new()),
        };
        actions.load_saved();
        actions
    }

    /// Every action z3d.toml declares.
    pub fn definitions(&self) -> &[ActionDef] {
        &self.defs
    }

    pub fn players(&self) -> usize {
        self.players.len()
    }

    /// One player's actions (0 is the first).
    pub fn player(&self, player: usize) -> PlayerActions<'_> {
        PlayerActions { actions: self, player }
    }

    fn state(&self, player: usize, name: &str) -> ActionState {
        match self.players.get(player).and_then(|p| p.get(name)) {
            Some(state) => *state,
            None => {
                if !self.defs.iter().any(|d| d.name == name)
                    && let Ok(mut warned) = self.warned.lock()
                    && warned.insert(name.to_string())
                {
                    warn!("There's no action `{name}` in z3d.toml's [input.actions].");
                }
                ActionState::default()
            }
        }
    }

    pub fn pressed(&self, action: &str) -> bool {
        self.player(0).pressed(action)
    }
    pub fn just_pressed(&self, action: &str) -> bool {
        self.player(0).just_pressed(action)
    }
    pub fn just_released(&self, action: &str) -> bool {
        self.player(0).just_released(action)
    }
    /// Its condition was met this frame (just pressed, or held, tapped or double-tapped).
    pub fn triggered(&self, action: &str) -> bool {
        self.player(0).triggered(action)
    }
    /// A button's or 1D axis's value.
    pub fn value(&self, action: &str) -> f32 {
        self.player(0).value(action)
    }
    /// A 2D action's value.
    pub fn axis(&self, action: &str) -> Vec2 {
        self.player(0).axis(action)
    }
    /// Seconds it's been held.
    pub fn held_for(&self, action: &str) -> f32 {
        self.player(0).held_for(action)
    }

    /// Turns a context's actions on or off.
    pub fn set_context(&mut self, context: &str, on: bool) {
        if on {
            self.contexts_off.remove(context);
        } else {
            self.contexts_off.insert(context.to_string());
        }
    }

    pub fn context_on(&self, context: &str) -> bool {
        !self.contexts_off.contains(context)
    }

    /// The bindings an action has now.
    pub fn bindings(&self, action: &str) -> &[Binding] {
        self.bindings.get(action).map_or(&[], Vec::as_slice)
    }

    /// Gives an action new bindings (saved for the player's next game).
    pub fn set_bindings(&mut self, action: &str, bindings: Vec<Binding>) -> Result<(), String> {
        let def = self.defs.iter().find(|d| d.name == action).ok_or_else(|| format!("there's no action `{action}`"))?;
        check_bindings(&ActionDef { bindings: bindings.clone(), ..def.clone() })?;
        self.bindings.insert(action.to_string(), bindings);
        self.save();
        Ok(())
    }

    /// Replaces one of an action's bindings (`slot` 0 is the first; one past the end adds).
    pub fn rebind(&mut self, action: &str, slot: usize, binding: Binding) -> Result<(), String> {
        let mut bindings = self.bindings(action).to_vec();
        if slot < bindings.len() {
            bindings[slot] = binding;
        } else {
            bindings.push(binding);
        }
        self.set_bindings(action, bindings)
    }

    /// Back to z3d.toml's bindings for one action.
    pub fn reset(&mut self, action: &str) {
        if let Some(defaults) = self.defaults.get(action) {
            self.bindings.insert(action.to_string(), defaults.clone());
            self.save();
        }
    }

    /// Back to z3d.toml's bindings for every action.
    pub fn reset_all(&mut self) {
        self.bindings = self.defaults.clone();
        self.save();
    }

    /// The next key, mouse button, gamepad button or stick the player uses becomes this
    /// binding of the action (for a "press a key" screen); Escape cancels.
    pub fn listen(&mut self, action: &str, slot: usize) {
        self.listening = Some((action.to_string(), slot));
    }

    /// The action and slot waiting for an input, if any.
    pub fn listening(&self) -> Option<(&str, usize)> {
        self.listening.as_ref().map(|(a, s)| (a.as_str(), *s))
    }

    /// Sets an action's value directly, as if its bindings gave it (for agents and tests),
    /// until [`Actions::release`].
    pub fn set(&mut self, player: usize, action: &str, value: Vec2) {
        if let Some(forced) = self.forced.get_mut(player) {
            forced.insert(action.to_string(), value);
        }
    }

    pub fn release(&mut self, player: usize, action: &str) {
        if let Some(forced) = self.forced.get_mut(player) {
            forced.remove(action);
        }
    }

    /// What the player used last.
    pub fn device(&self, player: usize) -> Device {
        self.devices.get(player).copied().unwrap_or_default()
    }

    pub(super) fn set_touch(&mut self, values: HashMap<String, Vec2>) {
        self.touch = values;
    }

    /// Whether an action's bindings were changed from z3d.toml's.
    pub fn is_rebound(&self, action: &str) -> bool {
        self.bindings.get(action) != self.defaults.get(action)
    }

    fn load_saved(&mut self) {
        let Some(path) = &self.save_to else { return };
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(table) = text.parse::<toml::Table>() else {
            warn!("{} isn't valid; the game uses z3d.toml's bindings.", path.display());
            return;
        };
        let Some(saved) = table.get("actions").and_then(|a| a.as_table()) else { return };
        for (name, list) in saved {
            let Some(def) = self.defs.iter().find(|d| &d.name == name) else { continue };
            let Some(list) = list.as_array() else { continue };
            let bindings: Result<Vec<Binding>, String> = list.iter().map(Binding::from_toml).collect();
            match bindings {
                Ok(bindings) if check_bindings(&ActionDef { bindings: bindings.clone(), ..def.clone() }).is_ok() => {
                    self.bindings.insert(name.clone(), bindings);
                }
                _ => warn!("Saved bindings for `{name}` aren't usable; it has z3d.toml's."),
            }
        }
    }

    fn save(&self) {
        let Some(path) = &self.save_to else { return };
        let mut actions = toml::Table::new();
        let changed: BTreeMap<&String, &Vec<Binding>> = self.bindings.iter().filter(|(name, b)| self.defaults.get(*name) != Some(*b)).collect();
        for (name, bindings) in changed {
            actions.insert(name.clone(), toml::Value::Array(bindings.iter().map(Binding::to_toml).collect()));
        }
        let mut table = toml::Table::new();
        table.insert("actions".into(), toml::Value::Table(actions));
        let text = format!("# The player's own bindings (z3d.toml has the game's). Delete this file to undo them.\n{table}");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(path, text) {
            warn!("Couldn't save the player's bindings to {}: {e}", path.display());
        }
    }

    /// The prompt for an action, for the device the player used last: `Space`, `A`, `Cross`,
    /// `RT`, `Mouse Left`, ...
    pub fn prompt(&self, action: &str, player: usize, gamepads: &Query<&GamepadDetails>) -> String {
        let details = match self.device(player) {
            Device::Gamepad(entity) => gamepads.get(entity).ok(),
            Device::KeyboardMouse | Device::Touch => None,
        };
        self.prompt_for(action, player, details)
    }

    /// [`Actions::prompt`], given the player's gamepad's details (if they used one last).
    pub fn prompt_for(&self, action: &str, player: usize, gamepad: Option<&GamepadDetails>) -> String {
        if self.device(player) == Device::Touch {
            // The on-screen controls show themselves.
            return String::new();
        }
        let on_gamepad = matches!(self.device(player), Device::Gamepad(_));
        let bindings = self.bindings(action);
        let binding = bindings.iter().find(|b| b.is_gamepad() == on_gamepad).or_else(|| bindings.first());
        binding.map(|b| super::prompts::prompt(b, gamepad)).unwrap_or_default()
    }

    /// The player a gamepad belongs to (with one player, every gamepad is theirs).
    pub fn gamepad_player(&self, gamepad: Entity) -> Option<usize> {
        if self.players.len() <= 1 {
            return Some(0);
        }
        self.pad_order.iter().position(|e| *e == gamepad).filter(|p| *p < self.players.len())
    }

    /// Contexts that are off.
    pub fn contexts_off(&self) -> impl Iterator<Item = &str> {
        self.contexts_off.iter().map(String::as_str)
    }
}

/// One player's actions.
pub struct PlayerActions<'a> {
    actions: &'a Actions,
    player: usize,
}

impl PlayerActions<'_> {
    pub fn pressed(&self, action: &str) -> bool {
        self.actions.state(self.player, action).pressed
    }
    pub fn just_pressed(&self, action: &str) -> bool {
        self.actions.state(self.player, action).just_pressed
    }
    pub fn just_released(&self, action: &str) -> bool {
        self.actions.state(self.player, action).just_released
    }
    pub fn triggered(&self, action: &str) -> bool {
        self.actions.state(self.player, action).triggered
    }
    pub fn value(&self, action: &str) -> f32 {
        self.actions.state(self.player, action).value.x
    }
    pub fn axis(&self, action: &str) -> Vec2 {
        self.actions.state(self.player, action).value
    }
    pub fn held_for(&self, action: &str) -> f32 {
        self.actions.state(self.player, action).held
    }
    pub fn state(&self, action: &str) -> ActionState {
        self.actions.state(self.player, action)
    }
}

pub(super) struct ActionsPlugin {
    pub config: InputConfig,
    pub save_to: Option<PathBuf>,
}

impl Plugin for ActionsPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Actions::new(&self.config, self.save_to.clone()))
            .add_plugins(super::touch::TouchPlugin)
            .add_systems(PreUpdate, (note_connections, listen_for_binding, super::touch::read_touches, update_actions).chain().after(InputSystems));
    }
}

/// What the devices give this frame.
struct Inputs<'a> {
    keys: &'a ButtonInput<KeyCode>,
    mouse: &'a ButtonInput<MouseButton>,
    motion: Vec2,
    wheel: Vec2,
}

impl Inputs<'_> {
    /// A binding's value (x only for 1D ones), and whether it came from a gamepad.
    fn read(&self, binding: &Binding, pads: &[&Gamepad]) -> Vec2 {
        let button = |pressed: bool| if pressed { Vec2::X } else { Vec2::ZERO };
        match binding {
            Binding::Key(key) => button(self.keys.pressed(*key)),
            Binding::Mouse(b) => button(self.mouse.pressed(*b)),
            Binding::MouseMotion => self.motion,
            Binding::MouseWheel => self.wheel,
            Binding::Gamepad(b) => Vec2::X * pads.iter().map(|p| p.get(*b).unwrap_or(0.0)).fold(0.0, f32::max),
            Binding::GamepadAxis(axis) => Vec2::X * strongest(pads.iter().map(|p| p.get(*axis).unwrap_or(0.0))),
            Binding::Stick(stick) => pads
                .iter()
                .map(|p| match stick {
                    Stick::Left => p.left_stick(),
                    Stick::Right => p.right_stick(),
                    Stick::DPad => p.dpad(),
                })
                .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
                .unwrap_or(Vec2::ZERO),
            Binding::Directions { up, down, left, right } => {
                let x = self.read(right, pads).x - self.read(left, pads).x;
                let y = self.read(up, pads).x - self.read(down, pads).x;
                Vec2::new(x, y).clamp_length_max(1.0)
            }
            Binding::Pair { negative, positive } => Vec2::X * (self.read(positive, pads).x - self.read(negative, pads).x),
        }
    }
}

fn strongest(values: impl Iterator<Item = f32>) -> f32 {
    values.fold(0.0, |best, v| if v.abs() > best.abs() { v } else { best })
}

/// Keeps the order gamepads were connected in.
fn note_connections(mut actions: ResMut<Actions>, mut connections: MessageReader<GamepadConnectionEvent>) {
    for event in connections.read() {
        actions.pad_order.retain(|e| *e != event.gamepad);
        if matches!(event.connection, GamepadConnection::Connected { .. }) {
            actions.pad_order.push(event.gamepad);
        }
    }
}

/// Which gamepads each player has: with one player, all of them; with more, one each in the
/// order they were connected.
fn gamepads_by_player<'a>(gamepads: &'a Query<(Entity, &Gamepad)>, order: &[Entity], players: usize) -> Vec<Vec<(Entity, &'a Gamepad)>> {
    let mut all: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
    all.sort_by_key(|(entity, _)| order.iter().position(|e| e == entity).unwrap_or(usize::MAX));
    if players <= 1 {
        return vec![all];
    }
    let mut by_player = vec![Vec::new(); players];
    for (i, pad) in all.into_iter().enumerate() {
        if i < players {
            by_player[i].push(pad);
        }
    }
    by_player
}

#[allow(clippy::too_many_arguments)]
fn update_actions(
    mut actions: ResMut<Actions>,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    gamepads: Query<(Entity, &Gamepad)>,
) {
    let wheel = match scroll.unit {
        MouseScrollUnit::Line => scroll.delta,
        // Pixels: about 20 to a line.
        MouseScrollUnit::Pixel => scroll.delta / 20.0,
    };
    let inputs = Inputs { keys: &keys, mouse: &mouse, motion: Vec2::new(motion.delta.x, -motion.delta.y), wheel };
    let dt = time.delta_secs();
    let now = time.elapsed_secs();
    let players = actions.players.len();
    let by_player = gamepads_by_player(&gamepads, &actions.pad_order, players);
    let actions = &mut *actions;
    for player in 0..players {
        let pads: Vec<&Gamepad> = by_player.get(player).map(|p| p.iter().map(|(_, g)| *g).collect()).unwrap_or_default();
        // Raw values first (chords need every action's).
        let mut raw: HashMap<&str, Vec2> = HashMap::new();
        for def in &actions.defs {
            let mut bounded = Vec2::ZERO;
            let mut unbounded = Vec2::ZERO;
            let mut keyboard = false;
            let mut gamepad = false;
            for binding in actions.bindings.get(&def.name).into_iter().flatten() {
                let keyboard_mouse = player == 0 && !binding.is_gamepad();
                if !keyboard_mouse && !binding.is_gamepad() {
                    continue;
                }
                let v = inputs.read(binding, &pads);
                if v == Vec2::ZERO {
                    continue;
                }
                if binding.is_gamepad() {
                    gamepad = true;
                } else {
                    keyboard = true;
                }
                if binding.is_unbounded() {
                    unbounded += v;
                } else if v.length_squared() > bounded.length_squared() {
                    // Keys and sticks at once: the stronger, not the sum.
                    bounded = v;
                }
            }
            if player == 0
                && let Some(touch) = actions.touch.get(&def.name)
                && *touch != Vec2::ZERO
            {
                if touch.length_squared() > bounded.length_squared() {
                    bounded = *touch;
                }
                actions.devices[player] = Device::Touch;
            }
            if keyboard {
                actions.devices[player] = Device::KeyboardMouse;
            } else if gamepad
                && let Some((entity, _)) = by_player.get(player).and_then(|p| p.iter().find(|(_, g)| g.digital().get_pressed().next().is_some() || g.left_stick() != Vec2::ZERO || g.right_stick() != Vec2::ZERO))
            {
                actions.devices[player] = Device::Gamepad(*entity);
            }
            let mut value = bounded + unbounded;
            if value.length() < def.deadzone {
                value = Vec2::ZERO;
            }
            value *= def.sensitivity;
            if def.invert_x {
                value.x = -value.x;
            }
            if def.invert_y {
                value.y = -value.y;
            }
            if def.kind != ActionKind::Axis2d {
                // The wheel's up and down, for a 1D action or a button.
                value = Vec2::new(if value.x == 0.0 { value.y } else { value.x }, 0.0);
            }
            if let Some(forced) = actions.forced[player].get(&def.name) {
                value = *forced;
            }
            if def.context.as_ref().is_some_and(|c| actions.contexts_off.contains(c)) {
                value = Vec2::ZERO;
            }
            raw.insert(def.name.as_str(), value);
        }
        let states = &mut actions.players[player];
        for def in &actions.defs {
            let mut value = raw[def.name.as_str()];
            if let Some(chord) = &def.chord
                && raw.get(chord.as_str()).is_none_or(|v| v.length() < 0.5)
            {
                value = Vec2::ZERO;
            }
            let threshold = if def.kind == ActionKind::Button { 0.5 } else { 0.1 };
            let pressed = value.length() >= threshold;
            let state = states.entry(def.name.clone()).or_default();
            let was = state.pressed;
            let held_before = state.held;
            state.value = value;
            state.pressed = pressed;
            state.just_pressed = pressed && !was;
            state.just_released = !pressed && was;
            state.held = if pressed { state.held + dt } else { 0.0 };
            state.triggered = match (def.hold, def.tap, def.double_tap) {
                (Some(hold), _, _) => {
                    let fire = pressed && !state.hold_done && state.held >= hold;
                    state.hold_done = pressed && (state.hold_done || fire);
                    fire
                }
                (_, Some(tap), _) => state.just_released && held_before < tap,
                (_, _, Some(window)) => {
                    let fire = state.just_pressed && state.last_press.is_some_and(|t| now - t <= window);
                    if state.just_pressed {
                        // A double tap's second press doesn't start another.
                        state.last_press = if fire { None } else { Some(now) };
                    }
                    fire
                }
                _ => state.just_pressed,
            };
        }
    }
}

/// While a rebinding waits for an input: the first key, mouse button, gamepad button or stick
/// pushed becomes the binding.
fn listen_for_binding(mut actions: ResMut<Actions>, keys: Res<ButtonInput<KeyCode>>, mouse: Res<ButtonInput<MouseButton>>, gamepads: Query<&Gamepad>) {
    let Some((action, slot)) = actions.listening.clone() else { return };
    if keys.just_pressed(KeyCode::Escape) {
        actions.listening = None;
        return;
    }
    let kind = actions.defs.iter().find(|d| d.name == action).map(|d| d.kind);
    let mut found = keys.get_just_pressed().next().map(|k| Binding::Key(*k)).or_else(|| mouse.get_just_pressed().next().map(|b| Binding::Mouse(*b)));
    for pad in &gamepads {
        if found.is_some() {
            break;
        }
        found = pad.digital().get_just_pressed().next().map(|b| Binding::Gamepad(*b));
        if found.is_none() && kind == Some(ActionKind::Axis2d) {
            if pad.left_stick().length() > 0.7 {
                found = Some(Binding::Stick(Stick::Left));
            } else if pad.right_stick().length() > 0.7 {
                found = Some(Binding::Stick(Stick::Right));
            }
        }
        // Analog triggers count when pushed most of the way.
        for trigger in [GamepadButton::LeftTrigger2, GamepadButton::RightTrigger2] {
            if found.is_none() && pad.get(trigger).unwrap_or(0.0) > 0.7 {
                found = Some(Binding::Gamepad(trigger));
            }
        }
    }
    if let Some(binding) = found {
        actions.listening = None;
        if let Err(e) = actions.rebind(&action, slot, binding) {
            warn!("Couldn't rebind `{action}`: {e}");
        }
    }
}

impl std::fmt::Debug for Actions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Actions").field("actions", &self.defs.len()).field("players", &self.players.len()).finish()
    }
}
