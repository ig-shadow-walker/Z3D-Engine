# Physics (three.js)

three.js draws; physics, when a game needs it, runs in its own world at a fixed step, and meshes
follow the bodies. Adapted from threejs-game-skills (MIT).

## Which

1. **Your own collisions:** arcade triggers, pickups, lanes, bullets, overlap tests, rails,
   runners, transform-driven racers, sphere and box dogfights. Anywhere authored feel matters
   more than simulation. No package; repeats exactly (z3d-threejs-gameplay's `touching`).
2. **Rapier** (`@dimforge/rapier3d-compat`, about 2 MB to download): the default for real physics:
   mini golf, pool, pinball, marble racers, physics puzzles, platformers, moving platforms, slopes,
   character controllers, stacks, destructible props, fast bodies needing continuous collision,
   sensor-heavy games. Rust compiled to WebAssembly: bodies, colliders, sensors, events, forces,
   damping, locked axes, sleeping.
3. **cannon-es**: plain JavaScript, for small rigid-body scenes where avoiding WebAssembly matters
   and collisions are simple.
4. Others (Jolt's web build, Ammo.js, Matter.js for 2D) only when there's a specific reason.

Adding a physics package is the person's call: ask first, with its download size. Never collide
against detailed meshes: primitives, compound shapes, convex hulls, simplified meshes for fixed
level geometry only, and explicit sensor volumes. Imported models get their own collision shapes.

## Rapier, on z3d's clock

After the person agrees: `npm install @dimforge/rapier3d-compat`. These samples need the package,
so z3d's skill check doesn't compile them; check them in the game with `z3d check`.

```ts rapier
import RAPIER from "@dimforge/rapier3d-compat";
import type { Game } from "../z3d";

export async function physics(game: Game) {
  await RAPIER.init();
  const world = new RAPIER.World({ x: 0, y: -9.81, z: 0 });
  // A fixed 1/60 s step from the game's clock: under z3d's paused clock each step is exactly
  // one; while playing, the clamp stops a stalled tab from spiralling.
  const step = 1 / 60;
  let carried = 0;
  game.each((time) => {
    carried += Math.min(time.delta, 0.1);
    while (carried >= step) {
      world.timestep = step;
      world.step();
      carried -= step;
    }
  });
  return world;
}
```

Bodies and colliders, and the one place meshes follow them:

```ts rapier
const body = world.createRigidBody(RAPIER.RigidBodyDesc.dynamic().setTranslation(0, 2, 0).setLinearDamping(0.25).setAngularDamping(0.5));
world.createCollider(RAPIER.ColliderDesc.ball(0.5).setRestitution(0.6).setFriction(0.4), body);

// In exactly one system, after the step:
const t = body.translation();
const r = body.rotation();
mesh.position.set(t.x, t.y, t.z);
mesh.quaternion.set(r.x, r.y, r.z, r.w);
```

Fast bodies need continuous collision (it costs; only where tunnelling is real):
`RAPIER.RigidBodyDesc.dynamic().setCcdEnabled(true)`. Sensors are silent without active events,
the most common trigger bug:

```ts rapier
const sensor = RAPIER.ColliderDesc.ball(1).setSensor(true).setActiveEvents(RAPIER.ActiveEvents.COLLISION_EVENTS);
```

## How it fits the game

- Physics lives in one module (`src/game/physics.ts`), never in drawing code.
- Things hold their body handles and remove them on restart (`world.removeRigidBody`), with the
  meshes (`dispose` from z3d's runtime).
- Order each tick: input → the fixed physics steps → game state and collisions → effects, camera
  and HUD → drawing (z3d's `Game` draws last).
- Kinematic bodies for moving platforms and scripted obstacles; sensors for pickups, goals, holes,
  portals, checkpoints, damage zones.
- Keep the physics state visible to z3d's tools: copy what playtests check (a ball's speed, a
  body's position) into a component each tick.

## Tuning

Units that match the scene's scale, named constants. Set friction, restitution, damping, mass or
density, gravity scale and collision groups on purpose.

- Balls (golf, pool, pinball): rolling damping, restitution, cushion bounce, hole capture, a top
  speed.
- Arcade vehicles: your own control code with collision response, not raw simulation.
- Characters: a capsule, locked rotations, kinematic movement, unless ragdolls are wanted.

## What goes wrong

Physics on the frame's varying delta (feels inconsistent, playtests differ) · meshes and bodies
synced in two places and drifting · bodies surviving a restart · detailed meshes as colliders
(slow or wrong) · fast projectiles tunnelling without continuous collision · sensors without
active events · kinematic platforms moved as meshes but not as bodies.

Report the engine, body and collider counts, the step, bodies with continuous collision,
sensors and collision groups.
