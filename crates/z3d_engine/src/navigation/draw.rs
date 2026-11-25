//! Drawing the navmesh over the game, with agents' paths and links (`NavDebug::show`).

use bevy::prelude::*;

use super::{AgentRun, NavAgentStatus, NavDebug, NavWorld};

/// Colours for plain ground and each area.
fn area_color(area: u8) -> Color {
    const COLORS: [Color; 6] = [
        Color::srgba(0.2, 0.8, 1.0, 0.7),
        Color::srgba(0.2, 0.4, 1.0, 0.8),
        Color::srgba(0.7, 0.5, 0.2, 0.8),
        Color::srgba(0.9, 0.3, 0.6, 0.8),
        Color::srgba(0.5, 0.9, 0.3, 0.8),
        Color::srgba(0.9, 0.9, 0.3, 0.8),
    ];
    COLORS[area as usize % COLORS.len()]
}

pub fn draw(mut gizmos: Gizmos, debug: Res<NavDebug>, mut world: ResMut<NavWorld>, agents: Query<&NavAgentStatus, With<AgentRun>>) {
    if !debug.show {
        return;
    }
    let world = &mut *world;
    let generation = world.generation;
    if world.draw_cache.as_ref().is_none_or(|(g, _)| *g != generation) {
        let tris = world.kinds.iter().map(|k| k.mesh.as_ref().map(|m| m.triangles()).unwrap_or_default()).collect();
        world.draw_cache = Some((generation, tris));
    }
    let lift = if world.config.two_d { 0.0 } else { 0.03 };
    let c = &world.config;
    // The first kind's mesh (others are the same places, eroded by their own size).
    if let Some((_, kinds)) = &world.draw_cache
        && let Some(tris) = kinds.first()
    {
        for (t, area) in tris {
            let p: Vec<Vec3> = t.iter().map(|v| c.from_recast(*v + Vec3::Y * lift, 0.5)).collect();
            let color = area_color(*area);
            gizmos.line(p[0], p[1], color);
            gizmos.line(p[1], p[2], color);
            gizmos.line(p[2], p[0], color);
        }
    }
    for status in &agents {
        let mut last = None;
        for p in &status.path {
            if let Some(l) = last {
                gizmos.line(l, *p, Color::srgb(1.0, 0.85, 0.2));
            }
            last = Some(*p);
        }
        if let Some(t) = status.target {
            gizmos.sphere(Isometry3d::from_translation(t), 0.15, Color::srgb(1.0, 0.3, 0.2));
        }
    }
}
