# Z3D

Z3D is a game engine that AI coding agents can use on their own. An agent such as Claude Code or
Codex can build a game with it, play it, look at it, test it and export it, all through one
command: `z3d`. You can use the same command yourself.

It's built on [Bevy](https://bevy.org) and Rust, and it makes 2D and 3D games for computers,
phones and the web. It can also make [three.js](https://threejs.org) web games in TypeScript.

> **Early version.** Z3D is at 0.1, so things will still change between versions. A game stays on
> the engine version it was made with until you upgrade it.

## Install

**Mac or Linux:**

```bash
curl -fsSL https://github.com/ig-shadow-walker/Z3D-Engine/releases/latest/download/install.sh | sh
```

**Windows** (in PowerShell):

```powershell
irm https://github.com/ig-shadow-walker/Z3D-Engine/releases/latest/download/install.ps1 | iex
```

This installs `z3d` and everything it needs, including its own copy of Rust, into the `.z3d`
folder in your home folder. It also adds `z3d` to your PATH.

`z3d doctor` shows what your computer is ready for, and how to fix anything that's missing.

## Your first game

```bash
z3d new my-game
cd my-game
z3d run
```

You get a small scene: a turning cube, and a ball that drops onto the floor. The first build takes
a few minutes, because it compiles the engine. Later builds are much faster.

Now open the folder in your coding agent and ask for a game. Every new game comes with
instructions for agents (`AGENTS.md`, and skills in `.agents/skills/` and `.claude/skills/`), so
the agent already knows how to work with Z3D.

To choose how the game looks, add `--look pixel`, `hd2d`, `toon` or `realistic` (the default):

```bash
z3d new my-platformer --look pixel
```

## How agents work with it

What's in the world is written in scene files, as plain text:

```
#Cube
Mesh3d(Cuboid { half_size: Vec3 { x: 0.5, y: 0.5, z: 0.5 } })
MeshMaterial3d(Color::srgb(0.80, 0.82, 0.86))
Transform::from_xyz(0.0, 0.75, 0.0)
Spin { speed: 0.8 }
```

Behaviour is Rust code. While the game runs, an agent can search it like a database, change it and
see the result:

```bash
z3d query "Spin.speed > 0.5"     # find things by what they are or what values they have
z3d describe Cube                # everything about one of them
z3d set Cube Spin.speed 2.0      # change it in the scene file; the running game follows
z3d shot                         # take a picture of the game
z3d undo                         # take the change back
```

To prove that something works, an agent writes a playtest. It runs on a paused clock, so it gives
the same result every time:

```toml
# playtests/ball.toml
description = "The ball drops onto the floor and settles"

[[steps]]
seconds = 0.5

[[steps]]
expect = "name:Ball && LinearVelocity.y < -1.0"
message = "physics drops the ball"

[[steps]]
seconds = 4.0

[[steps]]
expect = "name:Ball && Transform.translation.y < 0.3"
message = "the ball rests on the floor"
```

```bash
z3d playtest playtests/ball.toml
```

`z3d --help` lists every command, and most can print JSON with `--json`.

## What's in the engine

| Area | What you get |
| --- | --- |
| **Looks** | Pixel art, crisp 2D, toon and realistic, or your own with custom effects and shaders. Quality adjusts to the device, and raytraced lighting is optional. |
| **Physics** | Jolt or PhysX in 3D, Rapier in 2D, with joints and a character controller. |
| **Animation** | State machines, blending, sprite sheets, tweens, inverse kinematics and retargeting. |
| **Making animations** | Walks, attacks and emotes for any character, posed by agents or by hand in a window in your browser, or brought in from FBX and glTF files. Finds and fixes skin weights that stretch or tear. |
| **Terrain** | Large landscapes, generated from a recipe or sculpted and painted in the running game. |
| **Cloth** | Capes, flags and curtains, plus clothing on characters dressed on Zetta 3D. |
| **Effects** | Particles on the CPU or GPU, and 2D lighting with soft shadows. |
| **Navigation** | Pathfinding, crowds, moving obstacles, jumps and ladders. |
| **Sound** | 3D sound, music with crossfades, and a mixer with effects. |
| **Input** | Keyboard, mouse, gamepads and touch, with local multiplayer and rebinding. |
| **Interface** | Menus and HUDs, with text in any script, including Arabic, Chinese and Japanese. |
| **Saves** | Save slots, autosave, and loading saves from older versions of the game. |

`z3d docs` shows the documentation for each part.

## Export

```bash
z3d build --target windows
```

| Platform | What you get | Build it on |
| --- | --- | --- |
| `windows` | `.exe` in a folder, and a `.zip` | Any computer |
| `linux` | A program in a folder, and a `.tar.gz` | Any computer |
| `android` | `.apk`, and `.aab` for Google Play | Any computer |
| `web` | A page for any web host (WebAssembly and WebGPU) | Any computer |
| `macos` | `.app` for Apple Silicon or Intel | A Mac |
| `ios` | `.app` for iPhone and iPad | A Mac with Xcode |

Z3D downloads each platform's tools the first time you need them. Android and Windows builds ask
you to accept Google's or Microsoft's licence first.

Most testing so far has been on Apple Silicon Macs, the iOS Simulator and Android. If something
doesn't work on your computer or device, please
[open an issue](https://github.com/ig-shadow-walker/Z3D-Engine/issues).

## Web games

There are two ways to make a game for the web:

- **three.js:** a TypeScript game with a small download that starts fast. It runs on the web only.
- **Z3D:** a bigger download, but the same game also runs on computers and phones.

```bash
z3d new my-web-game --target web --engine threejs
z3d new my-web-game --target web --engine z3d
```

three.js games need [Node.js](https://nodejs.org) 20.19 or later. They get their own versions of the physics,
cloth, terrain, navigation and effects, and agents run and test them with the same commands.

## Packs

Packs are optional add-ons. A game only includes the ones you add:

| Pack | What it adds |
| --- | --- |
| `elements` | 39 elemental spells, such as lightning, fire, water and ice |
| `spellbook` | 100 spell effects in 15 schools of magic |
| `terrain` | Ground textures, rocks and sculpting brushes, with a demo landscape |

```bash
z3d packs                  # see what's available
z3d pack add spellbook     # add one to the game in this folder
```

All three work in both Z3D and three.js games. You can also make your own: see
[Z3D-Engine-Packs](https://github.com/ig-shadow-walker/Z3D-Engine-Packs).

## Making 3D models

Agents can also make models, textures and pictures for your game with
[Zetta 3D](https://zetta3d.ai). This is optional, and paid steps show their price first:

```bash
z3d connect zetta
```

Meshy and Tripo work too, with your own API key (`z3d connect meshy`, `z3d connect tripo`). You can
always use your own glTF and FBX models.

## Making animations

Ask your agent for a move ("give the hero a spinning kick"), or make it yourself:

```bash
z3d animate new hero --model models/hero.glb   # start with a character in the game
z3d animate open hero                          # pose and edit it in a window in your browser
```

You and the agent work on the same animation: you see its changes as it makes them, and can undo them
or change them by hand. While a Z3D game runs, every change shows in it at once.

If a character's skin or clothes stretch, tear or follow the wrong bone, that's its skin weights:

```bash
z3d animate weights hero                       # what's wrong, in test poses and every animation
z3d animate do hero '{"op":"weights-fix"}'     # fix it, and keep only what moves better
```

The window's Weights tab shows them in colour, with a brush to paint them yourself.

## Upgrading

```bash
z3d upgrade            # get the newest z3d and its engine
z3d engine upgrade     # then move the game in this folder to that engine
```

The second command builds the game to check that it still works. `z3d engine upgrade --undo` takes
the game back.

## Building Z3D from source

You need Git, [Rust](https://rustup.rs) and a C++ compiler. The engine expects its Bevy fork in the
folder beside it, on the `dev` branch:

```bash
git clone https://github.com/ig-shadow-walker/Z3D-Engine.git
git clone -b dev https://github.com/ig-shadow-walker/ZettaBevy.git
cd Z3D-Engine
cargo build -p z3d_cli
```

This makes `target/debug/z3d`. New games made with it use the engine in this folder.

| Folder | What's in it |
| --- | --- |
| `crates/z3d_engine` | The engine: everything that ships inside a game |
| `crates/z3d_cli` | The `z3d` command |
| `crates/z3d_*` | Physics, scene files, looks and other parts of the engine |
| `templates` | What `z3d new` starts from, including the three.js runtime |
| `installer` | The install scripts |
| `benchmarks` | Speed tests |

Related repositories:

- [Z3D-Engine-Packs](https://github.com/ig-shadow-walker/Z3D-Engine-Packs): the official packs
- [agentSkils](https://github.com/ig-shadow-walker/agentSkils): the skills that teach agents to use Z3D
- [ZettaBevy](https://github.com/ig-shadow-walker/ZettaBevy): the Bevy fork

## License

Z3D is made by [Zetta 3D](https://zetta3d.ai) and released under the [MIT license](LICENSE).

It's built on other people's open-source work, which keeps its own licences:
[Bevy](https://github.com/bevyengine/bevy),
[Terrain3D](https://github.com/TokisanGames/Terrain3D) (the terrain is a port of it),
[Neko Animator](https://github.com/neko-legends/neko-animator) (`z3d animate`'s posing and retargeting come from it),
[Jolt Physics](https://github.com/jrouwe/JoltPhysics),
[PhysX](https://github.com/NVIDIA-Omniverse/PhysX),
[Rapier](https://github.com/dimforge/rapier),
[Recast](https://github.com/recastnavigation/recastnavigation),
[SDL](https://github.com/libsdl-org/SDL) and
[Kira](https://github.com/tesselode/kira).
