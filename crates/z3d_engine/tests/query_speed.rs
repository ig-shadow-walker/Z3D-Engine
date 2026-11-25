//! How long queries take on big worlds. Ignored by default (it's a measurement):
//! `cargo test -p z3d_engine --features agent --release --test query_speed -- --ignored --nocapture`

#![cfg(feature = "agent")]

use std::time::Instant;

use bevy::prelude::*;
use serde_json::json;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Health {
    current: f32,
    max: f32,
}

#[test]
#[ignore = "a measurement"]
fn query_speed() {
    for count in [1_000, 10_000, 100_000] {
        let mut world = World::new();
        world.init_resource::<AppTypeRegistry>();
        world.resource::<AppTypeRegistry>().write().register::<Health>();
        world.resource::<AppTypeRegistry>().write().register::<z3d_engine::Tags>();
        world.resource::<AppTypeRegistry>().write().register::<Name>();
        world.init_resource::<Assets<Mesh>>();
        for i in 0..count {
            let mut entity = world.spawn((Name::new(format!("Enemy{i}")), Transform::default(), Health { current: (i % 100) as f32, max: 100.0 }));
            if i % 10 == 0 {
                entity.insert(z3d_engine::Tags::new(["boss"]));
            }
        }
        for query in ["Health.current < 5", "tag:boss", "tag:boss && Health.current < 5", "name:Enemy99*"] {
            let start = Instant::now();
            let result = world
                .run_system_cached_with(z3d_engine::agent::query_system, Some(json!({ "query": query })))
                .unwrap()
                .unwrap();
            println!("{count:>7} entities  {query:<32} {:>4} found  {:>8.2} ms", result["count"], start.elapsed().as_secs_f64() * 1000.0);
        }
    }
}
