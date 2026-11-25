//! Tags: words attached to an entity, to find it by: `Tags(["enemy", "flying"])` in a scene
//! file, or `Tags::new(["enemy"])` in Rust. Any entity can have them, prefab or not, and
//! `z3d query` can find entities by them. Tags from a prefab and from the entity using it
//! add up.

use bevy::prelude::*;

#[derive(Component, Reflect, Default, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Tags(pub Vec<String>);

impl Tags {
    pub fn new<S: Into<String>>(tags: impl IntoIterator<Item = S>) -> Self {
        Tags(tags.into_iter().map(Into::into).collect())
    }

    pub fn has(&self, tag: &str) -> bool {
        self.0.iter().any(|t| t == tag)
    }

    /// Adds `tags` that aren't already here, keeping the order.
    pub fn extend(&mut self, tags: impl IntoIterator<Item = String>) {
        for tag in tags {
            if !self.has(&tag) {
                self.0.push(tag);
            }
        }
    }
}
