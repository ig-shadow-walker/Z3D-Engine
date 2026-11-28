---
name: z3d-pack-pulse
description: The pulse pack in a three.js game made with z3d - pulse() (an object's size swelling and shrinking, for pickups, beacons, heartbeats, things to notice) and ringBurst() (glowing rings that grow and fade, for a pickup or a spawn). Use when something should pulse, breathe or throb, or burst into rings.
---

# The pulse pack (three.js)

This game has the pulse pack (z3d.toml's `[packs]`): its code is in `src/packs/pulse/`, its
ring texture in `public/packs/pulse/`. `z3d pack info pulse` lists everything in it.

```ts
import * as THREE from "three/webgpu";
import type { Game } from "../z3d";
import { pulse, ringBurst, ringTexture } from "../packs/pulse";

export function beacon(game: Game) {
  const mesh = new THREE.Mesh(new THREE.SphereGeometry(0.3), new THREE.MeshStandardMaterial({ color: 0x33ccff }));
  mesh.position.set(0, 1, 0);
  game.scene.add(mesh);
  // 1.5 pulses a second, 20% bigger at the top.
  pulse(game, mesh, { speed: 1.5, amount: 0.2 });

  const rings = ringTexture();
  return () => ringBurst(game, mesh.position, rings);
}
```

- `pulse` returns its state (`speed`, `amount`, `phase`), which the object carries as its
  `Pulse` for z3d's tools: `z3d query Pulse`.
- It pulses around the size the object had when it began.
- Use it for what the player should notice (a pickup, the way out, a weak spot), slowly and
  sparingly: everything pulsing is the same as nothing pulsing.
- Both run on the game's clock: pictures with `z3d pause`, `z3d step 15`, `z3d shot` repeat.

Change the pack's files by copying them into your own (`src/game/`), so `z3d pack update` can
replace the pack's copies.
