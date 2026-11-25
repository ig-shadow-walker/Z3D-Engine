//! Editing a scene file in place: each change replaces only the text it must, so comments,
//! order and formatting stay as the file had them, and a diff shows just the change.
//!
//! Entities are found by their `#Name`s, as a path from the file's root entity: `[]` is
//! the root, `["Enemies", "Boss"]` is the child `#Boss` of the root's child `#Enemies`.
//! Components are found by type name (`Transform`, or `bevy::prelude::Transform`).
//!
//! ```
//! let mut scene = z3d_bsn::Document::parse("#Level\nChildren [\n    #Cube\n    Score(1) // points\n]\n").unwrap();
//! scene.set_component(&["Cube"], "Score(5)").unwrap();
//! assert_eq!(scene.text(), "#Level\nChildren [\n    #Cube\n    Score(5) // points\n]\n");
//! ```

use crate::{Entity, Entry, Error, Span, Value, ValueKind, parse};

/// A scene file being edited.
#[derive(Clone, Debug)]
pub struct Document {
    source: String,
    root: Entity,
}

/// Something an edit couldn't do.
#[derive(Clone, Debug, PartialEq)]
pub struct EditError(pub String);

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EditError {}

type Result<T> = std::result::Result<T, EditError>;

impl Document {
    pub fn parse(source: &str) -> std::result::Result<Self, Error> {
        Ok(Document { source: source.to_string(), root: parse(source)? })
    }

    /// The file's text, with the edits made so far.
    pub fn text(&self) -> &str {
        &self.source
    }

    /// The file's root entity, as parsed.
    pub fn root(&self) -> &Entity {
        &self.root
    }

    /// The entity at `path` (names from the root).
    pub fn entity(&self, path: &[&str]) -> Result<&Entity> {
        let mut entity = &self.root;
        for (depth, name) in path.iter().enumerate() {
            let children: Vec<&Entity> = entity.related("Children").collect();
            let mut found: Vec<&&Entity> = children.iter().filter(|child| child.name() == Some(name)).collect();
            // An entity without a name is addressed by its position among its siblings, from 0.
            if found.is_empty() {
                if let Some(child) = name.parse::<usize>().ok().and_then(|i| children.get(i)) {
                    found.push(child);
                }
            }
            entity = match found.as_slice() {
                [one] => one,
                [] => {
                    let names: Vec<&str> = children.iter().filter_map(|c| c.name()).collect();
                    let place = if depth == 0 { "the root".to_string() } else { format!("`{}`", path[..depth].join("/")) };
                    return Err(EditError(format!(
                        "{place} has no child named `{name}`{}",
                        if names.is_empty() { String::new() } else { format!("; its named children are {}", quote_all(&names)) }
                    )));
                }
                _ => return Err(EditError(format!("several children are named `{name}`; give them different names"))),
            };
        }
        Ok(entity)
    }

    /// Sets a field of a component written with named fields, such as `Transform { ... }`.
    /// `field` can go into nested values: `["translation", "y"]`. A field that isn't
    /// written yet is added; the rest of the component is kept.
    pub fn set_field(&mut self, entity: &[&str], component: &str, field: &[&str], value: &str) -> Result<()> {
        parse_value(value)?;
        let target = self.entity(entity)?;
        let component_value = find_component(target, component)
            .ok_or_else(|| EditError(format!("`{}` has no `{component}` component", display_path(entity))))?;
        let (edit_span, replacement) = field_edit(&self.source, component_value, field, value)?;
        self.replace(edit_span, &replacement)
    }

    /// Sets a component: replaces the entry for a component of that type, or adds it after
    /// the entity's last component.
    pub fn set_component(&mut self, entity: &[&str], component: &str) -> Result<()> {
        let new = parse_component(component)?;
        let name = component_name(&new).ok_or_else(|| EditError(format!("`{component}` isn't a component")))?;
        let target = self.entity(entity)?;
        if let Some(existing) = find_component(target, &name) {
            let span = existing.span;
            return self.replace(span, component);
        }
        let (at, indent) = self.after_last_component(target);
        let insertion = format!("\n{indent}{component}");
        self.replace(Span::new(at, at), &insertion)
    }

    /// Removes a component from an entity, with its line when it's the only thing on it.
    pub fn remove_component(&mut self, entity: &[&str], component: &str) -> Result<()> {
        let target = self.entity(entity)?;
        let existing = find_component(target, component)
            .ok_or_else(|| EditError(format!("`{}` has no `{component}` component", display_path(entity))))?;
        let span = self.whole_lines(existing.span);
        self.replace(span, "")
    }

    /// Adds a child entity, written in BSN (such as `"#Coin\nTransform::from_xyz(1.0, 0.0, 0.0)"`),
    /// at the end of the entity's `Children [ ... ]`, which is made if needed.
    pub fn add_child(&mut self, parent: &[&str], child: &str) -> Result<()> {
        let parsed = parse(child).map_err(|e| EditError(format!("the new entity isn't valid: {}", e.message)))?;
        // Each part on its own line, as scene files are written.
        let lines: Vec<&str> = parsed.entries.iter().map(|entry| entry.span().text(child)).collect();
        let joined = lines.join("\n");
        let child = if lines.len() > 1 && !child.trim().contains('\n') { joined.as_str() } else { child };
        let target = self.entity(parent)?;
        let parent_indent = self.indent_of(target.span.start);
        let children = target.entries.iter().find_map(|entry| match entry {
            Entry::Related { relationship, entities, span } if relationship.last() == "Children" => Some((entities.clone(), *span)),
            _ => None,
        });
        match children {
            Some((entities, _)) if !entities.is_empty() => {
                let last = entities.last().expect("not empty");
                let indent = self.indent_of(last.span.start);
                let body = indent_lines(child, &indent);
                let insertion = format!("\n{indent}--\n{body}");
                self.replace(Span::new(last.span.end, last.span.end), &insertion)
            }
            Some((_, span)) => {
                // `Children []`: fill the empty list.
                let indent = format!("{parent_indent}    ");
                let replacement = format!("Children [\n{}\n{parent_indent}]", indent_lines(child, &indent));
                self.replace(span, &replacement)
            }
            None => {
                let (at, indent) = self.after_last_component(target);
                let inner = format!("{indent}    ");
                let insertion = format!("\n{indent}Children [\n{}\n{indent}]", indent_lines(child, &inner));
                self.replace(Span::new(at, at), &insertion)
            }
        }
    }

    /// Removes the entity at `path` (not the root), with its `--` separator.
    pub fn remove_entity(&mut self, path: &[&str]) -> Result<()> {
        let (name, parent_path) = path.split_last().ok_or_else(|| EditError("the root entity can't be removed".into()))?;
        let parent = self.entity(parent_path)?;
        let target = self.entity(path)?;
        let siblings: Vec<&Entity> = parent.related("Children").collect();
        let index = siblings.iter().position(|e| e.span == target.span).ok_or_else(|| EditError(format!("`{name}` wasn't found")))?;
        let span = if siblings.len() == 1 {
            self.whole_lines(target.span)
        } else if index + 1 < siblings.len() {
            // From this entity to the next one: its text and the `--` after it.
            Span::new(self.line_start(target.span.start), self.line_start(siblings[index + 1].span.start))
        } else {
            // The last one: from the end of the one before (dropping its `--`).
            Span::new(siblings[index - 1].span.end, target.span.end)
        };
        self.replace(span, "")
    }

    /// Replaces `span` with `text`, then reads the file again so the next edit sees it.
    fn replace(&mut self, span: Span, text: &str) -> Result<()> {
        let mut source = self.source.clone();
        source.replace_range(span.start..span.end, text);
        let root = parse(&source).map_err(|e| EditError(format!("the edit would make the file invalid: {}", e.message)))?;
        self.source = source;
        self.root = root;
        Ok(())
    }

    /// Where a new component goes: after the entity's last entry that isn't a list of
    /// related entities, and the indentation to use.
    fn after_last_component(&self, entity: &Entity) -> (usize, String) {
        let last = entity.entries.iter().rfind(|e| !matches!(e, Entry::Related { .. }));
        match last {
            Some(entry) => {
                let end = self.end_of_line_comment(entry.span().end);
                (end, self.indent_of(entry.span().start))
            }
            None => (entity.span.start, self.indent_of(entity.span.start)),
        }
    }

    /// `offset`, moved past a `// comment` that ends its line, so insertions go after it.
    fn end_of_line_comment(&self, offset: usize) -> usize {
        let rest = &self.source[offset..];
        let line_end = rest.find('\n').map_or(self.source.len(), |n| offset + n);
        let between = &self.source[offset..line_end];
        if between.trim_start().starts_with("//") { line_end } else { offset }
    }

    fn line_start(&self, offset: usize) -> usize {
        self.source[..offset].rfind('\n').map_or(0, |n| n + 1)
    }

    /// The whitespace at the start of `offset`'s line, when the line starts with this item.
    fn indent_of(&self, offset: usize) -> String {
        let start = self.line_start(offset);
        let before = &self.source[start..offset];
        if before.trim().is_empty() { before.to_string() } else { before.chars().take_while(|c| c.is_whitespace()).collect() }
    }

    /// `span` grown to whole lines (with a comment ending the last line) when nothing else
    /// is on them; otherwise `span` with the space before it.
    fn whole_lines(&self, span: Span) -> Span {
        let start = self.line_start(span.start);
        let end = self.end_of_line_comment(span.end);
        let line_end = self.source[end..].find('\n').map_or(self.source.len(), |n| end + n + 1);
        let before_blank = self.source[start..span.start].trim().is_empty();
        let after_blank = self.source[end..line_end].trim().is_empty();
        if before_blank && after_blank {
            Span::new(start, line_end)
        } else {
            let mut start = span.start;
            while start > 0 && self.source.as_bytes()[start - 1] == b' ' {
                start -= 1;
            }
            Span::new(start, span.end)
        }
    }
}

/// The span to change for `field` in `component`, and its new text.
fn field_edit(source: &str, component: &Value, field: &[&str], value: &str) -> Result<(Span, String)> {
    let (first, rest) = field.split_first().ok_or_else(|| EditError("which field?".into()))?;
    let ValueKind::Struct { fields, .. } = &component.kind else {
        return Err(EditError(format!(
            "`{}` isn't written with named fields here (`Type {{ field: value }}`), so set the whole component instead",
            component.span.text(source)
        )));
    };
    match fields.iter().find(|f| f.name == *first) {
        Some(existing) if rest.is_empty() => Ok((existing.value.span, value.to_string())),
        Some(existing) => match &existing.value.kind {
            ValueKind::Struct { .. } => field_edit(source, &existing.value, rest, value),
            _ => Err(EditError(format!("`{first}` isn't written with named fields here, so set it whole"))),
        },
        None => {
            // Not written yet: add it before the closing `}`, as `name: Type { rest: value }`
            // for a nested field.
            let new_value = rest.iter().rev().fold(value.to_string(), |inner, name| format!("{{ {name}: {inner} }}"));
            if !rest.is_empty() {
                return Err(EditError(format!("`{first}` isn't written yet; set it whole, such as `{first}: Type {new_value}`")));
            }
            let close = component.span.end - 1;
            let body = &source[component.span.start..close];
            let multiline = body.contains('\n');
            let text = match fields.last() {
                None => format!(" {first}: {value} "),
                Some(last) if multiline => {
                    let indent = {
                        let start = source[..last.name_span.start].rfind('\n').map_or(0, |n| n + 1);
                        source[start..last.name_span.start].to_string()
                    };
                    // After the last field's comma, if it has one, keeping that style.
                    let after = &source[last.value.span.end..close];
                    let trimmed = after.trim_start();
                    if trimmed.starts_with(',') {
                        let comma_at = last.value.span.end + (after.len() - trimmed.len()) + 1;
                        return Ok((Span::new(comma_at, comma_at), format!("\n{indent}{first}: {value},")));
                    }
                    return Ok((Span::new(last.value.span.end, last.value.span.end), format!(",\n{indent}{first}: {value}")));
                }
                Some(last) => {
                    let comma = if source[last.value.span.end..close].trim_start().starts_with(',') { "" } else { "," };
                    return Ok((Span::new(last.value.span.end, last.value.span.end), format!("{comma} {first}: {value}")));
                }
            };
            // `Type {}` with nothing in it.
            let open = body.rfind('{').map_or(close, |n| component.span.start + n + 1);
            Ok((Span::new(open, close), text))
        }
    }
}

/// The component entry for type `name` in `entity`: its last segment matches, ignoring
/// type parameters, or the whole path matches.
fn find_component<'a>(entity: &'a Entity, name: &str) -> Option<&'a Value> {
    let wanted = name.rsplit("::").next().unwrap_or(name);
    let wanted = wanted.split('<').next().unwrap_or(wanted);
    entity.entries.iter().rev().find_map(|entry| match entry {
        Entry::Component(value) => {
            let written = component_name(value)?;
            let last = written.rsplit("::").next().unwrap_or(&written);
            (last.split('<').next() == Some(wanted) || written == name).then_some(value)
        }
        _ => None,
    })
}

/// The type a component entry is for, as written: `Transform` for `Transform { ... }`,
/// `Transform::from_xyz(...)` or `Transform::from_xyz(...).looking_at(...)`; `Visibility`
/// for `Visibility::Hidden`.
pub fn component_name(value: &Value) -> Option<String> {
    match &value.kind {
        // `Type { ... }`, or an enum's variant with fields, `Collider::Circle { ... }`: the enum.
        ValueKind::Struct { path, .. } => match path.segments.as_slice() {
            [.., ty, _] if ty.starts_with(|c: char| c.is_ascii_uppercase()) => Some(ty.clone()),
            _ => Some(path.to_string()),
        },
        ValueKind::Path(path) | ValueKind::Call { path, .. } => {
            // `Type`, `Type(...)`, or `Type::constructor(...)` / `Enum::Variant`, whose type is
            // the segment before: names of types start with a capital letter, and so do
            // variants, so `Visibility::Hidden` is the enum `Visibility`.
            match path.segments.as_slice() {
                [only] => Some(only.clone()),
                [.., ty, _] => Some(ty.clone()),
                [] => None,
            }
        }
        ValueKind::Method { receiver, .. } => component_name(receiver),
        _ => None,
    }
}

/// A field's value, such as `5.0`, `"text"` or `Vec3 { x: 1.0 }`, checked by reading it as
/// a component's only argument.
pub fn parse_value(text: &str) -> Result<Value> {
    let wrapped = parse(&format!("Value({text})")).map_err(|e| EditError(format!("`{text}` isn't a valid value: {}", e.message)))?;
    match wrapped.entries.as_slice() {
        [Entry::Component(Value { kind: ValueKind::Call { args, .. }, .. })] if args.len() == 1 => Ok(args[0].clone()),
        _ => Err(EditError(format!("`{text}` isn't one value"))),
    }
}

/// A component entry, such as `Score(5)` or `Transform::from_xyz(0.0, 1.0, 0.0)`.
pub fn parse_component(text: &str) -> Result<Value> {
    let entity = parse(text).map_err(|e| EditError(format!("`{text}` isn't valid: {}", e.message)))?;
    match entity.entries.as_slice() {
        [Entry::Component(value)] => Ok(value.clone()),
        _ => Err(EditError(format!("`{text}` isn't one component"))),
    }
}

fn indent_lines(text: &str, indent: &str) -> String {
    text.trim().lines().map(|line| if line.trim().is_empty() { String::new() } else { format!("{indent}{}", line.trim_start()) }).collect::<Vec<_>>().join("\n")
}

fn display_path(path: &[&str]) -> String {
    if path.is_empty() { "the root entity".into() } else { path.join("/") }
}

fn quote_all(names: &[&str]) -> String {
    names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_component_a_value_is_for() {
        let name = |text: &str| component_name(&parse_component(text).unwrap());
        assert_eq!(name("Collider::Circle { radius: 30.0 }").as_deref(), Some("Collider"));
        assert_eq!(name("Transform { translation: Vec3::ZERO }").as_deref(), Some("Transform"));
        assert_eq!(name("Visibility::Hidden").as_deref(), Some("Visibility"));
        assert_eq!(name("Transform::from_xyz(1.0, 2.0, 3.0)").as_deref(), Some("Transform"));
        // Replaced in place, not added beside the old one.
        let mut doc = Document::parse("#Ghost\nCollider::Rectangle { half_size: Vec2::ONE }\n").unwrap();
        doc.set_component(&[], "Collider::Circle { radius: 30.0 }").unwrap();
        assert_eq!(doc.text(), "#Ghost\nCollider::Circle { radius: 30.0 }\n");
    }

    const SCENE: &str = "\
// The level.
#Level
Transform::from_xyz(0.0, 0.0, 0.0)
Children [
    #Cube
    Health { current: 10.0, max: 20.0 } // full at 20
    Score(1)
    Transform {
        translation: Vec3 { x: 1.0 },
        scale: Vec3::splat(2.0),
    }
    --
    #Light
    PointLight { intensity: 1000.0 }
]
";

    fn edited(edit: impl FnOnce(&mut Document) -> Result<()>) -> String {
        let mut document = Document::parse(SCENE).unwrap();
        edit(&mut document).unwrap();
        document.text().to_string()
    }

    /// The lines that differ between the original and `after`.
    fn changed_lines(after: &str) -> Vec<String> {
        let before: Vec<&str> = SCENE.lines().collect();
        let after: Vec<&str> = after.lines().collect();
        after.iter().filter(|line| !before.contains(line)).map(|l| l.to_string()).collect()
    }

    #[test]
    fn setting_a_field_changes_only_its_value() {
        let after = edited(|d| d.set_field(&["Cube"], "Health", &["current"], "15.0"));
        assert_eq!(changed_lines(&after), ["    Health { current: 15.0, max: 20.0 } // full at 20"]);
        let after = edited(|d| d.set_field(&["Cube"], "Transform", &["translation", "x"], "3.5"));
        assert_eq!(changed_lines(&after), ["        translation: Vec3 { x: 3.5 },"]);
    }

    #[test]
    fn missing_fields_are_added_in_the_same_style() {
        let after = edited(|d| d.set_field(&["Light"], "PointLight", &["range"], "20.0"));
        assert_eq!(changed_lines(&after), ["    PointLight { intensity: 1000.0, range: 20.0 }"]);
        let after = edited(|d| d.set_field(&["Cube"], "Transform", &["rotation"], "Quat::IDENTITY"));
        assert!(after.contains("        scale: Vec3::splat(2.0),\n        rotation: Quat::IDENTITY,\n    }"), "{after}");
        let after = edited(|d| d.set_field(&["Cube"], "Transform", &["translation", "y"], "1.0"));
        assert!(after.contains("translation: Vec3 { x: 1.0, y: 1.0 },"), "{after}");
    }

    #[test]
    fn components_are_replaced_added_and_removed() {
        let after = edited(|d| d.set_component(&["Cube"], "Score(9)"));
        assert_eq!(changed_lines(&after), ["    Score(9)"]);
        let after = edited(|d| d.set_component(&[], "Transform::from_xyz(0.0, 5.0, 0.0)"));
        assert_eq!(changed_lines(&after), ["Transform::from_xyz(0.0, 5.0, 0.0)"]);
        let after = edited(|d| d.set_component(&["Light"], "Visibility::Hidden"));
        assert!(after.contains("    PointLight { intensity: 1000.0 }\n    Visibility::Hidden\n]"), "{after}");
        let after = edited(|d| d.remove_component(&["Cube"], "Health"));
        assert!(!after.contains("Health") && !after.contains("full at 20"), "{after}");
        assert!(after.contains("    #Cube\n    Score(1)\n"), "{after}");
    }

    #[test]
    fn entities_are_added_and_removed() {
        let after = edited(|d| d.add_child(&[], "#Coin Score(5)"));
        assert!(after.contains("    PointLight { intensity: 1000.0 }\n    --\n    #Coin\n    Score(5)\n]"), "{after}");
        let after = edited(|d| d.add_child(&["Light"], "#Glow"));
        assert!(after.contains("    PointLight { intensity: 1000.0 }\n    Children [\n        #Glow\n    ]\n]"), "{after}");
        let after = edited(|d| d.remove_entity(&["Cube"]));
        assert!(after.contains("Children [\n    #Light\n"), "{after}");
        assert!(!after.contains("Cube"));
        let after = edited(|d| d.remove_entity(&["Light"]));
        assert!(after.ends_with("        scale: Vec3::splat(2.0),\n    }\n]\n"), "{after}");
        Document::parse(&after).unwrap();
    }

    #[test]
    fn mistakes_are_explained() {
        let mut document = Document::parse(SCENE).unwrap();
        let error = document.set_field(&["Cub"], "Health", &["current"], "1.0").unwrap_err();
        assert!(error.0.contains("no child named `Cub`") && error.0.contains("`Cube`"), "{error}");
        let error = document.set_field(&["Cube"], "Score", &["0"], "2").unwrap_err();
        assert!(error.0.contains("set the whole component"), "{error}");
        let error = document.set_component(&["Cube"], "Score(").unwrap_err();
        assert!(error.0.contains("isn't valid"), "{error}");
        let error = document.set_field(&["Cube"], "Health", &["current"], "1.0 2.0").unwrap_err();
        assert!(error.0.contains("isn't a valid value"), "{error}");
        assert_eq!(document.text(), SCENE, "failed edits change nothing");
    }
}
