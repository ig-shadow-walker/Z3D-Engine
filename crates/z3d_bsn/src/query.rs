//! Queries: finding entities by what they have.
//!
//! ```text
//! Spin                                  has a Spin component
//! Health.current < 20                   a field compared: == != < <= > >=
//! Health.current < Health.max           with another field of the same entity
//! Visibility::Hidden                    an enum component with that variant
//! tag:enemy   prefab:enemy   name:Boss*  tags, the prefab used, the name (* matches anything)
//! in:Enemies                            under that entity (an address)
//! tag:enemy && (Health.current < 20 || !Shield)    && || ! (or and, or, not) and ( )
//! ```
//!
//! Values are written as in scene files. This module only reads queries; the engine runs
//! them on a game.

use crate::{Path, Span, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum Query {
    /// Every entity (an empty query).
    All,
    And(Box<Query>, Box<Query>),
    Or(Box<Query>, Box<Query>),
    Not(Box<Query>),
    Tag(String),
    Prefab(String),
    /// A name, where `*` matches any text.
    Name(String),
    /// Under the entity at this address.
    In(String),
    /// `Spin` (has the component) or `Visibility::Hidden` (an enum component's variant).
    Has(Path),
    /// `Health.current < 20`.
    Compare { component: Path, field: Vec<String>, op: Compare, value: Value, span: Span },
    /// `Health.current < Health.max`: two fields of the same entity.
    CompareFields { component: Path, field: Vec<String>, op: Compare, other: Path, other_field: Vec<String>, span: Span },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl Compare {
    pub fn symbol(self) -> &'static str {
        match self {
            Compare::Equal => "==",
            Compare::NotEqual => "!=",
            Compare::Less => "<",
            Compare::LessOrEqual => "<=",
            Compare::Greater => ">",
            Compare::GreaterOrEqual => ">=",
        }
    }
}

/// Whether `name` matches `pattern`, where `*` matches any text (including none).
pub fn matches_pattern(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let mut rest = name;
    for (index, part) in parts.iter().enumerate() {
        if index == 0 {
            let Some(after) = rest.strip_prefix(part) else { return false };
            rest = after;
        } else if index == parts.len() - 1 {
            return rest.ends_with(part);
        } else if let Some(at) = rest.find(part) {
            rest = &rest[at + part.len()..];
        } else {
            return false;
        }
    }
    true
}
