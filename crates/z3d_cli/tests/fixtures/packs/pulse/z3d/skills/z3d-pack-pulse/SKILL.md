---
name: z3d-pack-pulse
description: The pulse pack in a z3d game - the Pulse component (an entity's size swelling and shrinking, for pickups, beacons, heartbeats, things to notice) and the ring-burst effect (glowing rings that grow and fade, for a pickup or a spawn). Use when something should pulse, breathe or throb, or burst into rings.
---

# The pulse pack

This game has the pulse pack (z3d.toml's `[packs]`). It adds the `Pulse` component and a ring
burst effect; `z3d pack info pulse` lists everything in it.

## Pulse

```bsn
#Beacon
Mesh3d(Sphere { radius: 0.3 })
MeshMaterial3d(Color::srgb(0.2, 0.8, 1.0))
Transform::from_xyz(0.0, 1.0, 0.0)
Pulse { speed: 1.5, amount: 0.2 }   // 1.5 pulses a second, 20% bigger at the top
```

- `speed`: pulses per second. `amount`: how far it swells (0.15 is 15% bigger).
- It pulses around the size the entity had when it began; change `Transform`'s scale and
  remove and re-add `Pulse` to pulse around a new size.
- `phase` is the seconds into the pulse: `z3d query "Pulse.phase > 1"`, or set it to start
  in step with another.
- Use it for what the player should notice (a pickup, the way out, a weak spot), slowly and
  sparingly: everything pulsing is the same as nothing pulsing.

## The ring burst

`assets/packs/pulse/fx/ring-burst.fx.toml` (a one-shot effect with the pack's ring texture):

```rust
commands.spawn((Particles::new("packs/pulse/fx/ring-burst.fx.toml").once(), Transform::from_translation(at)));
```

Or in a scene file: `Particles { file: "packs/pulse/fx/ring-burst.fx.toml" }`. Copy it to
change it (assets/fx/), so `z3d pack update` can replace the pack's own copy.

## Checking it

- `z3d query Pulse` lists what pulses; `z3d describe <entity>` shows its `Pulse`.
- Pictures through a pulse: `z3d pause`, then `z3d step 15` and `z3d shot` a few times.
