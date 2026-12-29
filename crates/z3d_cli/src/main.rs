//! `z3d`: the command developers and agents use to create, run, check and export Z3D games.

mod agent;
mod android;
mod animate;
mod build_folder;
mod bundle;
mod cache;
mod docs;
mod doctor;
mod download;
mod engine;
mod model;
mod export;
mod game_upgrade;
mod fbx;
mod host;
mod input;
mod looks;
mod new;
mod packs;
mod physics;
mod release;
mod release_build;
mod run;
mod rust;
mod reflection;
mod settings;
mod simulator;
mod skill_repo;
mod skills;
mod terrain;
mod threejs;
mod web;
mod zetta;
mod providers;
#[cfg(test)]
mod skills_check;
mod toolchain;
mod toolchain_cmd;
mod linux;
mod windows;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

use engine::{Engine, Project};

#[derive(Parser)]
#[command(
    name = "z3d",
    version,
    about = "Create, run and export Z3D games, and three.js web games.",
    after_help = "In a three.js game (z3d.toml: engine = \"threejs\") these work: new, run, check, build --target web, shot, query, describe, set --live, pause, step, resume, press, click, nav, playtest, profile, stop, call, skills, and terrain new, generate, import, export, info and map. The others are Z3D's engine's and say so."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// The engine a new web game is made with.
#[derive(clap::ValueEnum, Clone, Copy, PartialEq, Eq, Debug)]
enum WebEngine {
    /// three.js, in TypeScript: web only.
    Threejs,
    /// Z3D's own engine, exported to the web (and to computers and phones).
    Z3d,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new game project in a new folder, linked to the engine.
    New {
        /// Folder to create. The game is named after it, for example `my-game`.
        path: PathBuf,
        /// The physics engine. 3D games: `jolt` (the default) or `physx` (NVIDIA's, with GPU
        /// features on NVIDIA graphics cards only). 2D games (the pixel and hd2d looks):
        /// `rapier`. Or `none`. Changeable later in z3d.toml's [physics].
        #[arg(long, value_enum)]
        physics: Option<physics::Choice>,
        /// How the game looks: `pixel` (pixel art), `hd2d` (crisp 2D), `toon` (cel-shaded 3D
        /// with outlines) or `realistic` (the default). Changeable later in z3d.toml's [render].
        #[arg(long, default_value = "realistic", value_parser = ["pixel", "hd2d", "toon", "realistic"])]
        look: String,
        /// Raytraced lighting, on GPUs that can: writes `raytracing = true` in z3d.toml's
        /// [render] (with any look; the realistic look draws it) and lights the starter scene
        /// with a sun.
        #[arg(long)]
        raytracing: bool,
        /// The platform the game is made for first. `web` needs --engine: ask the person which
        /// they want. Leave it out for a Z3D game (computers and phones, and the web by export).
        #[arg(long, value_enum)]
        target: Option<Target>,
        /// With --target web, the engine: `threejs` (a TypeScript three.js game: a small
        /// download that starts at once, web only; moving it to computers or phones later
        /// means rebuilding it) or `z3d` (a Z3D game exported to the web: a bigger download,
        /// and the same game also builds for computers and phones). The person decides.
        #[arg(long, value_enum, requires = "target")]
        engine: Option<WebEngine>,
        /// Packs to add to the new game (repeat it for more): `--pack elements`. `z3d packs` lists
        /// them; each adds to the game's size, so it's the person's choice.
        #[arg(long = "pack", value_name = "NAME")]
        packs: Vec<String>,
    },
    /// Build the game in the current folder with the engine's Rust version, then start it. A
    /// three.js game opens in a browser window instead (its Vite server and Chromium).
    ///
    /// Compiler errors are listed with their file, line and fix suggestions. z3d exits
    /// with the game's own exit code, or 1 if the build failed.
    Run {
        /// Build with full optimisation, as for a release.
        #[arg(long)]
        release: bool,
        /// Where to run: this computer (the default), `ios` for the iOS Simulator, or
        /// `android` for an Android phone or the emulator.
        #[arg(long, value_enum)]
        target: Option<Target>,
        /// For --target ios: the Simulator device, by name (such as "iPad Air 11-inch (M4)")
        /// or UDID; defaults to a running one, otherwise the newest iPhone. For --target
        /// android: `phone` or `emulator` (remembered for next time), or a device's serial.
        #[arg(long, value_name = "NAME")]
        device: Option<String>,
        /// Print z3d's events (build result, game started, game exited) as JSON lines on
        /// stdout, for agents and tools. The game's own output goes to stderr.
        #[arg(long)]
        json: bool,
        /// Run without a window (on this computer only): for agents and tests, which look
        /// into the game with z3d's other commands.
        #[arg(long)]
        headless: bool,
        /// Arguments passed to the game, after `--`.
        #[arg(last = true)]
        game_args: Vec<String>,
    },
    /// Send one request to the running game: Bevy's remote protocol (such as `world.query`
    /// or `registry.schema`) or z3d's own `z3d.*` methods. Prints the result as JSON.
    Call {
        /// The method, such as `world.list_components`.
        method: String,
        /// The request's params, as JSON.
        params: Option<String>,
        /// Print the result as one JSON line on stdout (an event like z3d's others).
        #[arg(long)]
        json: bool,
    },
    /// Describe one entity of the running game: its components (written as in a scene
    /// file), where it's written, its tags, prefab, parent and children.
    ///
    /// Addresses: `scenes/main.bsn#Enemies/Boss` (a scene file and the path of names in it;
    /// an entity without a name is named by its position, from 0), `Enemies/Boss` when only
    /// one scene has that path, `name:Boss`, or `entity:12v1`.
    Describe {
        address: String,
        /// Also show what Bevy works out by itself (such as `GlobalTransform` and
        /// `ViewVisibility`), and the name, parent and children as components.
        #[arg(long)]
        all: bool,
        /// Print one JSON object on stdout, with each component also as structured data.
        #[arg(long)]
        json: bool,
    },
    /// Find the running game's entities that match a query, and print their addresses.
    ///
    /// Queries: `Spin` (has the component), `Health.current < 20` (== != < <= > >=),
    /// `Visibility::Hidden` (an enum component's variant), `tag:enemy`, `prefab:enemy`,
    /// `name:Boss*` (`*` matches anything), `in:Enemies` (under that entity), combined with
    /// `&&`, `||`, `!` and parentheses. An empty query matches every entity of the game's own.
    Query {
        /// The query, such as "tag:enemy && Health.current < 20".
        #[arg(default_value = "")]
        query: String,
        /// Also print this value for each entity, such as `Health.current` or `Transform`.
        /// Can be given several times.
        #[arg(long, value_name = "COMPONENT.FIELD")]
        show: Vec<String>,
        /// Look at every entity, including Bevy's own (windows, observers and the like).
        #[arg(long)]
        all: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Change an entity in its scene file: a field (`z3d set Cube Spin.speed 2.0`) or a whole
    /// component (`z3d set Cube "Transform::from_xyz(0.0, 2.0, 0.0)"`), added if it isn't there.
    ///
    /// The change goes into the file the entity is written in, edited in place, and the
    /// running game reloads it. If the game can't load the result, the file is put back and
    /// the error shown. A prefab's own parts are written in the prefab, so changing them
    /// changes every entity using it. Undo with `z3d undo`.
    Set {
        address: String,
        /// `Component.field` (with a value after it), or a whole component in BSN.
        target: String,
        /// The field's new value, in BSN: `2.0`, `"text"`, `Vec3 { x: 1.0, y: 0.0, z: 0.0 }`.
        value: Option<String>,
        /// Only show what would change.
        #[arg(long)]
        dry_run: bool,
        /// Change only the running game, not the scene file: for trying things out. Drop live
        /// changes with `z3d reload`; keep one by running the same command without --live.
        #[arg(long, conflicts_with = "dry_run")]
        live: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Take a picture of the running game: what its cameras see, saved as a PNG. Works with
    /// or without a window. Prints the file's path, and measures the picture: colour
    /// variety, the share in its main colour, edges and contrast (low numbers point at flat,
    /// empty or murky scenes; with --json, under `measures`).
    Shot {
        /// Where to save it (default: .z3d/shots/ in the game's folder).
        #[arg(long, short)]
        out: Option<std::path::PathBuf>,
        /// Only this camera (an address), instead of every active camera. A camera that's
        /// switched off is switched on for the picture.
        #[arg(long)]
        camera: Option<String>,
        /// Take it from this point, x,y,z (with --at, what to look at): the camera (--camera,
        /// or the game's) is moved there for the picture and put back after.
        #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
        from: Option<[f32; 3]>,
        /// What to look at from --from, x,y,z (default: 0,0,0).
        #[arg(long, value_parser = parse_point, allow_hyphen_values = true, requires = "from")]
        at: Option<[f32; 3]>,
        /// The picture's size, such as 1920x1080 (default: the window's).
        #[arg(long, value_parser = parse_size)]
        size: Option<(u32, u32)>,
        /// Draw every physics collider's outline in the picture (dynamic bodies green,
        /// kinematic yellow, static blue, sensors pink).
        #[arg(long)]
        colliders: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Look into the running game's physics and push it, the same whichever physics engine
    /// it uses. Without a subcommand: the engine, gravity, and how many bodies, colliders
    /// and touching pairs there are.
    ///
    /// Places are written x,y,z (or x,y in 2D), or as an entity's address, meaning where it
    /// is. Shapes are written as in scene files: "Sphere { radius: 0.5 }".
    Physics {
        #[command(subcommand)]
        action: Option<PhysicsCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The game's looks: the built-in ones (pixel, hd2d, toon, realistic) and its
    /// own, as files in assets/looks/ with their image effects and surface shaders. Make one,
    /// see its settings, switch the running game to it, and save changes made while it runs.
    Look {
        #[command(subcommand)]
        action: Option<LookCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The running game's look and render quality: its look, this platform's budget, the level
    /// it runs at, and every render setting with where its value came from (the look, the
    /// level, z3d.toml, or a change made while running). Change settings while it runs to try
    /// them; keep them by writing them in z3d.toml's [render].
    Render {
        #[command(subcommand)]
        action: Option<RenderCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Save the running game in a slot (as the game's own saving does): its saved entities
    /// and data, in a readable file in the project's .z3d/data/saves.
    Save {
        #[arg(default_value = "quick")]
        slot: String,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Load a slot's save into the running game. Lists what it skipped (things the game no
    /// longer has).
    Load {
        #[arg(default_value = "quick")]
        slot: String,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// The running game's save slots (label, when, playtime, game version); show one's file
    /// or delete it.
    Saves {
        #[command(subcommand)]
        action: Option<SavesCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The running game's fonts and text: the fonts z3d.toml's [text] names, and for each text
    /// (or the one given), the fonts that drew it and the characters no font had.
    Text {
        /// One text's address; every text without it.
        entity: Option<String>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// The running game's navigation: its meshes (tiles, polygons, areas), every agent's state
    /// and path; send an agent somewhere (`z3d nav go Guard Door`), find a path between two
    /// places (`z3d nav path Guard 4,0,2`), draw the mesh over the game (`z3d nav draw`).
    Nav {
        #[command(subcommand)]
        action: Option<NavCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The game's cloth: start a cloth file (`z3d cloth new cape`); give a character's model a
    /// cape (`z3d cloth cape --character hero`); in the running game, every cloth (how
    /// stretched it is, whether it has settled, vertices inside its body), the wind
    /// (`z3d cloth wind --speed 6`), cloth drawn as the simulation sees it (`z3d cloth draw`),
    /// and the shapes fitted to a cloth's wearer (`z3d cloth colliders Hero`).
    Cloth {
        #[command(subcommand)]
        action: Option<ClothCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The game's terrain: make one (`z3d terrain new hills`), generate it from its recipe
    /// (`z3d terrain generate`), see it from above (`z3d terrain map height`), and sculpt and
    /// paint it in the running game (`z3d terrain raise 10,20 --size 30`, `z3d terrain paint
    /// 0,0 --texture 2`), then `z3d terrain save`. With no command: the running game's terrain.
    Terrain {
        #[command(subcommand)]
        action: Option<TerrainCommand>,
        /// Which terrain: its name in assets/terrain/ (public/terrain/ in a three.js game), or a
        /// path in assets/ with a slash (default: the only one, or the first in the running game).
        #[arg(long, global = true)]
        terrain: Option<String>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The running game's 2D lighting: lit cameras, lights, shadow shapes and the budget; how
    /// lit a point is (`z3d light at Guard`, `z3d light at 40,-20`); the light map alone in
    /// pictures (`z3d light map`).
    Light {
        #[command(subcommand)]
        action: Option<LightCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The running game's particle effects: particles alive, CPU or GPU, the budget; play,
    /// stop, burst (`z3d fx burst Sparks 50`) and restart them. `z3d fx copy fire` writes a
    /// starter effect into the game as a file to change.
    Fx {
        #[command(subcommand)]
        action: Option<FxCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The running game's animation: each animator's states, clips, params and events, its
    /// tweens and IK; set params (`z3d anim set Hero speed 3`), trigger (`z3d anim trigger
    /// Hero jump`) or go to a state (`z3d anim go Hero run`).
    Anim {
        #[command(subcommand)]
        action: Option<AnimCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Make animations for any character: poses, walks, attacks, imported motion made to fit,
    /// feet that stay put; and find and fix skin weights that stretch or tear (`z3d animate
    /// weights`). Agents use the commands (`z3d animate new hero --model models/hero.glb`,
    /// then `do`, `look` and `check`); people use the window (`z3d animate open`). Both work
    /// on the same file, and the game gets a GLB. For the animation in a running game, see
    /// `z3d anim`.
    Animate {
        #[command(subcommand)]
        action: animate::AnimateCommand,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The running game's sound: its buses (volumes, mute, ducking, effects) and the sounds
    /// playing, and playing, stopping and mixing them while it runs (`z3d audio play
    /// audio/jump.wav`, `z3d audio volume music 0.5`).
    Audio {
        #[command(subcommand)]
        action: Option<AudioCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// The running game's input: its players, the gamepads connected (what they are, whose
    /// they are), and its actions with their bindings and each player's state. Drive actions
    /// (`z3d input set move 0,1`), rebind them, turn contexts on and off, and use z3d's virtual
    /// gamepad to test gamepad bindings without one (`z3d press gamepad:South`,
    /// `z3d input stick left 0,1`).
    Input {
        #[command(subcommand)]
        action: Option<InputCommand>,
        /// Print one JSON object on stdout.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Pause the running game's time. While paused, time moves only with `z3d step`, in
    /// steps of exactly 1/60 s, so the same inputs and steps always give the same result.
    /// The game is still drawn, so `z3d shot` works.
    Pause {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Run the paused game for a number of steps (1/60 s each), then pause again. Waits
    /// until they've run.
    Step {
        /// How many steps.
        #[arg(default_value_t = 1)]
        steps: u64,
        /// Run this many seconds of game time instead (rounded to whole steps).
        #[arg(long, conflicts_with = "steps")]
        seconds: Option<f64>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Let the game's time run normally again.
    Resume {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Press a key, mouse button, gamepad button or action in the running game, as a player
    /// would: Space, A, 7, Up, Enter, Escape, Shift, F1, mouse:left, gamepad:South (on z3d's
    /// virtual gamepad, connected for it), or an action's name from z3d.toml (jump). It's
    /// released after one step (while paused) or frame, or after --hold.
    Press {
        input: String,
        /// Hold it for this many steps (while paused) or frames.
        #[arg(long)]
        hold: Option<u64>,
        /// Release it instead (after pressing with a long --hold).
        #[arg(long, conflicts_with = "hold")]
        release: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Click a UI button of the running game, as a player would, by its address (or the address
    /// of something inside it, such as its text): a `Button` gets its `Activate`, a node with an
    /// `Interaction` reads `Interaction::Pressed` for a frame. Works without a window.
    Click {
        /// The button's address, such as `Menu/Start`.
        address: String,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Run a playtest: a TOML file of steps (wait, press, expect a query, take a shot, ...)
    /// run on the game with its clock paused, so it gives the same result every time. Exits
    /// with 1 if a step fails. Afterwards the clock runs again, and the game plays on from where
    /// the playtest left it, unless --paused.
    ///
    /// Each step is a `[[steps]]` table with one of:
    /// - time: `wait = 30` (steps of 1/60 s), `seconds = 0.5`;
    /// - input: `press = "Space"` (a key, `mouse:left`, `gamepad:South` or an action; with
    ///   `hold = 10`, and for actions `value = [0, 1]` and `player = 2`), `release = "Space"`,
    ///   `stick = "left"` with `value = [0, 1]` (z3d's virtual gamepad), `click = "Menu/Start"`
    ///   (a UI button);
    /// - checks: `expect = "<query>"` (with `count = n`; `message` says what it means),
    ///   `expect_none = "<query>"`, `expect_sound = "audio/jump.wav"` (played since the last
    ///   check);
    /// - changes: `set = { address = "Cube", target = "Spin.speed", value = "2.0" }`,
    ///   `save = "1"`, `load = "1"`, `shot = "file.png"`;
    /// - physics: `push = { address = "Ball", impulse = "0,5,0" }`, `gravity = "0,-20,0"`,
    ///   `expect_touching = ["Ball", "Floor"]`, `expect_not_touching = [...]`;
    /// - animation: `anim = { address = "Hero", set = { speed = 3.0 } }` (or `trigger`, or
    ///   `state`), `expect_state = { address = "Hero", state = "run" }`;
    /// - particles: `expect_particles = { address = "Fire", min = 10, max = 500 }`;
    /// - navigation: `nav = { address = "Guard", to = "Door" }`, `expect_arrived = "Guard"`,
    ///   `expect_reachable = { from = "Guard", to = "Door", reachable = true }`;
    /// - cloth: `wind = { speed = 6.0, direction = [1, 0, 0] }`, `cloth = { address = "Hero",
    ///   reset = true }` (or `hold = true`), `expect_cloth = { address = "Hero", settled = true,
    ///   max_stretch = 0.1, inside_body = 0 }` (or `moving = true`);
    /// - 2D lighting: `expect_light = { at = "Thief", max = 0.2 }`.
    ///
    /// Top level: `description`, `seed` (random numbers, default 0).
    #[command(verbatim_doc_comment)]
    Playtest {
        /// The playtest file, such as playtests/jump.toml.
        file: std::path::PathBuf,
        /// Run it twice, each time in a freshly started game, and check both runs end with
        /// the same values everywhere (the game is deterministic). Exits with 1 if not.
        #[arg(long)]
        twice: bool,
        /// Leave the game paused where the playtest ended, to look at it (`z3d shot`, `z3d
        /// query`, `z3d light at`, ...); `z3d resume` lets it run on.
        #[arg(long)]
        paused: bool,
        /// Run it in the game built the way exports are: only the Bevy types the game uses
        /// registered for reflection (z3d.toml's `[export]`). Proves the exported game works;
        /// the first such run builds the engine again.
        #[arg(long)]
        exported: bool,
        /// Print each step's result as a JSON line on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Measure how long the running game's frames take: the update on the CPU (physics part of
    /// it), the render thread's work and its wait for the window, and whole frames (average,
    /// 50th/95th/99th percentile, worst); the entity count; what limits the frame rate; and
    /// each render pass's GPU time where the GPU reports it (Vulkan, DirectX 12).
    Profile {
        /// How long to measure.
        #[arg(long, default_value_t = 5.0)]
        seconds: f64,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Check the game is in working order: z3d.toml is valid, the code builds, every scene
    /// file loads (with only components, fields and values the game has), and every asset
    /// file the scenes name exists. For a three.js game: z3d.toml, the TypeScript, and the game
    /// starting and playing 30 steps in a browser without errors. Exits with 1 if anything is wrong.
    Check {
        /// Print the result as JSON on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Stop the running game (one started by `z3d run`, or in the background by z3d's other
    /// commands).
    Stop {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Reload scenes from their files (all of them, or one), dropping changes made with
    /// `z3d set --live`.
    /// Play a scene in place of the start scene in the running game, such as a system's sandbox
    /// scene (`z3d open scenes/systems/telekinesis.bsn`); with no scene, back to the start scene.
    /// Restarting the game also goes back.
    Open {
        /// The scene file, from assets/.
        scene: Option<String>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    Reload {
        /// The scene, such as `scenes/main.bsn`.
        scene: Option<String>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Remove a component from an entity (`z3d remove Cube Spin`), or the entity itself
    /// (`z3d remove Cube`), in its scene file. Undo with `z3d undo`.
    Remove {
        address: String,
        /// The component to remove; leave out to remove the entity and its children.
        component: Option<String>,
        /// Only show what would change.
        #[arg(long)]
        dry_run: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Add a child entity, written in BSN, under an entity in its scene file:
    /// `z3d spawn Level "#Coin Transform::from_xyz(1.0, 0.5, 0.0) Tags([\"pickup\"])"`.
    Spawn {
        /// The parent's address.
        parent: String,
        /// The new entity, in BSN.
        entity: String,
        /// Only show what would change.
        #[arg(long)]
        dry_run: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Undo the last change made with `z3d set`, `remove` or `spawn`.
    Undo {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Redo the last change undone with `z3d undo`.
    Redo {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// The engine's own documentation, read from its source: `z3d docs` lists the topics,
    /// `z3d docs light2d` one topic's types and functions, `z3d docs light2d Light2d` (or
    /// `z3d docs Light2d`) one item in full, with its fields and methods.
    Docs {
        /// A topic, such as `physics` (or an item's name, looked up in every topic).
        topic: Option<String>,
        /// One item of the topic, such as `Light2d`.
        item: Option<String>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// The instructions z3d gives coding agents in this game: AGENTS.md's z3d part, z3d's own
    /// skill per area (in .agents/skills and .claude/skills) and whether they match this z3d,
    /// and the skills added from the Zetta skills repository. `z3d skills update` brings them
    /// up to date; `z3d skills search` and `z3d skills add` get more from the repository.
    Skills {
        #[command(subcommand)]
        action: Option<SkillsAction>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// What's in a glTF model (.glb or .gltf) or an FBX, without running the game: its scenes
    /// (the `#Scene0` part of its asset path), animation clips and their lengths, meshes,
    /// skeletons, and its size.
    Model {
        /// The model file, such as assets/models/fox.glb (or an .fbx).
        file: PathBuf,
        /// With an FBX: also write it as a GLB here, with its textures, skeleton and animations
        /// inside (an FBX of animations alone gives a file of clips an .anim.toml can use).
        #[arg(long, value_name = "FILE")]
        glb: Option<PathBuf>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// List the component types the running game knows, with their fields: what scene
    /// files and queries can use.
    Types {
        /// Only types whose full name contains this, such as `light` or `my_game`.
        filter: Option<String>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Export the game in the current folder for a platform.
    ///
    /// Builds an optimised release into the game's dist/ folder. For macOS, --chip chooses
    /// Apple Silicon, Intel or both (one app each); in a terminal z3d asks if it's left out.
    /// For iOS, one app runs on iPhone and iPad; --simulator builds it for the iOS Simulator.
    /// For the web, the game as WebAssembly drawn with WebGPU, in dist/web.
    ///
    /// The size optimisations come from the game's [profile.release] in Cargo.toml. Each
    /// flag below overrides one of them for this build only.
    ///
    /// A three.js game builds for the web only (`--target web`: Vite's production build in
    /// dist/web, without z3d's development bridge); the other flags don't apply to it.
    Build {
        /// Platform to export for.
        #[arg(long, value_enum)]
        target: Target,
        /// For macOS: which Macs to build for.
        #[arg(long, value_enum)]
        chip: Option<export::macos::Chip>,
        /// For iOS: build for the iOS Simulator instead of real iPhones and iPads.
        #[arg(long)]
        simulator: bool,
        /// For Windows and Linux: which processors to build for. Defaults to x64.
        #[arg(long, value_enum)]
        arch: Option<export::ArchChoice>,
        /// Remove debug symbols (much smaller; crash reports show addresses, not names).
        #[arg(long, value_enum)]
        strip: Option<export::OnOff>,
        /// Optimise the whole game as one piece (smaller, faster game; slower build).
        #[arg(long, value_enum)]
        lto: Option<export::Lto>,
        /// Units each library is split into while building: 1 gives the smallest, fastest
        /// game and the slowest build; 16 is Cargo's default.
        #[arg(long, value_name = "N")]
        codegen_units: Option<u32>,
        /// What a fatal error does: abort (smaller game) or unwind (Rust's default).
        #[arg(long, value_enum)]
        panic: Option<export::Panic>,
        /// Print z3d's events (build result, export finished) as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Report what this machine is ready for, with the exact fix for anything missing.
    ///
    /// Checks the engine, Rust, the game in the current folder (if any) and each export
    /// target. It only looks: nothing is installed or changed. Exits with 1 if the engine
    /// or Rust isn't ready, or if --target names a target that isn't ready.
    Doctor {
        /// Check only this export target.
        #[arg(long, value_enum)]
        target: Option<Target>,
        /// Print the report as one JSON object on stdout, for agents and tools.
        #[arg(long)]
        json: bool,
    },
    /// Install build tools ahead of the first build: this computer's, or a platform's.
    ///
    /// Without a platform, sets up z3d's own Rust and what every build on this computer
    /// needs (Apple's command-line tools on a Mac; Microsoft's libraries on Windows; Zig
    /// and Linux's libraries on Linux). With one, that platform's tools. Builds install
    /// what they need the first time anyway; this does it now. Android shows Google's
    /// terms for the SDK, and Windows Microsoft's license for its libraries, to accept.
    Setup {
        /// Platform to set up; leave out for this computer.
        #[arg(value_enum)]
        platform: Option<SetupPlatform>,
        /// Accept the platform's license without being asked, for setting up machines with
        /// scripts. Only use it if you've read and agree to the license.
        #[arg(long)]
        accept_licenses: bool,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// The tools z3d keeps in ~/.z3d: its own Rust, and each platform's build tools.
    ///
    /// Versions come from the engine's toolchain.toml, so games build the same way
    /// everywhere. z3d installs what's missing by itself when a build needs it.
    Toolchain {
        #[command(subcommand)]
        action: ToolchainAction,
    },
    /// The engine games are built with: install an engine bundle, or pack one.
    Engine {
        #[command(subcommand)]
        action: EngineAction,
    },
    /// Upgrade z3d to its newest release (or --to a version), with its engine and tools.
    Upgrade {
        /// The version to move to, such as 0.2.0. Defaults to the newest release.
        #[arg(long)]
        to: Option<String>,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Make a release of z3d and its engine in one folder, for uploading to GitHub (Mac only,
    /// from the engine's checkout).
    #[command(hide = true)]
    Release {
        /// Folder to write the release to (default: target/releases/v<version>).
        #[arg(long)]
        output: Option<PathBuf>,
        /// Build z3d only for these computers (such as macos-aarch64), to try things out.
        #[arg(long)]
        only: Vec<String>,
        /// Allow changes that aren't committed (the release won't match its Git commits).
        #[arg(long)]
        allow_uncommitted: bool,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// The packs z3d can add to games: optional add-ons (effects, systems, assets and the
    /// skills that teach them), each downloaded only when a game takes it. Lists what each
    /// is, its size, the engines it's for, and which this game has.
    Packs {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Add, remove or update the packs of the game in the current folder, or look into one.
    ///
    /// A game's packs are listed in z3d.toml's [packs]. Their files go into the game (assets
    /// under packs/<name>/, skills beside z3d's), and in Z3D games their code is built in
    /// (src/packs.rs adds each pack's plugin).
    Pack {
        #[command(subcommand)]
        action: PackAction,
    },
    /// Connect the game in the current folder to the engine on this machine.
    ///
    /// Rewrites the game's .cargo/config.toml so z3d_engine and every Bevy crate
    /// resolve to the engine and its Bevy fork here.
    Link,
    /// Connect the engine to an optional service: `z3d connect zetta` signs in to a Zetta 3D
    /// account in the browser (or with --api-key), so agents can make 3D models, pictures and
    /// textures for games with `z3d zetta`. Nothing else needs it.
    Connect(zetta::cli::ConnectArgs),
    /// Disconnect from a service: forgets its sign-in on this computer.
    Disconnect(zetta::cli::DisconnectArgs),
    /// The optional services the engine is connected to (Zetta 3D), and whether they work.
    Connections(zetta::cli::ConnectionsArgs),
    /// Zetta 3D: make 3D models from text, pictures or views, refine them (retopology, parts, UVs,
    /// texturing, rigging, formats), make and edit pictures for concepts and references, use the
    /// person's library and pipelines, and bring models into the game. Needs
    /// `z3d connect zetta`; paid steps show their price first and need --yes or --max-credits.
    Zetta(zetta::cli::ZettaArgs),
    /// Meshy (meshy.ai), with the person's own Meshy API key (`z3d connect meshy`): an alternative
    /// to Zetta 3D for making 3D models, textures and pictures. Paid steps show their price first.
    Meshy(providers::meshy::MeshyArgs),
    /// Tripo (tripo3d.ai), with the person's own Tripo API key (`z3d connect tripo`): an alternative
    /// to Zetta 3D for making 3D models. Paid steps show their price first.
    Tripo(providers::tripo::TripoArgs),
}

/// Which colliders a ray, cast or overlap test finds.
#[derive(clap::Args)]
struct PhysicsFilterArgs {
    /// Only colliders in these collision layers (a bit mask, such as 0b101 or 5).
    #[arg(long, value_parser = parse_mask)]
    layers: Option<u32>,
    /// Leave this entity out (an address); can be given several times.
    #[arg(long)]
    exclude: Vec<String>,
    /// Let sensors (trigger zones) count too.
    #[arg(long)]
    sensors: bool,
}

#[derive(Subcommand)]
enum SkillsAction {
    /// Skills and sets in the Zetta skills repository for this game's kind (both kinds outside
    /// a game): game-making craft and anyone's sets. Words narrow the list.
    Search {
        words: Vec<String>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Add skills, or every skill of a set, from the Zetta skills repository to this game
    /// (into .agents/skills and .claude/skills). Again: takes a newer version.
    Add {
        #[arg(required = true)]
        ids: Vec<String>,
        /// Also replace copies changed in the game.
        #[arg(long)]
        force: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Take skills (or a set's skills) that came from the skills repository out of this game.
    Remove {
        #[arg(required = true)]
        ids: Vec<String>,
        /// Also remove copies changed in the game.
        #[arg(long)]
        force: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Write this z3d's agent instructions and skills into the game. Files changed in the game
    /// since z3d wrote them are kept, unless --force.
    Update {
        /// Also replace files changed in the game.
        #[arg(long)]
        force: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum PhysicsCommand {
    /// Cast a ray and print what it hits: the collider, its body, the distance, the point and
    /// the surface's direction there. From an entity, the entity itself is left out:
    /// `z3d physics ray Ball 0,-1,0` says what's under the ball.
    Ray {
        /// Where the ray starts: x,y,z or an entity's address.
        #[arg(allow_hyphen_values = true)]
        from: String,
        /// Which way it goes: x,y,z.
        #[arg(allow_hyphen_values = true)]
        direction: String,
        /// How far it goes (default 1000).
        #[arg(long)]
        max: Option<f64>,
        /// Every collider it passes through, nearest first, not only the first.
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        filter: PhysicsFilterArgs,
    },
    /// Move a shape along a line and print what it touches first: will a ball of this size
    /// fit through there?
    Cast {
        /// The shape, as in scene files: "Sphere { radius: 0.5 }".
        shape: String,
        /// Where it starts: x,y,z or an entity's address.
        #[arg(allow_hyphen_values = true)]
        from: String,
        /// Which way it moves: x,y,z.
        #[arg(allow_hyphen_values = true)]
        direction: String,
        /// Its rotation, in degrees around X, Y and Z: x,y,z.
        #[arg(long, allow_hyphen_values = true)]
        rotation: Option<String>,
        /// How far it moves (default 1000).
        #[arg(long)]
        max: Option<f64>,
        #[command(flatten)]
        filter: PhysicsFilterArgs,
    },
    /// List the colliders overlapping a shape placed somewhere: is this spot free?
    Overlaps {
        /// The shape, as in scene files: "Cuboid { half_size: Vec3 { x: 1.0, y: 1.0, z: 1.0 } }".
        shape: String,
        /// Where: x,y,z or an entity's address.
        #[arg(allow_hyphen_values = true)]
        at: String,
        /// Its rotation, in degrees around X, Y and Z: x,y,z.
        #[arg(long, allow_hyphen_values = true)]
        rotation: Option<String>,
        #[command(flatten)]
        filter: PhysicsFilterArgs,
    },
    /// What touches an entity (a collider or a whole body) now; without one, every touching
    /// pair. With --with, whether it touches that entity: exits with 1 if not.
    Touching {
        /// The entity's address.
        address: Option<String>,
        /// Only say whether it touches this entity (or a collider under it).
        #[arg(long)]
        with: Option<String>,
    },
    /// Push a dynamic body, as a kick or a jump would: an impulse (kg·m/s) applied at the next
    /// physics step.
    Push {
        /// The body, or one of its colliders (an address).
        address: String,
        /// The impulse: x,y,z.
        #[arg(allow_hyphen_values = true)]
        impulse: Option<String>,
        /// A spin as well (or instead): an angular impulse around each axis, x,y,z.
        #[arg(long, allow_hyphen_values = true)]
        angular: Option<String>,
        /// Push at this point in the world (x,y,z) instead of the body's centre, which also
        /// turns it.
        #[arg(long, allow_hyphen_values = true)]
        at: Option<String>,
    },
    /// Print gravity, or change it in the running game (x,y,z). Its starting value is
    /// z3d.toml's [physics] gravity.
    Gravity {
        /// The new gravity: x,y,z, such as 0,-20,0.
        #[arg(allow_hyphen_values = true)]
        gravity: Option<String>,
    },
    /// The collisions that started and ended since you last asked, with the game time of
    /// each.
    Events {
        /// Every collision the game keeps (the last 1000), not only the new ones.
        #[arg(long)]
        all: bool,
    },
    /// Draw every collider's outline in the game (and its pictures): on or off.
    Outlines {
        /// on or off; leave out to see which.
        #[arg(value_parser = parse_on_off)]
        show: Option<bool>,
    },
}

fn parse_mask(text: &str) -> Result<u32, String> {
    let text = text.trim();
    let parsed = if let Some(binary) = text.strip_prefix("0b") {
        u32::from_str_radix(&binary.replace('_', ""), 2)
    } else if let Some(hex) = text.strip_prefix("0x") {
        u32::from_str_radix(&hex.replace('_', ""), 16)
    } else {
        text.parse()
    };
    parsed.map_err(|_| format!("`{text}` isn't a layer mask; write it as a number such as 5 or 0b101"))
}

fn parse_on_off(text: &str) -> Result<bool, String> {
    match text.to_lowercase().as_str() {
        "on" | "true" | "yes" | "show" => Ok(true),
        "off" | "false" | "no" | "hide" => Ok(false),
        _ => Err(format!("`{text}` isn't on or off")),
    }
}

impl PhysicsFilterArgs {
    fn into_filter(self) -> agent::PhysicsFilter {
        agent::PhysicsFilter { layers: self.layers, exclude: self.exclude, sensors: self.sensors }
    }
}

#[derive(Subcommand)]
enum LookCommand {
    /// Every look the game can use, and the one it starts with.
    List,
    /// A look's settings at a level (desktop unless --level says), with where each value comes
    /// from, and its image effects with their values. Default: the look the game starts with.
    Show {
        look: Option<String>,
        #[arg(long, default_value = "desktop")]
        level: String,
    },
    /// Make a look of your own, assets/looks/<name>.look.toml, building on another look.
    New {
        /// Its name: lowercase letters, digits, - and _.
        look: String,
        /// The look it builds on: a built-in one or one of yours.
        #[arg(long, default_value = "realistic")]
        from: String,
        /// Also make it the look the game starts with (z3d.toml's [render] look).
        #[arg(long)]
        start: bool,
    },
    /// The built-in image effects and surface lighting styles, with their values, and what a
    /// shader of your own can use.
    Effects,
    /// Make a shader file to start from: an image effect, or surface lighting with --surface
    /// (or a copy of a built-in one with --from).
    Shader {
        /// Where, in assets/: such as looks/mine/ink.wgsl.
        path: String,
        #[arg(long)]
        surface: bool,
        /// Start from a built-in effect's or style's shader, such as vignette or toon.
        #[arg(long)]
        from: Option<String>,
    },
    /// Switch the running game to a look (as RenderPresets::switch_look does).
    Use {
        look: String,
        /// Also make it the look the game starts with (z3d.toml's [render] look).
        #[arg(long)]
        start: bool,
    },
    /// Write the changes made while the game runs (z3d render set) into a look file: the
    /// look in use, or the one named.
    Save { look: Option<String> },
}

#[derive(Subcommand)]
enum RenderCommand {
    /// Change a setting while the game runs: `z3d render set shadows.map_size 4096`.
    Set {
        /// The setting, such as `bloom` or `shadows.map_size` (`z3d render` lists them).
        setting: String,
        /// Its value, written as in z3d.toml: `4096`, `taa`, `{ min = 0.5, max = 1.0 }`.
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Drop a change made while running, back to z3d.toml's and the presets' value.
    Reset {
        setting: String,
    },
    /// Run at a quality level (no higher than this platform's budget): mobile, handheld,
    /// desktop or high. Its settings come from the look's values for that level. `auto` goes
    /// back to the level the game picks for itself.
    Level {
        level: String,
    },
}

#[derive(Subcommand)]
enum SavesCommand {
    /// Print a slot's save file.
    Show { slot: String },
    /// Delete a slot's save.
    Delete { slot: String },
}

#[derive(Subcommand)]
enum AudioCommand {
    /// Play a sound file (in assets/): `z3d audio play audio/jump.wav`.
    Play {
        file: String,
        /// The bus to play it on (default: effects).
        #[arg(long)]
        bus: Option<String>,
        /// Heard from a position in the world: x,y,z.
        #[arg(long, allow_hyphen_values = true)]
        at: Option<String>,
        #[arg(long)]
        looping: bool,
    },
    /// Play music, crossfading from the music playing now.
    Music {
        file: String,
        /// Seconds to crossfade over.
        #[arg(long, default_value_t = 1.0)]
        crossfade: f32,
    },
    /// Stop a sound (its entity's address), the music, or all sounds.
    Stop {
        /// An entity's address, `music` or `all`.
        #[arg(default_value = "all")]
        what: String,
        /// Seconds to fade out over.
        #[arg(long, default_value_t = 0.3)]
        fade: f32,
    },
    /// Set the player's volume for a bus (or `master`), 0 to 1. Saved, as a player's settings are.
    Volume { bus: String, volume: f32 },
    /// Mute a bus (or `master`).
    Mute { bus: String },
    /// Unmute a bus (or `master`).
    Unmute { bus: String },
}

/// A brush stroke's place and brush.
#[derive(clap::Args, Debug)]
struct TerrainBrush {
    /// Where: x,z in metres (x,y,z for a slope's end, to give its height), or an entity's
    /// address.
    #[arg(allow_hyphen_values = true)]
    at: String,
    /// Carry the stroke on through these points too (repeat it: --to 20,0 --to 40,10); a slope
    /// ends at the last.
    #[arg(long, allow_hyphen_values = true, value_name = "X,Z")]
    to: Vec<String>,
    /// The brush's width in metres (default 10).
    #[arg(long)]
    size: Option<f32>,
    /// How much each dab does: metres for raise and lower, 0-1 for the rest.
    #[arg(long)]
    strength: Option<f32>,
    /// How much of the brush's radius fades out, 0 (hard edge) to 1 (default 0.5).
    #[arg(long)]
    falloff: Option<f32>,
    /// Reshapes the brush's strength: below 1 fattens it, above thins it (0.1-2).
    #[arg(long)]
    gamma: Option<f32>,
    /// circle (default), square, or a brush picture's name (`z3d pack add terrain` adds
    /// Terrain3D's: hill1, mountain2, peak1, stones, ...).
    #[arg(long)]
    brush: Option<String>,
    /// Turns the brush, in degrees.
    #[arg(long, allow_hyphen_values = true)]
    angle: Option<f32>,
    /// A random turn for each dab, 0-1.
    #[arg(long)]
    spin: Option<f32>,
    /// A random move for each dab, 0-1 of the brush's radius.
    #[arg(long)]
    jitter: Option<f32>,
    /// Only change ground whose slope is in this range of degrees: min,max (like 0,30).
    #[arg(long, value_name = "MIN,MAX")]
    slope: Option<String>,
    /// Dabs at each point (default 1).
    #[arg(long)]
    repeat: Option<u32>,
    /// Metres between dabs along a stroke (default: a quarter of the size).
    #[arg(long)]
    spacing: Option<f32>,
    /// The seed for spin and jitter.
    #[arg(long)]
    seed: Option<u64>,
}

#[derive(Subcommand)]
enum TerrainCommand {
    /// One point of the running game's terrain: height, slope, textures, colour (x,z).
    At {
        #[arg(allow_hyphen_values = true)]
        place: String,
    },
    /// Raise the ground under the brush (by --strength metres at its middle, default 1).
    Raise {
        #[command(flatten)]
        brush: TerrainBrush,
        /// Don't add regions where the brush goes past the terrain's edge.
        #[arg(long)]
        no_new_regions: bool,
    },
    /// Lower the ground under the brush.
    Lower {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long)]
        no_new_regions: bool,
    },
    /// Smooth the ground under the brush.
    Smooth {
        #[command(flatten)]
        brush: TerrainBrush,
    },
    /// Flatten the ground to the height under the first point (or --height).
    Flatten {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long, allow_hyphen_values = true)]
        height: Option<f32>,
    },
    /// Move the ground towards a height in metres.
    Height {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long, allow_hyphen_values = true)]
        height: f32,
    },
    /// A ramp from a point to --to (x,z, or x,y,z to give their heights), as wide as the brush.
    Slope {
        #[command(flatten)]
        brush: TerrainBrush,
    },
    /// Paint a ground texture (its id).
    Paint {
        #[arg(long)]
        texture: u32,
        /// replace (default: the texture alone), spray (blend it in), erase (blend it out) or
        /// smooth (soften blends).
        #[arg(long)]
        mode: Option<String>,
        /// The texture's turn in degrees (22.5° steps).
        #[arg(long)]
        uv_angle: Option<f32>,
        /// The texture's scale change in percent: -60 to 80, in steps of 20.
        #[arg(long, allow_hyphen_values = true)]
        uv_scale: Option<f32>,
        #[command(flatten)]
        brush: TerrainBrush,
    },
    /// Paint a colour onto the ground: r,g,b from 0 to 1, or #rrggbb.
    Color {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long)]
        color: Option<String>,
        /// Back towards white (no tint).
        #[arg(long)]
        erase: bool,
        /// Soften colour edges.
        #[arg(long)]
        smooth: bool,
        /// Only where this texture shows.
        #[arg(long)]
        on_texture: Option<u32>,
    },
    /// Make the ground wet and shiny (--wetness 0-1, default 1); --erase dries it.
    Wetness {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long)]
        wetness: Option<f32>,
        #[arg(long)]
        erase: bool,
        #[arg(long)]
        smooth: bool,
        #[arg(long)]
        on_texture: Option<u32>,
    },
    /// Change the ground's roughness: -1 (shiny) to 1 (rough); --erase puts it back.
    Roughness {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long, allow_hyphen_values = true)]
        roughness: Option<f32>,
        #[arg(long)]
        erase: bool,
        #[arg(long)]
        smooth: bool,
        #[arg(long)]
        on_texture: Option<u32>,
    },
    /// Cut holes in the ground (caves, tunnels); --erase fills them.
    Hole {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long)]
        erase: bool,
    },
    /// Mark ground walkable for navigation; --erase unmarks it.
    Nav {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long)]
        erase: bool,
    },
    /// Let the autoshader pick textures by slope and height here; --erase keeps painted ones.
    Auto {
        #[command(flatten)]
        brush: TerrainBrush,
        #[arg(long)]
        erase: bool,
    },
    /// Add instances of a mesh (grass, rocks: terrain.toml's [[meshes]]) in a circle at each
    /// point, by the instancer's scatter rules; --erase removes them.
    Instances {
        /// Where: x,z in metres, or an entity's address.
        #[arg(allow_hyphen_values = true)]
        at: String,
        /// Carry on through these points too.
        #[arg(long, allow_hyphen_values = true, value_name = "X,Z")]
        to: Vec<String>,
        /// The mesh: its name or id (with --erase and no mesh, every mesh's go).
        #[arg(long)]
        mesh: Option<String>,
        /// The circle's width in metres (default 10).
        #[arg(long)]
        size: Option<f32>,
        /// Instances per square metre (default: the mesh's density).
        #[arg(long)]
        density: Option<f32>,
        /// Only on slopes in this range of degrees: min,max.
        #[arg(long, value_name = "MIN,MAX")]
        slope: Option<String>,
        /// Each instance's size, picked between min,max.
        #[arg(long, value_name = "MIN,MAX")]
        scale: Option<String>,
        #[arg(long)]
        seed: Option<u64>,
        /// Remove instances instead.
        #[arg(long)]
        erase: bool,
    },
    /// Undo the last edit (the last 10 are kept).
    Undo,
    /// Redo the last undone edit.
    Redo,
    /// Write the running game's changed regions to the terrain's files.
    Save,
    /// Add or remove a region in the running game.
    Region {
        #[command(subcommand)]
        action: TerrainRegionCommand,
    },
    /// Make a terrain: assets/terrain/<name>/ with flat regions and a starter recipe.toml, and
    /// a [terrain] table in z3d.toml (in a three.js game: public/terrain/<name>/).
    New {
        name: String,
        /// Metres across (default 512).
        #[arg(long, default_value_t = 512.0)]
        size: f32,
        /// Pixels along a region: 64, 128, 256, 512, 1024 or 2048.
        #[arg(long, default_value_t = 256)]
        region_size: u32,
        /// Metres between vertices.
        #[arg(long, default_value_t = 1.0)]
        spacing: f32,
    },
    /// Make the terrain from its recipe.toml (the same recipe and seed, the same land).
    Generate {
        /// The terrain (default: the only one).
        name: Option<String>,
        /// Use this seed instead of the recipe's.
        #[arg(long)]
        seed: Option<u64>,
        /// Leave the recipe's [[scatter]] rules for later (they're applied in the game; in a
        /// three.js game they're never applied: Z3D's engine scatters).
        #[arg(long)]
        no_scatter: bool,
    },
    /// Import a heightmap (.r16, .raw, .png: 0-1 times --scale; .r32: metres).
    Import {
        file: PathBuf,
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        offset: f32,
        /// Where its top left corner goes: x,z (default: centred on the origin).
        #[arg(long, allow_hyphen_values = true)]
        at: Option<String>,
        /// A raw file's size, WxH (default: square).
        #[arg(long)]
        raw_size: Option<String>,
    },
    /// Export a map: heights (.r16, .raw, .png normalised; .r32 metres), control (raw u32) or
    /// colour (.png).
    Export {
        file: PathBuf,
        #[arg(long, value_enum, default_value = "height")]
        map: terrain::ExportMap,
    },
    /// The terrain's files: regions, size, heights, textures.
    Info,
    /// Make a terrain texture from ordinary PBR maps (as ambientCG or Poly Haven give them):
    /// writes <out>_alb_ht.png (colour + height) and <out>_nrm_rgh.png (normal + roughness), packed
    /// as Terrain3D packs them. Works in any folder.
    PackTexture {
        /// The colour (albedo, diffuse) map.
        #[arg(long)]
        albedo: PathBuf,
        /// The height (displacement) map; without it, height 0.5.
        #[arg(long)]
        height: Option<PathBuf>,
        /// The normal map, OpenGL style (+Y up); without it, flat.
        #[arg(long)]
        normal: Option<PathBuf>,
        /// The roughness map; without it, fully rough.
        #[arg(long)]
        roughness: Option<PathBuf>,
        /// The normal map is DirectX style (-Y): flip its green.
        #[arg(long)]
        normal_dx: bool,
        /// The roughness map is a gloss or smoothness map: invert it.
        #[arg(long)]
        smoothness: bool,
        /// The pictures' size in pixels (default: the colour map's). Every texture of one terrain
        /// must be the same size.
        #[arg(long)]
        size: Option<u32>,
        /// Where and under what name, such as assets/terrain/textures/sand.
        #[arg(long)]
        out: PathBuf,
    },
    /// A picture of the terrain from above: height, slope, control or texture.
    Map {
        #[arg(value_enum)]
        kind: terrain::MapKind,
        /// Where (default: .z3d/shots/terrain-<name>-<kind>.png).
        #[arg(long)]
        out: Option<PathBuf>,
        /// The picture's longer side at most, in pixels.
        #[arg(long, default_value_t = 1024)]
        size: u32,
    },
}

#[derive(Subcommand)]
enum TerrainRegionCommand {
    /// Add a flat region where a point is (x,z).
    Add {
        #[arg(allow_hyphen_values = true)]
        place: String,
    },
    /// Remove the region where a point is (its files go on save).
    Remove {
        #[arg(allow_hyphen_values = true)]
        place: String,
    },
}

#[derive(Subcommand)]
enum NavCommand {
    /// One agent (its address).
    Show { entity: String },
    /// Draw the navmesh, agents' paths and targets over the game (pictures show them).
    Draw,
    /// Stop drawing them.
    Hide,
    /// Send an agent to an entity (followed as it moves) or a point (x,y,z); none: stop it.
    Go {
        entity: String,
        #[arg(allow_hyphen_values = true)]
        to: Option<String>,
    },
    /// A path between two places (entities' addresses or x,y,z points).
    Path {
        #[arg(allow_hyphen_values = true)]
        from: String,
        #[arg(allow_hyphen_values = true)]
        to: String,
        /// The kind of agent (default: the first).
        #[arg(long)]
        kind: Option<String>,
    },
}

#[derive(Subcommand)]
enum LightCommand {
    /// How lit a point is: an entity's address, or x,y.
    At {
        #[arg(allow_hyphen_values = true)]
        place: String,
    },
    /// Lit cameras show the light map alone (pictures show the lighting).
    Map,
    /// Lit cameras show the lit picture again.
    Lit,
    /// The ambient light: r,g,b from 0 to 1.
    Ambient { color: String },
}

#[derive(Subcommand)]
enum ClothCommand {
    /// One cloth (its address), with its collider shapes.
    Show { entity: String },
    /// Start a cloth file (assets/cloth/<name>.cloth.toml) and turn cloth on in z3d.toml.
    New {
        name: String,
        /// What it is: cape, skirt, flag or curtain.
        #[arg(long, default_value = "cape")]
        kind: String,
    },
    /// Read every cloth file as the running game would, and say what's wrong with each.
    Check,
    /// Give a character's model a cape: a mesh hung from its shoulders down its back, on the
    /// model's own skeleton and kept off its body, written as a new .glb beside the model
    /// with a cloth file that holds it by its top row
    /// (`z3d cloth cape --character hero --length 1.2`).
    Cape {
        /// The character's model: a .glb's path, or its name among the game's assets.
        #[arg(long)]
        character: String,
        /// Metres from the shoulders to its hem, at the model's own size.
        #[arg(long, default_value_t = 1.2)]
        length: f64,
        /// Metres across (default: as wide as the shoulders).
        #[arg(long)]
        width: Option<f64>,
        /// The mesh's name in the model.
        #[arg(long, default_value = "Cape")]
        name: String,
        /// Metres between its vertices: smaller folds finer and costs more (0.06 makes a
        /// 1.2 m cape of about 170 vertices; 0.03, about 600).
        #[arg(long, default_value_t = 0.06)]
        spacing: f64,
        /// The bone at the left shoulder, when the bones' names don't say (with --right).
        #[arg(long)]
        left: Option<String>,
        /// The bone at the right shoulder.
        #[arg(long)]
        right: Option<String>,
        /// Where the model with the cape is written (default: <model>-cape.glb beside it).
        #[arg(long)]
        out: Option<String>,
        /// Write it into the model's own file; the model as it was is kept as <model>.glb.bak.
        #[arg(long)]
        in_place: bool,
    },
    /// The shapes a cloth collides with beside the game's physics bodies.
    Colliders {
        entity: String,
        /// Write the shapes fitted to its wearer into its cloth file, to change by hand.
        #[arg(long)]
        write: bool,
    },
    /// Put a cloth back on its animation, at rest.
    Reset { entity: String },
    /// Hold a whole cloth on its animation (it stops simulating).
    Hold { entity: String },
    /// Let a held cloth go again.
    Release { entity: String },
    /// Draw cloth over the game as the simulation sees it: edges, held vertices, collider
    /// shapes (pictures show them).
    Draw,
    /// Stop drawing it.
    Hide,
    /// The wind; with options, change it while the game runs (z3d.toml's [wind] sets it for good).
    Wind {
        /// Where it blows to: x,y,z.
        #[arg(long, allow_hyphen_values = true)]
        direction: Option<String>,
        /// Metres a second (2 a breeze, 8 a strong wind, 20 a storm).
        #[arg(long)]
        speed: Option<f32>,
        /// 0 steady ... 1 rising and falling by its whole speed.
        #[arg(long)]
        gusts: Option<f32>,
        /// About how long a gust lasts.
        #[arg(long)]
        gust_seconds: Option<f32>,
        /// Swirls that differ from place to place, as a share of its speed.
        #[arg(long)]
        turbulence: Option<f32>,
        /// Metres a second the air stirs at with no wind (0.08; at 0 a flag with no wind
        /// stands out like a board instead of drooping).
        #[arg(long)]
        drift: Option<f32>,
    },
}

#[derive(Subcommand)]
enum FxCommand {
    /// One effect (its address).
    Show { entity: String },
    /// Start an effect emitting.
    Play { entity: String },
    /// Stop an effect emitting (its particles live on).
    Stop { entity: String },
    /// Emit some particles now (CPU effects).
    Burst { entity: String, count: u32 },
    /// Start an effect again from the beginning.
    Restart { entity: String },
    /// How fast an effect runs (1 is normal).
    Speed { entity: String, speed: f32 },
    /// Write a starter effect into the game (assets/fx/<name>.fx.toml) to change: fire,
    /// smoke, sparks, explosion, dust, rain, snow, magic or hit.
    Copy {
        preset: String,
        /// Where in assets/ (default: fx/<name>.fx.toml).
        to: Option<String>,
    },
}

#[derive(Subcommand)]
enum AnimCommand {
    /// One entity's animation (its address).
    Show { entity: String },
    /// Set a param: `z3d anim set Hero speed 3`, `z3d anim set Hero grounded false`.
    Set { entity: String, param: String, value: String },
    /// Set a trigger param: transitions it starts happen.
    Trigger { entity: String, param: String },
    /// Go to a state now, whatever the transitions say.
    Go {
        entity: String,
        state: String,
        #[arg(long, default_value = "base")]
        layer: String,
        /// Seconds to crossfade over.
        #[arg(long, default_value_t = 0.0)]
        fade: f32,
    },
    /// The animator's playback speed (1 is normal).
    Speed { entity: String, speed: f32 },
}

#[derive(Subcommand)]
enum InputCommand {
    /// Hold an action at a value until released: `z3d input set move 0,1` (up),
    /// `z3d input set jump 1`, `z3d input set zoom -0.5`.
    Set {
        action: String,
        /// A number, or x,y for 2D actions.
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Which player (1 is the first).
        #[arg(long, default_value_t = 1)]
        player: usize,
    },
    /// Let go of an action held with `set`.
    Release {
        action: String,
        #[arg(long, default_value_t = 1)]
        player: usize,
    },
    /// Give an action new bindings (as a player rebinding it would; kept for the next run):
    /// `z3d input bind jump K gamepad:South`.
    Bind { action: String, bindings: Vec<String> },
    /// Back to z3d.toml's bindings for an action, or every action.
    Reset { action: Option<String> },
    /// Turn a context's actions on or off: `z3d input context menu on`.
    Context {
        name: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Connect or disconnect z3d's virtual gamepad (an Xbox-style controller for testing).
    Gamepad {
        #[arg(value_parser = ["connect", "disconnect"])]
        state: String,
    },
    /// Move the virtual gamepad's stick: `z3d input stick left 0,1` (up), `0,0` to let go.
    Stick {
        #[arg(value_parser = ["left", "right"])]
        side: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Pull the virtual gamepad's trigger: `z3d input trigger right 1`, `0` to let go.
    Trigger {
        #[arg(value_parser = ["left", "right"])]
        side: String,
        #[arg(default_value_t = 1.0)]
        value: f32,
    },
}

#[derive(Subcommand)]
enum ToolchainAction {
    /// What's installed, its versions and how much disk it uses.
    List {
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Install the versions the engine wants: Rust, and the tools of every platform already
    /// set up on this computer.
    Update {
        /// Accept the platforms' licenses without being asked (see `z3d setup`).
        #[arg(long)]
        accept_licenses: bool,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Remove tool versions the engine no longer uses, leftover downloads, and what was
    /// compiled for games that no longer exist.
    Clean {
        /// Also empty the build cache (the shared build folder and sccache). Every game's
        /// next build then compiles the engine again.
        #[arg(long)]
        builds: bool,
        /// Only list what would be removed.
        #[arg(long)]
        dry_run: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum EngineAction {
    /// Install an engine bundle (a .tar.gz file or its URL) into ~/.z3d/engines/<version>.
    ///
    /// A download is checked against --sha256, or against the .sha256 file published
    /// next to it.
    Install {
        /// The bundle: a file, or an https:// URL.
        source: String,
        /// The bundle's SHA-256 checksum.
        #[arg(long)]
        sha256: Option<String>,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Move this game to z3d's current engine, and build it to see that it works.
    ///
    /// A game stays on the engine it was made with until you do this. Packs that have a newer
    /// version for the new engine move with it. When the game doesn't build, z3d says why and
    /// puts everything back.
    Upgrade {
        /// Go back to the engine and packs the game had before the last upgrade.
        #[arg(long, conflicts_with = "keep")]
        undo: bool,
        /// Stay on the new engine even when the game doesn't build, to fix its code.
        #[arg(long)]
        keep: bool,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Pack the engine and its Bevy fork from their Git checkouts into a bundle, for a
    /// release. Writes z3d-engine-<version>.tar.gz and its .sha256 file.
    Pack {
        /// Folder to write the bundle to (default: the engine's target/engine-bundles).
        #[arg(long)]
        output: Option<std::path::PathBuf>,
        /// Print z3d's events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
    },
}

/// Which games a new pack is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum PackEngine {
    Z3d,
    Threejs,
    Both,
}

#[derive(Subcommand)]
enum PackAction {
    /// Add packs to this game, with the packs they need: downloads them, copies their files
    /// and skills in, and builds their code into the game. A pack adds to the game's size:
    /// ask the person first.
    ///
    /// Each is a name from `z3d packs` (`name@0.2` asks for versions 0.2.x), a pack's archive
    /// at a URL (checked against <URL>.sha256, or --sha256), an archive file, or a pack's
    /// folder. z3d takes the newest version the game's engine can take, and says when a newer
    /// one needs `z3d upgrade`.
    Add {
        #[arg(required = true, value_name = "NAME, URL OR FILE")]
        names: Vec<String>,
        /// The archive's sha256 checksum, for one URL or file without a .sha256 beside it.
        #[arg(long)]
        sha256: Option<String>,
        /// Replace pack files that were changed in this game.
        #[arg(long)]
        force: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Take a pack out of this game: its files, skills and code. Files changed here are kept
    /// unless --force.
    Remove {
        name: String,
        /// Remove pack files that were changed in this game too.
        #[arg(long)]
        force: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Move this game's packs (or one) to the newest versions its engine can take. Files changed
    /// here are kept unless --force.
    Update {
        name: Option<String>,
        /// Replace pack files that were changed in this game.
        #[arg(long)]
        force: bool,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// What's in a pack (a name, URL, archive or folder): its code, files and skills for
    /// each engine, and its versions with the z3d each needs.
    Info {
        name: String,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Put a pack on this computer without adding it to a game (for working offline): a name
    /// from `z3d packs`, an archive, or an archive's URL.
    Install {
        what: String,
        /// The archive's sha256 checksum (otherwise read from <URL>.sha256 for a URL).
        #[arg(long)]
        sha256: Option<String>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Start a new pack: a folder named after the pack, with a part for Z3D games, three.js
    /// games or both (pack.toml, a crate or TypeScript with an example, and a skill). It needs
    /// two things from its maker, asked for in a terminal unless given here: a description and
    /// their name or alias.
    New {
        folder: PathBuf,
        /// One sentence: what the pack adds to a game.
        #[arg(long)]
        description: Option<String>,
        /// Your name or an alias, shown to everyone who adds the pack.
        #[arg(long)]
        author: Option<String>,
        /// Which games it's for.
        #[arg(long, value_enum, default_value = "both")]
        engine: PackEngine,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Check a pack before putting it out: pack.toml, the folder and the skills, then each part
    /// compiled in a test game with this z3d (the crate in a Z3D game; the TypeScript and the
    /// skills' samples in a three.js game). Exits with 1 if something's wrong.
    Check {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Put new pack versions out: packs the packs repository's packs (or those named) into a
    /// new packs release with a catalog keeping every version already out, and prints the
    /// command that creates it. A version already out with other contents is refused (raise
    /// its version).
    #[command(hide = true)]
    Publish {
        names: Vec<String>,
        /// The packs release's tag (default: packs-<today's date>).
        #[arg(long)]
        release: Option<String>,
        /// Folder to write them to (default: target/publish/<tag> in the packs checkout).
        #[arg(long)]
        output: Option<PathBuf>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Pack a pack's folder into an archive, with its .sha256 beside it: host both at any
    /// address and games take it with `z3d pack add <URL>`.
    Build {
        folder: PathBuf,
        /// Folder to write it to (default: the pack's target/).
        #[arg(long)]
        output: Option<PathBuf>,
        /// Print one JSON object on stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum SetupPlatform {
    Android,
    Windows,
    Linux,
    /// Jolt Physics' source (otherwise downloaded by the first build of a game that picks Jolt).
    Jolt,
    /// NVIDIA PhysX's source (otherwise downloaded by the first build of a game that picks PhysX).
    Physx,
    /// SDL's source, for game controllers (otherwise downloaded by the first build).
    Sdl,
    /// Recast's source, for navigation (otherwise downloaded by the first build of a game with [navigation]).
    Recast,
    /// The tools three.js games use with z3d: Playwright and its Chromium (otherwise installed the first time a command needs them).
    Web,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Target {
    Macos,
    Ios,
    Android,
    Windows,
    Linux,
    /// Web browsers.
    Web,
}

impl Target {
    /// Whether this is the platform z3d itself is running on.
    fn is_this_computer(self) -> bool {
        match self {
            Target::Macos => cfg!(target_os = "macos"),
            Target::Windows => cfg!(windows),
            Target::Linux => cfg!(target_os = "linux"),
            Target::Ios | Target::Android | Target::Web => false,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Target::Macos => "macos",
            Target::Ios => "ios",
            Target::Android => "android",
            Target::Windows => "windows",
            Target::Linux => "linux",
            Target::Web => "web",
        }
    }
}

fn main() -> ExitCode {
    // While Cargo cross-compiles for Linux, z3d also stands in for the C compiler,
    // linker and pkg-config (see linux::wrap). Those calls never reach the commands below.
    let args: Vec<String> = env::args().collect();
    if let Some(code) = linux::wrap::handle(&args) {
        return code;
    }
    // On a Mac, z3d also stands in for the linker of the Mac's own libraries (see cache.rs).
    if let Some(code) = cache::handle(&args) {
        return code;
    }
    release::remove_old_program();
    let mut json = false;
    let command = Cli::parse().command;
    // The engine's connections work in any folder, for either engine, with their own output.
    let command = match command {
        Command::Connect(args) => return ExitCode::from(zetta::cli::connect(args)),
        Command::Disconnect(args) => return ExitCode::from(zetta::cli::disconnect(args)),
        Command::Connections(args) => return ExitCode::from(zetta::cli::connections(args)),
        Command::Zetta(args) => return ExitCode::from(zetta::cli::run(args)),
        Command::Meshy(args) => return ExitCode::from(providers::meshy::run(args)),
        Command::Tripo(args) => return ExitCode::from(providers::tripo::run(args)),
        other => other,
    };
    if let Some((result, json)) = threejs_command(&command) {
        return finish(result, json);
    }
    let result = match command {
        Command::Link => link().map(|()| 0),
        // Handled above, before anything else.
        Command::Connect(_) | Command::Disconnect(_) | Command::Connections(_) | Command::Zetta(_) | Command::Meshy(_) | Command::Tripo(_) => unreachable!(),
        Command::Packs { json: as_json } => {
            json = as_json;
            packs::list(as_json)
        }
        Command::Pack { action } => match action {
            PackAction::Add { names, sha256, force, json: as_json } => {
                json = as_json;
                packs::add(&names, sha256, force, as_json)
            }
            PackAction::New { folder, description, author, engine, json: as_json } => {
                json = as_json;
                let parts = match engine {
                    PackEngine::Z3d => packs::Parts::Z3d,
                    PackEngine::Threejs => packs::Parts::Threejs,
                    PackEngine::Both => packs::Parts::Both,
                };
                packs::new_pack(&folder, parts, description, author, as_json)
            }
            PackAction::Check { folder, json: as_json } => {
                json = as_json;
                packs::check(&folder, as_json)
            }
            PackAction::Publish { names, release, output, json: as_json } => {
                json = as_json;
                packs::publish(&names, output, release, as_json)
            }
            PackAction::Remove { name, force, json: as_json } => {
                json = as_json;
                packs::remove(&name, force, as_json)
            }
            PackAction::Update { name, force, json: as_json } => {
                json = as_json;
                packs::update(name.as_deref(), force, as_json)
            }
            PackAction::Info { name, json: as_json } => {
                json = as_json;
                packs::info(&name, as_json)
            }
            PackAction::Install { what, sha256, json: as_json } => {
                json = as_json;
                packs::install(&what, sha256, as_json)
            }
            PackAction::Build { folder, output, json: as_json } => {
                json = as_json;
                packs::build(&folder, output, as_json)
            }
        },
        Command::New { path, physics, look, raytracing, target, engine, packs } => match (target, engine) {
            (Some(Target::Web), None) => Err(
                "A web game can be made with three.js or with Z3D's own engine, and the person decides. Ask them, with what each means:\n\
                 - three.js (`--engine threejs`): a TypeScript game; a small download that starts at once; web only (moving it to computers or phones later means rebuilding it).\n\
                 - Z3D (`--engine z3d`): a Z3D game exported to the web; a bigger download; the same game also builds for computers and phones.\n\
                 Then run `z3d new <name> --target web --engine <their choice>`."
                    .into(),
            ),
            (Some(Target::Web), Some(WebEngine::Threejs)) => threejs::new_game(&path, false).and_then(|code| add_new_packs(&path, &packs, code)),
            (Some(Target::Web), Some(WebEngine::Z3d)) => {
                let look = z3d_presets::Look::parse(&look).expect("clap checks the look");
                // Jolt and PhysX are C++, which Z3D's web export doesn't build: a 3D game made
                // for the web starts without physics unless told otherwise.
                let engine = match physics {
                    None if !look.is_2d() => None,
                    choice => physics::Choice::engine(choice, dimensions_of(look)),
                };
                match engine {
                    Some(physics::PhysicsEngine::Jolt | physics::PhysicsEngine::Physx) => Err(
                        "Jolt and PhysX don't run in Z3D's web export. For 3D physics on the web, make the game with three.js (`--engine threejs`, with Jolt built in); a Z3D web game is made with `--physics none`, or 2D with rapier."
                            .into(),
                    ),
                    engine => new_game(&path, engine, look, raytracing)
                        .map(|()| {
                            if physics.is_none() && engine.is_none() {
                                println!("Note: Z3D's web export doesn't build Jolt or PhysX, so this game starts without physics. For 3D physics on the web, three.js games (`--engine threejs`) have Jolt built in.");
                            }
                        })
                        .and_then(|()| add_new_packs(&path, &packs, 0)),
                }
            }
            (Some(other), _) if other != Target::Web => Err(format!(
                "--target {} isn't needed: a Z3D game builds for every platform (`z3d new <name>`). --target is for web games, which pick an engine.",
                other.name()
            )),
            _ => {
                let look = z3d_presets::Look::parse(&look).expect("clap checks the look");
                new_game(&path, physics::Choice::engine(physics, dimensions_of(look)), look, raytracing).and_then(|()| add_new_packs(&path, &packs, 0))
            }
        },
        Command::Describe { address, all, json: as_json } => {
            json = as_json;
            agent::describe(&address, all, as_json)
        }
        Command::Set { address, target, value, dry_run, live, json: as_json } => {
            json = as_json;
            if live {
                return finish(agent::set_live(&address, &target, value.as_deref(), as_json), json);
            }
            let change = match value {
                Some(value) => {
                    let (component, field) = agent::split_target(&target);
                    if field.is_empty() {
                        return finish(Err(format!("`{target}` isn't a field; write `Component.field`, or leave the value out to set a whole component")), json);
                    }
                    agent::Change::SetField { component, field, value }
                }
                None => agent::Change::SetComponent(target),
            };
            agent::change(&address, change, dry_run, as_json)
        }
        Command::Remove { address, component, dry_run, json: as_json } => {
            json = as_json;
            let change = match component {
                Some(component) => agent::Change::RemoveComponent(component),
                None => agent::Change::RemoveEntity,
            };
            agent::change(&address, change, dry_run, as_json)
        }
        Command::Spawn { parent, entity, dry_run, json: as_json } => {
            json = as_json;
            agent::change(&parent, agent::Change::Spawn(entity), dry_run, as_json)
        }
        Command::Shot { out, camera, size, colliders, from, at, json: as_json } => {
            json = as_json;
            agent::shot(out, camera.as_deref(), size, colliders, from.map(|from| (from, at.unwrap_or([0.0; 3]))), as_json)
        }
        Command::Look { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None | Some(LookCommand::List) => looks::Action::List,
                Some(LookCommand::Show { look, level }) => looks::Action::Show { look, level },
                Some(LookCommand::New { look, from, start }) => looks::Action::New { look, from, start },
                Some(LookCommand::Effects) => looks::Action::Effects,
                Some(LookCommand::Shader { path, surface, from }) => looks::Action::Shader { path, surface, from },
                Some(LookCommand::Use { look, start }) => looks::Action::Use { look, start },
                Some(LookCommand::Save { look }) => looks::Action::Save { look },
            };
            looks::look(action, as_json)
        }
        Command::Render { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::RenderAction::Show,
                Some(RenderCommand::Set { setting, value }) => agent::RenderAction::Set { path: setting, value },
                Some(RenderCommand::Reset { setting }) => agent::RenderAction::Reset { path: setting },
                Some(RenderCommand::Level { level }) => agent::RenderAction::Level { level },
            };
            agent::render(action, as_json)
        }
        Command::Save { slot, json: as_json } => {
            json = as_json;
            agent::saves(agent::SavesAction::Save { slot }, as_json)
        }
        Command::Load { slot, json: as_json } => {
            json = as_json;
            agent::saves(agent::SavesAction::Load { slot }, as_json)
        }
        Command::Saves { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::SavesAction::List,
                Some(SavesCommand::Show { slot }) => agent::SavesAction::Show { slot },
                Some(SavesCommand::Delete { slot }) => agent::SavesAction::Delete { slot },
            };
            agent::saves(action, as_json)
        }
        Command::Text { entity, json: as_json } => {
            json = as_json;
            agent::text(entity, as_json)
        }
        Command::Animate { action, json: as_json } => {
            json = as_json;
            animate::run(action, as_json)
        }
        Command::Terrain { action, terrain: which, json: as_json } => {
            json = as_json;
            terrain_command(action, which, as_json)
        }
        Command::Cloth { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::ClothAction::Show { entity: None },
                Some(ClothCommand::Show { entity }) => agent::ClothAction::Show { entity: Some(entity) },
                Some(ClothCommand::New { name, kind }) => agent::ClothAction::New { name, kind },
                Some(ClothCommand::Check) => agent::ClothAction::Check,
                Some(ClothCommand::Cape { character, length, width, name, spacing, left, right, out, in_place }) => agent::ClothAction::Cape(agent::ClothCape { character, length, width, name, spacing, left, right, out, in_place }),
                Some(ClothCommand::Colliders { entity, write }) => agent::ClothAction::Colliders { entity, write },
                Some(ClothCommand::Reset { entity }) => agent::ClothAction::Reset { entity },
                Some(ClothCommand::Hold { entity }) => agent::ClothAction::Hold { entity, hold: true },
                Some(ClothCommand::Release { entity }) => agent::ClothAction::Hold { entity, hold: false },
                Some(ClothCommand::Draw) => agent::ClothAction::Draw { show: true },
                Some(ClothCommand::Hide) => agent::ClothAction::Draw { show: false },
                Some(ClothCommand::Wind { direction, speed, gusts, gust_seconds, turbulence, drift }) => agent::ClothAction::Wind { direction, speed, gusts, gust_seconds, turbulence, drift },
            };
            agent::cloth(action, as_json)
        }
        Command::Nav { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::NavAction::Show { entity: None },
                Some(NavCommand::Show { entity }) => agent::NavAction::Show { entity: Some(entity) },
                Some(NavCommand::Draw) => agent::NavAction::Draw { show: true },
                Some(NavCommand::Hide) => agent::NavAction::Draw { show: false },
                Some(NavCommand::Go { entity, to }) => agent::NavAction::Go { entity, to },
                Some(NavCommand::Path { from, to, kind }) => agent::NavAction::Path { from, to, kind },
            };
            agent::nav(action, as_json)
        }
        Command::Light { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::LightAction::Show,
                Some(LightCommand::At { place }) => agent::LightAction::At { place },
                Some(LightCommand::Map) => agent::LightAction::LightMap { show: true },
                Some(LightCommand::Lit) => agent::LightAction::LightMap { show: false },
                Some(LightCommand::Ambient { color }) => agent::LightAction::Ambient { color },
            };
            agent::light(action, as_json)
        }
        Command::Fx { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::FxAction::Show { entity: None },
                Some(FxCommand::Show { entity }) => agent::FxAction::Show { entity: Some(entity) },
                Some(FxCommand::Play { entity }) => agent::FxAction::Play { entity, play: true },
                Some(FxCommand::Stop { entity }) => agent::FxAction::Play { entity, play: false },
                Some(FxCommand::Burst { entity, count }) => agent::FxAction::Burst { entity, count },
                Some(FxCommand::Restart { entity }) => agent::FxAction::Restart { entity },
                Some(FxCommand::Speed { entity, speed }) => agent::FxAction::Speed { entity, speed },
                Some(FxCommand::Copy { preset, to }) => agent::FxAction::Copy { preset, to },
            };
            agent::fx(action, as_json)
        }
        Command::Anim { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::AnimAction::Show { entity: None },
                Some(AnimCommand::Show { entity }) => agent::AnimAction::Show { entity: Some(entity) },
                Some(AnimCommand::Set { entity, param, value }) => agent::AnimAction::Set { entity, param, value },
                Some(AnimCommand::Trigger { entity, param }) => agent::AnimAction::Trigger { entity, param },
                Some(AnimCommand::Go { entity, state, layer, fade }) => agent::AnimAction::Go { entity, state, layer, fade },
                Some(AnimCommand::Speed { entity, speed }) => agent::AnimAction::Speed { entity, speed },
            };
            agent::anim(action, as_json)
        }
        Command::Audio { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::AudioAction::Show,
                Some(AudioCommand::Play { file, bus, at, looping }) => agent::AudioAction::Play { file, bus, at, looping },
                Some(AudioCommand::Music { file, crossfade }) => agent::AudioAction::Music { file, crossfade },
                Some(AudioCommand::Stop { what, fade }) => agent::AudioAction::Stop { what, fade },
                Some(AudioCommand::Volume { bus, volume }) => agent::AudioAction::Volume { bus, volume },
                Some(AudioCommand::Mute { bus }) => agent::AudioAction::Mute { bus, muted: true },
                Some(AudioCommand::Unmute { bus }) => agent::AudioAction::Mute { bus, muted: false },
            };
            agent::audio(action, as_json)
        }
        Command::Input { action, json: as_json } => {
            json = as_json;
            let action = match action {
                None => agent::InputAction::Show,
                Some(InputCommand::Set { action, value, player }) => agent::InputAction::Set { action, value, player },
                Some(InputCommand::Release { action, player }) => agent::InputAction::Release { action, player },
                Some(InputCommand::Bind { action, bindings }) => agent::InputAction::Bind { action, bindings },
                Some(InputCommand::Reset { action }) => agent::InputAction::Reset { action },
                Some(InputCommand::Context { name, state }) => agent::InputAction::Context { name, on: state == "on" },
                Some(InputCommand::Gamepad { state }) => agent::InputAction::Gamepad { connect: state == "connect" },
                Some(InputCommand::Stick { side, value }) => agent::InputAction::Stick { side, value },
                Some(InputCommand::Trigger { side, value }) => agent::InputAction::Trigger { side, value },
            };
            agent::input(action, as_json)
        }
        Command::Physics { action, json: as_json } => {
            json = as_json;
            use agent::PhysicsAction as A;
            let none = || agent::PhysicsFilter::default();
            let (action, filter) = match action {
                None => (A::Info, none()),
                Some(PhysicsCommand::Ray { from, direction, max, all, filter }) => (A::Ray { from, direction, max, all }, filter.into_filter()),
                Some(PhysicsCommand::Cast { shape, from, direction, rotation, max, filter }) => {
                    (A::Cast { shape, from, direction, rotation, max }, filter.into_filter())
                }
                Some(PhysicsCommand::Overlaps { shape, at, rotation, filter }) => (A::Overlaps { shape, at, rotation }, filter.into_filter()),
                Some(PhysicsCommand::Touching { address, with }) => (A::Touching { address, with }, none()),
                Some(PhysicsCommand::Push { address, impulse, angular, at }) => (A::Push { address, impulse, angular, at }, none()),
                Some(PhysicsCommand::Gravity { gravity }) => (A::Gravity { gravity }, none()),
                Some(PhysicsCommand::Events { all }) => (A::Events { all }, none()),
                Some(PhysicsCommand::Outlines { show }) => (A::Outlines { show }, none()),
            };
            agent::physics(action, filter, as_json)
        }
        Command::Pause { json: as_json } => {
            json = as_json;
            agent::clock("pause", 0, as_json)
        }
        Command::Step { steps, seconds, json: as_json } => {
            json = as_json;
            let steps = seconds.map_or(steps, |s| (s / agent::STEP_SECONDS).round().max(1.0) as u64);
            agent::clock("step", steps, as_json)
        }
        Command::Resume { json: as_json } => {
            json = as_json;
            agent::clock("resume", 0, as_json)
        }
        Command::Click { address, json: as_json } => {
            json = as_json;
            agent::click(&address, as_json)
        }
        Command::Press { input, hold, release, json: as_json } => {
            json = as_json;
            agent::press(&input, hold, release, as_json)
        }
        Command::Playtest { file, twice, paused, exported, json: as_json } => {
            json = as_json;
            agent::playtest(&file, twice, paused, exported, as_json)
        }
        Command::Profile { seconds, json: as_json } => {
            json = as_json;
            agent::profile(seconds, as_json)
        }
        Command::Check { json: as_json } => {
            json = as_json;
            agent::check(as_json)
        }
        Command::Stop { json: as_json } => {
            json = as_json;
            agent::stop(as_json)
        }
        Command::Open { scene, json: as_json } => {
            json = as_json;
            agent::open(scene.as_deref(), as_json)
        }
        Command::Reload { scene, json: as_json } => {
            json = as_json;
            agent::reload(scene.as_deref(), as_json)
        }
        Command::Undo { json: as_json } => {
            json = as_json;
            agent::undo(false, as_json)
        }
        Command::Redo { json: as_json } => {
            json = as_json;
            agent::undo(true, as_json)
        }
        Command::Query { query, show, all, json: as_json } => {
            json = as_json;
            agent::query(&query, &show, all, as_json)
        }
        Command::Skills { action, json: as_json } => match action {
            None => {
                json = as_json;
                skills::command(false, false, as_json)
            }
            Some(SkillsAction::Update { force, json: inner }) => {
                json = as_json || inner;
                skills::command(true, force, json)
            }
            Some(SkillsAction::Search { words, json: inner }) => {
                json = as_json || inner;
                skill_repo::search_command(&words, json)
            }
            Some(SkillsAction::Add { ids, force, json: inner }) => {
                json = as_json || inner;
                skill_repo::add_command(&ids, force, json)
            }
            Some(SkillsAction::Remove { ids, force, json: inner }) => {
                json = as_json || inner;
                skill_repo::remove_command(&ids, force, json)
            }
        },
        Command::Model { file, glb, json: as_json } => {
            json = as_json;
            model::command(&file, glb.as_deref(), as_json)
        }
        Command::Docs { topic, item, json: as_json } => {
            json = as_json;
            docs::command(topic.as_deref(), item.as_deref(), as_json)
        }
        Command::Types { filter, json: as_json } => {
            json = as_json;
            agent::types(filter.as_deref(), as_json)
        }
        Command::Call { method, params, json: as_json } => {
            json = as_json;
            agent::call(&method, params.as_deref(), as_json)
        }
        Command::Run { release, target, device, json: as_json, headless, game_args } => {
            json = as_json;
            let (ios, android) = match target {
                None => (false, false),
                Some(Target::Ios) => (true, false),
                Some(Target::Android) => (false, true),
                Some(other) if other.is_this_computer() => (false, false),
                Some(other) => {
                    return finish(Err(format!("`z3d run --target {}` is not implemented yet", other.name())), json);
                }
            };
            if headless && (ios || android) {
                return finish(Err("--headless only applies to games run on this computer.".into()), json);
            }
            run::run(&run::RunOptions { release, json: as_json, ios, android, device, headless, game_args })
        }
        Command::Build { target, chip, simulator, arch, strip, lto, codegen_units, panic, json: as_json } => {
            json = as_json;
            let flags = export::OptimisationFlags { strip, lto, codegen_units, panic };
            export::export(target, export::Choices { chip, simulator, arch }, flags, as_json)
        }
        Command::Doctor { target, json } => Ok(doctor::doctor(target, json)),
        Command::Toolchain { action } => match action {
            ToolchainAction::List { json: as_json } => {
                json = as_json;
                toolchain_cmd::list(as_json)
            }
            ToolchainAction::Update { accept_licenses, json: as_json } => {
                json = as_json;
                toolchain_cmd::update(accept_licenses, as_json)
            }
            ToolchainAction::Clean { builds, dry_run, json: as_json } => {
                json = as_json;
                toolchain_cmd::clean(builds, dry_run, as_json)
            }
        },
        Command::Release { output, only, allow_uncommitted, json: as_json } => {
            json = as_json;
            release_build::build(&release_build::Options { output, only, allow_uncommitted, json: as_json })
        }
        Command::Upgrade { to, json: as_json } => {
            json = as_json;
            release::upgrade(to, as_json)
        }
        Command::Engine { action } => match action {
            EngineAction::Install { source, sha256, json: as_json } => {
                json = as_json;
                bundle::install(&source, sha256, as_json)
            }
            EngineAction::Upgrade { undo, keep, json: as_json } => {
                json = as_json;
                if undo { game_upgrade::undo(as_json) } else { game_upgrade::upgrade(keep, as_json) }
            }
            EngineAction::Pack { output, json: as_json } => {
                json = as_json;
                bundle::pack(output, as_json)
            }
        },
        Command::Setup { platform, accept_licenses, json: as_json } => {
            json = as_json;
            match platform {
                None => host::setup(accept_licenses, as_json).inspect(|code| {
                    if *code == 0 {
                        packs::offer_at_setup(as_json);
                    }
                }),
                Some(SetupPlatform::Android) => android::setup(accept_licenses, as_json),
                Some(SetupPlatform::Windows) => windows::setup(accept_licenses, as_json),
                Some(SetupPlatform::Linux) => linux::setup(as_json),
                Some(SetupPlatform::Jolt) => physics::setup_source(physics::PhysicsEngine::Jolt, as_json),
                Some(SetupPlatform::Physx) => physics::setup_source(physics::PhysicsEngine::Physx, as_json),
                Some(SetupPlatform::Sdl) => input::setup_sdl(as_json),
                Some(SetupPlatform::Recast) => input::setup_recast(as_json),
                Some(SetupPlatform::Web) => threejs::setup(as_json),
            }
        }
    };
    finish(result, json)
}

/// `1,2.5,-3` → [1.0, 2.5, -3.0].
fn parse_point(text: &str) -> Result<[f32; 3], String> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    let numbers: Vec<f32> = parts.iter().filter_map(|p| p.parse::<f32>().ok()).collect();
    match numbers[..] {
        [x, y, z] if parts.len() == 3 => Ok([x, y, z]),
        _ => Err(format!("`{text}` isn't a point: write three numbers, x,y,z (such as 0,8,-12)")),
    }
}

/// `1920x1080` → (1920, 1080).
fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let (width, height) = text.split_once(['x', 'X', '×']).ok_or("write the size as WIDTHxHEIGHT, such as 1280x720")?;
    let number = |n: &str| n.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or(format!("`{n}` isn't a size"));
    Ok((number(width)?, number(height)?))
}

/// A command run in a three.js game's folder: z3d's own commands for it (run, check, the web
/// build), None for the ones that work on any game (pictures, queries, the clock, input,
/// playtests), and a refusal for the ones only Z3D's engine has. None outside a three.js game.
fn threejs_command(command: &Command) -> Option<(engine::Result<u8>, bool)> {
    let project = threejs::current()?;
    let refuse = |what: &str, json: bool| -> Option<(engine::Result<u8>, bool)> {
        Some((
            Err(format!(
                "{what} is for Z3D games; this is a three.js game (its z3d.toml says engine = \"threejs\"). For three.js games z3d has: run, check, build --target web, shot, query, describe, set --live, pause, step, resume, press, click, nav, physics, cloth, playtest, profile, stop, skills, and terrain's commands on files (terrain new, generate, import, export, info, map); the game's own code is in src/."
            )),
            json,
        ))
    };
    match command {
        Command::Run { target, headless, json, .. } => match target {
            None | Some(Target::Web) => Some((threejs::run(&project, *headless, *json), *json)),
            Some(other) => Some((Err(format!("A three.js game runs in a browser: `z3d run` (not --target {}).", other.name())), *json)),
        },
        Command::Check { json } => Some((threejs::check(&project, *json), *json)),
        Command::Build { target: Target::Web, json, .. } => Some((threejs::build(&project, *json), *json)),
        Command::Build { target, json, .. } => Some((
            Err(format!(
                "A three.js game exports to the web only: `z3d build --target web`. Moving it to {} means rebuilding it as a Z3D game (ask the person first: it's a rewrite).",
                target.name()
            )),
            *json,
        )),
        Command::Set { live: false, json, .. } => Some((
            Err("A three.js game has no scene files to change: try a value with `z3d set --live <address> <target> <value>`, then change the code in src/.".into()),
            *json,
        )),
        Command::Playtest { exported: true, json, .. } => Some((
            Err("--exported is for Z3D games. A three.js game's export is checked by `z3d build --target web`.".into()),
            *json,
        )),
        Command::New { .. }
        | Command::Animate { .. }
        | Command::Shot { .. }
        | Command::Query { .. }
        | Command::Describe { .. }
        | Command::Set { .. }
        | Command::Pause { .. }
        | Command::Step { .. }
        | Command::Resume { .. }
        | Command::Press { .. }
        | Command::Click { .. }
        | Command::Nav { .. }
        | Command::Physics { .. }
        | Command::Cloth { .. }
        | Command::Playtest { .. }
        | Command::Open { .. }
        | Command::Profile { .. }
        | Command::Stop { .. }
        | Command::Call { .. }
        | Command::Skills { .. }
        | Command::Packs { .. }
        | Command::Pack { .. }
        | Command::Doctor { .. }
        | Command::Setup { .. }
        | Command::Toolchain { .. }
        | Command::Engine { .. }
        | Command::Upgrade { .. }
        | Command::Release { .. }
        | Command::Docs { .. }
        | Command::Connect(_)
        | Command::Disconnect(_)
        | Command::Connections(_)
        | Command::Zetta(_)
        | Command::Meshy(_)
        | Command::Tripo(_) => None,
        Command::Look { json, .. } => refuse("`z3d look`", *json),
        Command::Render { json, .. } => refuse("`z3d render`", *json),
        Command::Save { json, .. } | Command::Load { json, .. } | Command::Saves { json, .. } => refuse("Z3D's save games", *json),
        Command::Text { json, .. } => refuse("`z3d text`", *json),
        // A terrain's files are the same in both kinds of game: the commands on files work here
        // (in public/terrain/); sculpting and painting need Z3D's running engine.
        Command::Terrain {
            action: Some(TerrainCommand::New { .. } | TerrainCommand::Generate { .. } | TerrainCommand::Import { .. } | TerrainCommand::Export { .. } | TerrainCommand::Info | TerrainCommand::Map { .. } | TerrainCommand::PackTexture { .. }),
            ..
        } => None,
        Command::Terrain { json, .. } => Some((
            Err("Sculpting and painting live (`z3d terrain` with no command, at, raise, paint, hole, instances, save and the rest) need Z3D's engine running the game; this is a three.js game. Here `z3d terrain` works on the files in public/terrain/: new, generate, import, export, info and map. Change a recipe and generate again, or edit the terrain in a Z3D game and copy its folder over (the files are the same).".into()),
            *json,
        )),
        Command::Light { json, .. } => refuse("`z3d light`", *json),
        Command::Fx { json, .. } => refuse("`z3d fx`", *json),
        Command::Anim { json, .. } => refuse("`z3d anim`", *json),
        Command::Audio { json, .. } => refuse("`z3d audio`", *json),
        Command::Input { json, .. } => refuse("`z3d input`", *json),
        Command::Model { json, .. } => refuse("`z3d model`", *json),
        Command::Types { json, .. } => refuse("`z3d types`", *json),
        _ => refuse("This command", false),
    }
}

fn finish(result: engine::Result<u8>, json: bool) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            if json {
                run::emit(serde_json::json!({ "event": "error", "message": message }));
            } else {
                eprintln!("error: {message}");
            }
            ExitCode::FAILURE
        }
    }
}

fn link() -> engine::Result<()> {
    let cwd = env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let engine = Engine::for_game(&project.dir)?;
    let linked = project.link(&engine)?;
    println!(
        "{} {} to z3d_engine {} and Bevy {} ({} crates patched).",
        if linked.changed { "Linked" } else { "Already linked:" },
        project.name,
        engine.version,
        engine.bevy_version,
        linked.patched
    );
    println!("  Engine:    {}", engine.root.display());
    println!("  Bevy fork: {}", engine.bevy_fork.display());
    Ok(())
}

/// `z3d new --pack`: adds the packs to the game just made.
fn add_new_packs(path: &std::path::Path, names: &[String], code: u8) -> engine::Result<u8> {
    if names.is_empty() || code != 0 {
        return Ok(code);
    }
    let dir = path.canonicalize().map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    let project = Project::find(&dir)?;
    packs::add_to(&project, skills::Kind::of(&project.dir), names, None, false, false)
}

/// 2 for the looks that make 2D games, else 3.
fn dimensions_of(look: z3d_presets::Look) -> u8 {
    if look.is_2d() { 2 } else { 3 }
}

fn new_game(path: &std::path::Path, physics: Option<physics::PhysicsEngine>, look: z3d_presets::Look, raytracing: bool) -> engine::Result<()> {
    let created = new::create(path, physics, look, raytracing)?;
    println!(
        "Created {} at {}",
        created.project.name,
        created.project.dir.display()
    );
    println!(
        "Linked to z3d_engine {} and Bevy {} ({} crates patched).",
        created.engine.version, created.engine.bevy_version, created.patched_crates
    );
    match physics {
        Some(engine) => println!("Physics: {} (z3d.toml's [physics] picks it).", engine.name()),
        None => println!("No physics engine (add one in z3d.toml's [physics])."),
    }
    if raytracing && look.raytraces() {
        println!("Look: {}, with raytracing where the GPU can (z3d.toml's [render] picks them).", look.key());
    } else if raytracing {
        println!(
            "Look: {}, with raytracing = true; this look doesn't draw raytraced lighting (the realistic look does), so the game draws without it.",
            look.key()
        );
    } else {
        println!("Look: {} (z3d.toml's [render] picks it).", look.key());
    }
    println!(
        "Coding agents: AGENTS.md, z3d's skills and the game-making sets {} (in .agents/skills and .claude/skills).",
        skill_repo::default_sets(skills::Kind::Z3d).join(" and ")
    );
    if let Some(engine) = physics {
        physics::notices(&physics::PhysicsSettings { engine, ..Default::default() }, false);
        if matches!(engine, physics::PhysicsEngine::Jolt | physics::PhysicsEngine::Physx) {
            println!("The first build downloads {}'s source and compiles it, which takes a few minutes once.", engine.name());
        }
    }
    println!();
    println!("Next:");
    println!("  cd {}", path.display());
    println!("  z3d run");
    Ok(())
}

/// `z3d terrain`: the file commands run here; the rest are brush strokes and requests to the
/// running game.
fn terrain_command(action: Option<TerrainCommand>, which: Option<String>, json: bool) -> engine::Result<u8> {
    use serde_json::{Map, Value, json as j};
    let which_ref = which.as_deref();
    let stroke = |tool: &str, b: TerrainBrush, extra: Vec<(&str, Value)>| -> engine::Result<agent::TerrainAction> {
        let mut settings = Map::new();
        let mut put = |k: &str, v: Value| {
            if !v.is_null() {
                settings.insert(k.to_string(), v);
            }
        };
        put("size", j!(b.size));
        put("strength", j!(b.strength));
        put("falloff", j!(b.falloff));
        put("gamma", j!(b.gamma));
        put("brush", j!(b.brush));
        put("angle", j!(b.angle));
        put("spin", j!(b.spin));
        put("jitter", j!(b.jitter));
        put("repeat", j!(b.repeat));
        put("spacing", j!(b.spacing));
        put("seed", j!(b.seed));
        if let Some(slope) = &b.slope {
            let v: Vec<f32> = slope.split(',').filter_map(|n| n.trim().parse().ok()).collect();
            if v.len() != 2 {
                return Err(format!("--slope is min,max in degrees (like 0,30), not {slope}"));
            }
            put("slope", j!(v));
        }
        for (k, v) in extra {
            put(k, v);
        }
        let points = std::iter::once(b.at).chain(b.to).collect();
        Ok(agent::TerrainAction::Edit { tool: tool.to_string(), points, settings })
    };
    let mode = |erase: bool, smooth: bool| -> Value {
        if smooth {
            j!("smooth")
        } else if erase {
            j!("erase")
        } else {
            Value::Null
        }
    };
    let live = match action {
        None => agent::TerrainAction::Show,
        Some(TerrainCommand::At { place }) => agent::TerrainAction::At { place },
        Some(TerrainCommand::Raise { brush, no_new_regions }) => stroke("raise", brush, vec![("auto_regions", if no_new_regions { j!(false) } else { Value::Null })])?,
        Some(TerrainCommand::Lower { brush, no_new_regions }) => stroke("lower", brush, vec![("auto_regions", if no_new_regions { j!(false) } else { Value::Null })])?,
        Some(TerrainCommand::Smooth { brush }) => stroke("smooth", brush, vec![])?,
        Some(TerrainCommand::Flatten { brush, height }) => stroke("flatten", brush, vec![("height", j!(height))])?,
        Some(TerrainCommand::Height { brush, height }) => stroke("height", brush, vec![("height", j!(height))])?,
        Some(TerrainCommand::Slope { brush }) => {
            if brush.to.is_empty() {
                return Err("A slope goes between two points: `z3d terrain slope <x,z> --to <x,z>` (x,y,z to give their heights).".into());
            }
            stroke("slope", brush, vec![])?
        }
        Some(TerrainCommand::Paint { brush, texture, mode, uv_angle, uv_scale }) => stroke("paint", brush, vec![("texture", j!(texture)), ("mode", j!(mode)), ("uv_angle", j!(uv_angle)), ("uv_scale", j!(uv_scale))])?,
        Some(TerrainCommand::Color { brush, color, erase, smooth, on_texture }) => {
            let color = match color.as_deref() {
                None => Value::Null,
                Some(c) if c.starts_with('#') => j!(c),
                Some(c) => {
                    let v: Vec<f32> = c.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                    if v.len() != 3 {
                        return Err(format!("--color is r,g,b from 0 to 1 or #rrggbb, not {c}"));
                    }
                    j!(v)
                }
            };
            if color.is_null() && !erase && !smooth {
                return Err("Give the --color to paint (r,g,b from 0 to 1, or #rrggbb), or --erase or --smooth.".into());
            }
            stroke("color", brush, vec![("color", color), ("mode", mode(erase, smooth)), ("on_texture", j!(on_texture))])?
        }
        Some(TerrainCommand::Wetness { brush, wetness, erase, smooth, on_texture }) => stroke("wetness", brush, vec![("wetness", j!(wetness)), ("mode", mode(erase, smooth)), ("on_texture", j!(on_texture))])?,
        Some(TerrainCommand::Roughness { brush, roughness, erase, smooth, on_texture }) => {
            if roughness.is_none() && !erase && !smooth {
                return Err("Give the --roughness (-1 shiny to 1 rough), or --erase or --smooth.".into());
            }
            stroke("roughness", brush, vec![("roughness", j!(roughness)), ("mode", mode(erase, smooth)), ("on_texture", j!(on_texture))])?
        }
        Some(TerrainCommand::Hole { brush, erase }) => stroke("hole", brush, vec![("erase", j!(erase))])?,
        Some(TerrainCommand::Nav { brush, erase }) => stroke("navigation", brush, vec![("erase", j!(erase))])?,
        Some(TerrainCommand::Auto { brush, erase }) => stroke("auto", brush, vec![("erase", j!(erase))])?,
        Some(TerrainCommand::Instances { at, to, mesh, size, density, slope, scale, seed, erase }) => {
            let pair = |text: &Option<String>, what: &str| -> engine::Result<Value> {
                let Some(text) = text else { return Ok(Value::Null) };
                let v: Vec<f32> = text.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                if v.len() != 2 {
                    return Err(format!("--{what} is min,max, not {text}"));
                }
                Ok(j!(v))
            };
            let mut rules = Map::new();
            for (k, v) in [("slope_range", pair(&slope, "slope")?), ("scale", pair(&scale, "scale")?)] {
                if !v.is_null() {
                    rules.insert(k.to_string(), v);
                }
            }
            let mut settings = Map::new();
            let mesh = mesh.map(|m| m.parse::<u64>().map_or(j!(m), |n| j!(n)));
            for (k, v) in [("mesh", j!(mesh)), ("size", j!(size)), ("density", j!(density)), ("seed", j!(seed)), ("erase", j!(erase)), ("rules", Value::Object(rules))] {
                if !v.is_null() {
                    settings.insert(k.to_string(), v);
                }
            }
            agent::TerrainAction::Instances { points: std::iter::once(at).chain(to).collect(), settings }
        }
        Some(TerrainCommand::Undo) => agent::TerrainAction::Undo,
        Some(TerrainCommand::Redo) => agent::TerrainAction::Redo,
        Some(TerrainCommand::Save) => agent::TerrainAction::Save,
        Some(TerrainCommand::Region { action: TerrainRegionCommand::Add { place } }) => agent::TerrainAction::Region { add: true, place },
        Some(TerrainCommand::Region { action: TerrainRegionCommand::Remove { place } }) => agent::TerrainAction::Region { add: false, place },
        Some(TerrainCommand::New { name, size, region_size, spacing }) => return terrain::new(&terrain::project()?, &name, size, region_size, spacing, json),
        Some(TerrainCommand::Generate { name, seed, no_scatter }) => return terrain::generate(&terrain::project()?, name.as_deref().or(which_ref), seed, !no_scatter, json),
        Some(TerrainCommand::Import { file, scale, offset, at, raw_size }) => return terrain::import(&terrain::project()?, which_ref, &file, scale, offset, at.as_deref(), raw_size.as_deref(), json),
        Some(TerrainCommand::Export { file, map }) => return terrain::export(&terrain::project()?, which_ref, &file, map, json),
        Some(TerrainCommand::Info) => return terrain::info(&terrain::project()?, which_ref, json),
        Some(TerrainCommand::PackTexture { albedo, height, normal, roughness, normal_dx, smoothness, size, out }) => {
            let input = terrain::pack_texture::PackInput { albedo, height, normal, roughness, normal_dx, smoothness, size };
            return terrain::pack_texture::pack_texture(&input, &out, json);
        }
        Some(TerrainCommand::Map { kind, out, size }) => return terrain::picture(&terrain::project()?, which_ref, kind, out.as_deref(), size, json),
    };
    agent::terrain(live, which.map(|w| if w.contains('/') { w } else { format!("terrain/{w}") }), json)
}
