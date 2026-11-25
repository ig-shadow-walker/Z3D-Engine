//! BSN (Bevy Scene Notation) scene files: reading them into a syntax tree that remembers
//! where everything is in the text.
//!
//! A `.bsn` file uses the syntax of Bevy's `bsn!` macro, limited to data: a file can't run
//! Rust code, so `{ expressions }`, closures, observers and `@scene()` functions are left
//! out (each is reported with an explanation). One file describes one entity, which can
//! have children:
//!
//! ```text
//! // The level.
//! #Level
//! Children [
//!     #Floor
//!     Mesh3d(Plane3d { half_size: Vec2 { x: 3.0, y: 3.0 } })
//!     --
//!     #Player
//!     :"prefabs/player.bsn"          // everything in that file, then these changes:
//!     Transform::from_xyz(0.0, 1.0, 0.0)
//!     Health(100)
//! ]
//! ```
//!
//! Turning the tree into entities is the engine's job (it knows the game's types); this
//! crate only reads the text, so the `z3d` command can check and edit scene files without
//! the engine. Every node keeps its [`Span`], so errors point at a line and column, and
//! edits can change one value without touching the rest of the file.

mod edit;
mod parse;
pub mod query;

pub use edit::{Document, EditError, component_name, parse_component, parse_value};
pub use parse::{parse, parse_query};

/// Where something is in the file: byte offsets, `start..end`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }

    /// The span covering both.
    pub fn to(self, other: Span) -> Span {
        Span { start: self.start.min(other.start), end: self.end.max(other.end) }
    }

    /// The text this span covers.
    pub fn text(self, source: &str) -> &str {
        &source[self.start..self.end]
    }
}

/// A line and column, both counted from 1 (columns in characters).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub line: usize,
    pub column: usize,
}

/// Where byte `offset` is in `source`. For many places in one file, [`Lines`] is faster.
pub fn location(source: &str, offset: usize) -> Location {
    let before = &source[..offset.min(source.len())];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    Location { line, column: before[line_start..].chars().count() + 1 }
}

/// Where each line of a file starts, for finding many places in it quickly.
#[derive(Clone, Debug, Default)]
pub struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub fn new(source: &str) -> Lines {
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Lines { starts }
    }

    /// Where byte `offset` is in `source` (the text these lines are from), as [`location`].
    pub fn location(&self, source: &str, offset: usize) -> Location {
        let offset = offset.min(source.len());
        let line = self.starts.partition_point(|&start| start <= offset);
        let line_start = self.starts[line - 1];
        Location { line, column: source[line_start..offset].chars().count() + 1 }
    }
}

/// Something a name refers to: `Transform`, `bevy::prelude::Transform`, `Visibility::Hidden`.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub segments: Vec<String>,
    pub span: Span,
}

impl Path {
    /// The last segment: `Hidden` in `Visibility::Hidden`.
    pub fn last(&self) -> &str {
        self.segments.last().map_or("", String::as_str)
    }
}

impl std::fmt::Display for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.segments.join("::"))
    }
}

/// One entity: the entries listed for it, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub entries: Vec<Entry>,
    pub span: Span,
}

impl Entity {
    /// The entity's `#Name`, if it has one.
    pub fn name(&self) -> Option<&str> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Name { name, .. } => Some(name.as_str()),
            _ => None,
        })
    }

    /// The entities listed under `relationship` (such as `Children`).
    pub fn related(&self, relationship: &str) -> impl Iterator<Item = &Entity> {
        self.entries
            .iter()
            .filter_map(move |entry| match entry {
                Entry::Related { relationship: r, entities, .. } if r.last() == relationship => Some(entities.iter()),
                _ => None,
            })
            .flatten()
    }
}

/// One thing listed for an entity.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// `#Player`: the entity's name (Bevy's `Name` component), which other entries can
    /// refer to.
    Name { name: String, span: Span },
    /// `:"prefabs/enemy.bsn"`: everything in another scene file, which the entries after it
    /// can change.
    Include { path: String, span: Span },
    /// A component: `Sword`, `Score(0)`, `Transform { translation: ... }`,
    /// `Visibility::Hidden`, or a constructor like `Transform::from_xyz(0.0, 1.0, 0.0)`.
    Component(Value),
    /// `Children [ ... -- ... ]`: entities related to this one.
    Related { relationship: Path, entities: Vec<Entity>, span: Span },
}

impl Entry {
    pub fn span(&self) -> Span {
        match self {
            Entry::Name { span, .. } | Entry::Include { span, .. } | Entry::Related { span, .. } => *span,
            Entry::Component(value) => value.span,
        }
    }
}

/// A value: a component, a field's value, or an argument.
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub kind: ValueKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ValueKind {
    Bool(bool),
    /// A whole number, kept as written so it can become any integer or float type.
    Integer(i128),
    Float(f64),
    /// Text, or an asset path where a field expects an asset.
    String(String),
    /// `#Player` used as a value: a reference to the entity with that name, or `#Level/Door`,
    /// to the entity at that path of names (for a name used more than once).
    EntityRef(String),
    /// A name on its own: a unit struct (`Sword`), an enum variant (`Visibility::Hidden`)
    /// or a constant (`Vec3::ZERO`).
    Path(Path),
    /// `Score(0)`, `Color::Srgba(...)` or a constructor call like `Vec3::new(1.0, 2.0, 3.0)`.
    Call { path: Path, args: Vec<Value> },
    /// `Transform { translation: ..., scale: ... }`: only the fields listed change.
    Struct { path: Path, fields: Vec<Field> },
    /// `(1.0, 2.0)`.
    Tuple(Vec<Value>),
    /// `[1, 2, 3]`.
    List(Vec<Value>),
    /// `value.method(args)`: a method applied to a value, such as
    /// `Transform::from_xyz(0.0, 1.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y)`.
    Method { receiver: Box<Value>, method: String, method_span: Span, args: Vec<Value> },
}

/// `name: value` inside `{ }`.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub name_span: Span,
    pub value: Value,
}

/// A problem in a scene file.
#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub message: String,
    pub span: Span,
    /// How to fix it, when there's something specific to say.
    pub help: Option<String>,
}

impl Error {
    pub fn new(message: impl Into<String>, span: Span) -> Self {
        Error { message: message.into(), span, help: None }
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// The error with its file, line and column, the way compilers print them:
    /// `scenes/main.bsn:4:9: expected ...`.
    pub fn display(&self, file: &str, source: &str) -> String {
        let at = location(source, self.span.start);
        let mut text = format!("{file}:{}:{}: {}", at.line, at.column, self.message);
        if let Some(help) = &self.help {
            text.push_str(&format!("\n  help: {help}"));
        }
        text
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_find_the_same_places_as_location() {
        let source = "#World\nChildren [\n    #Café  // ü\n\n    Transform::from_xyz(1.0, 2.0, 3.0)\n]";
        let lines = Lines::new(source);
        for (offset, _) in source.char_indices().chain([(source.len(), ' ')]) {
            assert_eq!(lines.location(source, offset), location(source, offset), "at byte {offset}");
        }
    }
}
