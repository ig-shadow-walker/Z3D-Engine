//! `z3d docs`: the engine's own documentation, read from its source.
//!
//! Games compile the engine from source, so its doc comments are always on this machine and
//! always match the engine the game builds with. This reads them without compiling anything:
//! a topic's module documentation, and each public type, function and constant with its doc
//! comment, its fields or variants, and its methods.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::engine::{Engine, Result};

/// A topic: a name, and the source files (or folders) it's read from, relative to the
/// engine's root. The first file's `//!` comment is the topic's own documentation.
pub struct Topic {
    pub name: &'static str,
    files: &'static [&'static str],
}

pub const TOPICS: &[Topic] = &[
    Topic { name: "engine", files: &["crates/z3d_engine/src/lib.rs"] },
    Topic { name: "animation", files: &["crates/z3d_engine/src/animation"] },
    Topic { name: "audio", files: &["crates/z3d_engine/src/audio"] },
    Topic { name: "cloth", files: &["crates/z3d_engine/src/cloth"] },
    Topic { name: "data", files: &["crates/z3d_engine/src/data.rs"] },
    Topic { name: "feel", files: &["crates/z3d_engine/src/feel.rs"] },
    Topic { name: "input", files: &["crates/z3d_engine/src/input"] },
    Topic { name: "light2d", files: &["crates/z3d_engine/src/light2d"] },
    Topic { name: "navigation", files: &["crates/z3d_engine/src/navigation"] },
    Topic { name: "terrain", files: &["crates/z3d_engine/src/terrain"] },
    Topic { name: "particles", files: &["crates/z3d_engine/src/particles"] },
    Topic {
        name: "physics",
        files: &["crates/z3d_physics/src/lib.rs", "crates/z3d_physics/src/joints.rs", "crates/z3d_physics/src/characters.rs", "crates/z3d_physics/src/mesh.rs"],
    },
    Topic { name: "presets", files: &["crates/z3d_presets/src/lib.rs", "crates/z3d_presets/src/looks.rs", "crates/z3d_presets/src/effects.rs", "crates/z3d_presets/src/shader.rs"] },
    Topic { name: "random", files: &["crates/z3d_engine/src/random.rs"] },
    Topic { name: "render", files: &["crates/z3d_engine/src/render"] },
    Topic { name: "safe_area", files: &["crates/z3d_engine/src/safe_area.rs"] },
    Topic { name: "saves", files: &["crates/z3d_engine/src/saves.rs"] },
    Topic { name: "scene", files: &["crates/z3d_engine/src/scene"] },
    Topic { name: "settings", files: &["crates/z3d_engine/src/settings.rs"] },
    Topic { name: "tags", files: &["crates/z3d_engine/src/tags.rs"] },
    Topic { name: "text", files: &["crates/z3d_engine/src/text.rs"] },
];

/// One documented item.
#[derive(Serialize, Clone)]
pub struct Item {
    /// `struct`, `enum`, `fn`, `trait`, `type`, `const`, `static`.
    pub kind: String,
    pub name: String,
    /// Its declaration, up to its body: `pub struct Light2d`, `pub fn light_at(world: &mut World, point: Vec2) -> Color`.
    pub signature: String,
    pub docs: String,
    /// Fields (structs) or variants (enums).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    /// Public methods and associated functions from its `impl` blocks.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<Member>,
    /// The file it's written in, relative to the engine's root, and the line.
    pub file: String,
    pub line: usize,
}

#[derive(Serialize, Clone)]
pub struct Member {
    pub signature: String,
    pub docs: String,
}

#[derive(Serialize)]
pub struct TopicDocs {
    pub topic: String,
    pub docs: String,
    pub items: Vec<Item>,
}

pub fn topic(name: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.name == name)
}

/// The engine root to read from: the engine of the game here, or z3d's own.
pub fn engine_root() -> Result<PathBuf> {
    Ok(Engine::here()?.root)
}

/// Reads one topic's documentation.
pub fn read(root: &Path, topic: &Topic) -> Result<TopicDocs> {
    let mut files = Vec::new();
    for entry in topic.files {
        let path = root.join(entry);
        if path.is_dir() {
            // mod.rs first: it holds the topic's own documentation.
            let mut found: Vec<PathBuf> = fs::read_dir(&path)
                .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "rs"))
                .collect();
            found.sort_by_key(|p| (p.file_name().is_none_or(|n| n != "mod.rs"), p.clone()));
            files.extend(found);
        } else {
            files.push(path);
        }
    }
    let mut docs = String::new();
    let mut items: Vec<Item> = Vec::new();
    let mut methods: Vec<(String, Vec<Member>)> = Vec::new();
    for (i, path) in files.iter().enumerate() {
        let source = fs::read_to_string(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let relative = path.strip_prefix(root).unwrap_or(path).display().to_string();
        let parsed = parse(&source, &relative);
        // The topic's own documentation, then each other file's (such as physics' characters
        // and joints), so "see the module docs" finds them.
        if i == 0 {
            docs = parsed.module_docs;
        } else if !parsed.module_docs.is_empty() {
            docs.push_str(&format!("\n\n### {}\n\n{}", relative.rsplit('/').next().unwrap_or(&relative).trim_end_matches(".rs"), parsed.module_docs));
        }
        let filter = visibility(path)?;
        items.extend(parsed.items.into_iter().filter(|item| filter.allows(&item.name)));
        methods.extend(parsed.methods);
    }
    // Methods written apart from their type (another file, or before it).
    for (owner, list) in methods {
        if let Some(item) = items.iter_mut().find(|item| item.name == owner) {
            item.methods.extend(list);
        }
    }
    Ok(TopicDocs { topic: topic.name.to_string(), docs, items })
}

/// Which of a file's public items a game can reach.
enum Filter {
    All,
    Names(Vec<String>),
}

impl Filter {
    fn allows(&self, name: &str) -> bool {
        match self {
            Filter::All => true,
            Filter::Names(names) => names.iter().any(|n| n == name),
        }
    }

    fn and(self, other: Filter) -> Filter {
        match (self, other) {
            (Filter::All, f) | (f, Filter::All) => f,
            (Filter::Names(a), Filter::Names(b)) => Filter::Names(a.into_iter().filter(|n| b.contains(n)).collect()),
        }
    }
}

/// What a parent module makes public of its module `name`: all of it (`pub mod name`, or
/// `pub use name::*`), or the names it re-exports (`pub use name::{A, B}`).
fn module_filter(parent: &str, name: &str) -> Filter {
    let code: String = parent.lines().map(code_of).collect::<Vec<_>>().join(" ");
    let mut names = Vec::new();
    for statement in code.split(';') {
        let statement = statement.split_whitespace().collect::<Vec<_>>().join(" ");
        let statement = statement.trim();
        // Attributes before it on the same statement (#[cfg(...)]).
        let statement = match statement.rfind(']') {
            Some(i) if statement.starts_with('#') || statement.contains("] pub ") => statement[i + 1..].trim(),
            _ => statement,
        };
        let statement = statement.rsplit("} ").next().unwrap_or(statement).trim();
        if statement == format!("pub mod {name}") {
            return Filter::All;
        }
        let Some(path) = statement.strip_prefix("pub use ") else { continue };
        let path = path.strip_prefix("self::").unwrap_or(path);
        let Some(rest) = path.strip_prefix(&format!("{name}::")) else { continue };
        let rest = rest.trim();
        if rest == "*" {
            return Filter::All;
        }
        let list = rest.trim_start_matches('{').trim_end_matches('}');
        for entry in list.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            // `Name as Other`: the name it's written under.
            let name = entry.split(" as ").next().unwrap_or(entry).rsplit("::").next().unwrap_or(entry).trim();
            if name == "*" {
                return Filter::All;
            }
            names.push(name.to_string());
        }
    }
    Filter::Names(names)
}

/// The items of a source file a game can reach, from the `pub mod` and `pub use` lines of
/// the modules above it (up to the crate's lib.rs).
fn visibility(path: &Path) -> Result<Filter> {
    let read = |p: &Path| fs::read_to_string(p).map_err(|e| format!("Couldn't read {}: {e}", p.display()));
    let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let dir = path.parent().unwrap_or(Path::new(""));
    if file == "lib.rs" {
        return Ok(Filter::All);
    }
    if file == "mod.rs" {
        // A folder module: what lib.rs (or the folder above) makes public of it.
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let above = dir.parent().unwrap_or(Path::new(""));
        let parent = if above.join("lib.rs").is_file() { above.join("lib.rs") } else { above.join("mod.rs") };
        return Ok(module_filter(&read(&parent)?, name));
    }
    let name = file.trim_end_matches(".rs");
    if dir.join("lib.rs").is_file() {
        return Ok(module_filter(&read(&dir.join("lib.rs"))?, name));
    }
    // A file in a folder module: public in its mod.rs, and the folder public above it.
    let mod_rs = dir.join("mod.rs");
    let own = module_filter(&read(&mod_rs)?, name);
    Ok(own.and(visibility(&mod_rs)?))
}

struct Parsed {
    module_docs: String,
    items: Vec<Item>,
    /// Methods whose type wasn't found in the same file: (type name, methods).
    methods: Vec<(String, Vec<Member>)>,
}

/// The part of a line that's code: without a `//` comment, string contents and char
/// literals (so their braces don't count).
fn code_of(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            if c == '\\' {
                chars.next();
            } else if c == '"' {
                in_string = false;
                out.push('"');
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push('"');
            }
            '/' if chars.peek() == Some(&'/') => break,
            '\'' => {
                // A char literal ('{', '\n') or a lifetime ('a).
                let rest: String = chars.clone().take(3).collect();
                if rest.starts_with('\\') {
                    // '\x'
                    for _ in 0..3 {
                        chars.next();
                    }
                } else if rest.chars().nth(1) == Some('\'') {
                    chars.next();
                    chars.next();
                } else {
                    out.push('\'');
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn depth_change(code: &str) -> i32 {
    code.chars().map(|c| match c {
        '{' => 1,
        '}' => -1,
        _ => 0,
    }).sum()
}

const KINDS: &[&str] = &["struct", "enum", "fn", "trait", "type", "const", "static", "union"];

/// `pub struct Name<T>` → ("struct", "Name"). Only plain `pub`, not `pub(crate)`.
fn declaration(code: &str) -> Option<(&'static str, String)> {
    let rest = code.trim_start().strip_prefix("pub ")?;
    let mut words = rest.split_whitespace().peekable();
    // Qualifiers before the kind.
    while let Some(word) = words.peek() {
        if ["const", "unsafe", "async", "extern"].contains(word) && words.clone().nth(1).is_some_and(|w| KINDS.contains(&w) || w.starts_with('"')) {
            words.next();
            if words.peek().is_some_and(|w| w.starts_with('"')) {
                words.next();
            }
        } else {
            break;
        }
    }
    let kind = words.next()?;
    let kind = KINDS.iter().find(|k| **k == kind)?;
    let name: String = words.next()?.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    (!name.is_empty()).then_some((kind, name))
}

/// An `impl` block's type: `impl<T> Foo<T> {` → Foo; trait impls (`impl X for Foo`) → None.
fn impl_owner(code: &str) -> Option<Option<String>> {
    let trimmed = code.trim_start();
    let rest = trimmed.strip_prefix("impl")?;
    if !(rest.starts_with(' ') || rest.starts_with('<')) {
        return None;
    }
    // Skip the impl's own generics.
    let mut rest = rest.trim_start();
    if rest.starts_with('<') {
        let mut depth = 0;
        let mut end = 0;
        for (i, c) in rest.char_indices() {
            match c {
                '<' => depth += 1,
                '>' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        rest = rest[end..].trim_start();
    }
    let head = rest.split('{').next().unwrap_or(rest);
    if head.split_whitespace().any(|w| w == "for") {
        return Some(None);
    }
    let name: String = head.trim().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    Some((!name.is_empty()).then_some(name))
}

fn join_docs(lines: &[String]) -> String {
    let text = lines.join("\n");
    // Rustdoc links read as their text: [`Foo`] as `Foo`, [the module's docs](self) as "the
    // module's docs".
    let text = plain_links(&text).replace("[`", "`").replace("`]", "`");
    text.trim().to_string()
}

/// `[text](target)` → `text`.
fn plain_links(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](").map(|i| open + i) else { break };
        let Some(end) = rest[close..].find(')').map(|i| close + i) else { break };
        // Only a link without brackets or line breaks inside its text.
        if rest[open + 1..close].contains(['[', '\n']) {
            out.push_str(&rest[..open + 1]);
            rest = &rest[open + 1..];
            continue;
        }
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// A signature on one line, without its body or trailing `{`, `;`, `,`.
fn clean_signature(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s = joined.as_str();
    if let Some(i) = s.find(" {") {
        // `pub struct Foo {` / `pub fn f() -> T {` (not braces inside the generics)
        s = &s[..i];
    }
    s.trim_end_matches(['{', ';', ',']).trim().replace("( ", "(").replace(" )", ")").replace(", )", ")")
}

fn parse(source: &str, file: &str) -> Parsed {
    let mut module_docs = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    let mut methods: Vec<(String, Vec<Member>)> = Vec::new();

    let mut depth = 0i32;
    let mut docs: Vec<String> = Vec::new();
    let mut hidden = false;
    let mut in_block_comment = false;
    // Open declarations: (depth inside them, what they are).
    let mut open: Vec<(i32, Open)> = Vec::new();
    // A declaration still being read over several lines: (start line, text, kind, name, depth).
    let mut pending: Option<(usize, String, &'static str, String, i32, Vec<String>)> = None;
    // A member (field, variant or method) being read over several lines.
    let mut attr_depth = 0i32;
    let lines: Vec<&str> = source.lines().collect();
    let mut module_docs_done = false;

    for (index, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if in_block_comment {
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if let Some(text) = trimmed.strip_prefix("//!") {
            if !module_docs_done && depth == 0 {
                module_docs.push(text.strip_prefix(' ').unwrap_or(text).to_string());
            }
            continue;
        }
        if !trimmed.is_empty() && depth == 0 {
            module_docs_done = true;
        }
        if trimmed.starts_with("/*") {
            if !trimmed.contains("*/") {
                in_block_comment = true;
            }
            continue;
        }
        if let Some(text) = trimmed.strip_prefix("///") {
            docs.push(text.strip_prefix(' ').unwrap_or(text).to_string());
            continue;
        }
        let code = code_of(raw);
        // Attributes, possibly over several lines.
        if attr_depth > 0 || trimmed.starts_with("#[") || trimmed.starts_with("#![") {
            if code.contains("doc(hidden)") {
                hidden = true;
            }
            attr_depth += code.chars().map(|c| match c {
                '[' => 1,
                ']' => -1,
                _ => 0,
            }).sum::<i32>();
            if attr_depth < 0 {
                attr_depth = 0;
            }
            continue;
        }
        if trimmed.starts_with("//") || trimmed.is_empty() {
            if trimmed.is_empty() {
                docs.clear();
                hidden = false;
            }
            continue;
        }

        // Continue a declaration read over several lines.
        if let Some((start, mut text, kind, name, at, item_docs)) = pending.take() {
            text.push(' ');
            text.push_str(code.trim());
            let ends = code.contains('{') || code.trim_end().ends_with(';') || (kind == "struct" && code.contains(");"));
            if ends {
                finish_decl(&mut items, &mut open, &mut methods, start, &text, kind, &name, at, item_docs, file, &code, depth);
                depth += depth_change(&code);
                close_open(&mut open, depth);
            } else {
                pending = Some((start, text, kind, name, at, item_docs));
            }
            continue;
        }

        let parent = open.last().map(|(_, o)| o);
        let item_docs = std::mem::take(&mut docs);
        let was_hidden = std::mem::replace(&mut hidden, false);

        match parent {
            None => {
                if let Some((kind, name)) = declaration(&code) {
                    if was_hidden {
                        depth += depth_change(&code);
                        if depth_change(&code) > 0 {
                            open.push((depth, Open::Other));
                        }
                        continue;
                    }
                    let ends = code.contains('{') || code.trim_end().ends_with(';') || code.contains(");");
                    if ends {
                        finish_decl(&mut items, &mut open, &mut methods, index + 1, code.trim(), kind, &name, depth, item_docs, file, &code, depth);
                    } else {
                        pending = Some((index + 1, code.trim().to_string(), kind, name, depth, item_docs));
                        continue;
                    }
                } else if let Some(owner) = impl_owner(&code) {
                    if code.contains('{') {
                        open.push((depth + 1, Open::Impl(owner)));
                    }
                } else if depth_change(&code) > 0 {
                    open.push((depth + 1, Open::Other));
                }
            }
            Some(Open::Item(at)) if open.last().is_some_and(|(d, _)| *d == depth) => {
                let at = *at;
                let item = &mut items[at];
                let member = code.trim();
                let is_member = match item.kind.as_str() {
                    "struct" => member.starts_with("pub ") && !member.starts_with("pub("),
                    "enum" => member.chars().next().is_some_and(|c| c.is_uppercase()),
                    "trait" => member.starts_with("fn ") || member.starts_with("type ") || member.starts_with("const "),
                    _ => false,
                };
                if is_member && !was_hidden {
                    item.members.push(Member { signature: clean_signature(member), docs: join_docs(&item_docs) });
                }
                if depth_change(&code) > 0 {
                    open.push((depth + depth_change(&code), Open::Other));
                }
            }
            Some(Open::Impl(owner)) if open.last().is_some_and(|(d, _)| *d == depth) => {
                let owner = owner.clone();
                let member = code.trim();
                if let (Some(owner), Some(("fn", _))) = (owner, declaration(member)) {
                    if !was_hidden {
                        // Read the whole signature, up to its body.
                        let mut signature = member.to_string();
                        let mut j = index;
                        while !code_of(lines[j]).contains('{') && !code_of(lines[j]).trim_end().ends_with(';') && j + 1 < lines.len() {
                            j += 1;
                            signature.push(' ');
                            signature.push_str(code_of(lines[j]).trim());
                        }
                        let entry = Member { signature: clean_signature(&signature), docs: join_docs(&item_docs) };
                        if let Some(item) = items.iter_mut().find(|i| i.name == owner) {
                            item.methods.push(entry);
                        } else if let Some((_, list)) = methods.iter_mut().find(|(n, _)| *n == owner) {
                            list.push(entry);
                        } else {
                            methods.push((owner, vec![entry]));
                        }
                    }
                }
                if depth_change(&code) > 0 {
                    open.push((depth + depth_change(&code), Open::Other));
                }
            }
            _ => {}
        }
        depth += depth_change(&code);
        close_open(&mut open, depth);
    }

    Parsed { module_docs: join_docs(&module_docs), items, methods }
}

/// A block the parser is inside of.
enum Open {
    /// A struct, enum or trait (its index in the items): its members are documented.
    Item(usize),
    /// An `impl` block, of this type (None: a trait's impl, not documented).
    Impl(Option<String>),
    /// Anything else (a function's body, a private module).
    Other,
}

fn close_open(open: &mut Vec<(i32, Open)>, depth: i32) {
    while open.last().is_some_and(|(d, _)| *d > depth) {
        open.pop();
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_decl(
    items: &mut Vec<Item>,
    open: &mut Vec<(i32, Open)>,
    methods: &mut Vec<(String, Vec<Member>)>,
    line: usize,
    text: &str,
    kind: &str,
    name: &str,
    _at: i32,
    docs: Vec<String>,
    file: &str,
    last_code: &str,
    depth: i32,
) {
    let mut signature = clean_signature(text);
    if kind == "const" || kind == "static" {
        if let Some(i) = signature.find(" = ") {
            signature.truncate(i);
        }
    }
    let mut item = Item {
        kind: kind.to_string(),
        name: name.to_string(),
        signature,
        docs: join_docs(&docs),
        members: Vec::new(),
        methods: Vec::new(),
        file: file.to_string(),
        line,
    };
    if let Some(i) = methods.iter().position(|(n, _)| n == name) {
        item.methods = methods.remove(i).1;
    }
    items.push(item);
    // A body that stays open: its members are read at the next depth. Functions' bodies are
    // skipped (Other).
    let change = depth_change(last_code);
    if change > 0 {
        let opened = depth + change;
        if ["struct", "enum", "trait"].contains(&kind) {
            open.push((opened, Open::Item(items.len() - 1)));
        } else {
            open.push((opened, Open::Other));
        }
    }
}

/// The first paragraph of some docs.
fn first_paragraph(docs: &str) -> &str {
    docs.split("\n\n").next().unwrap_or("").trim()
}

/// The first sentence, for lists.
fn first_sentence(docs: &str) -> String {
    let paragraph = first_paragraph(docs).replace('\n', " ");
    let bytes = paragraph.as_bytes();
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == b'.' && bytes[i + 1] == b' ' && bytes[i - 1] != b'.' {
            return paragraph[..=i].to_string();
        }
    }
    paragraph
}

fn indent(text: &str, by: &str) -> String {
    text.lines().map(|l| if l.is_empty() { String::new() } else { format!("{by}{l}") }).collect::<Vec<_>>().join("\n")
}

fn print_item(item: &Item) {
    println!("{}", item.signature);
    println!("  ({}:{})", item.file, item.line);
    if !item.docs.is_empty() {
        println!();
        println!("{}", indent(&item.docs, "  "));
    }
    let title = if item.kind == "enum" { "Variants" } else if item.kind == "trait" { "Items" } else { "Fields" };
    if !item.members.is_empty() {
        println!();
        println!("  {title}:");
        for member in &item.members {
            println!("    {}", member.signature);
            if !member.docs.is_empty() {
                println!("{}", indent(&member.docs, "        "));
            }
        }
    }
    if !item.methods.is_empty() {
        println!();
        println!("  Methods:");
        for method in &item.methods {
            println!("    {}", method.signature);
            if !method.docs.is_empty() {
                println!("{}", indent(&method.docs, "        "));
            }
        }
    }
}

/// `z3d docs [topic] [item]`.
pub fn command(topic_name: Option<&str>, item_name: Option<&str>, json: bool) -> Result<u8> {
    let root = engine_root()?;
    let Some(topic_name) = topic_name else {
        let mut list = Vec::new();
        for topic in TOPICS {
            let docs = read(&root, topic)?;
            list.push(serde_json::json!({ "topic": topic.name, "summary": first_sentence(&docs.docs), "items": docs.items.len() }));
        }
        if json {
            println!("{}", serde_json::json!({ "topics": list }));
        } else {
            println!("The engine's documentation, read from the engine this machine builds games with.");
            println!("`z3d docs <topic>` for a topic, `z3d docs <topic> <Item>` (or `z3d docs <Item>`) for one item.");
            println!();
            for entry in &list {
                println!("  {:<11} {}", entry["topic"].as_str().unwrap_or(""), entry["summary"].as_str().unwrap_or(""));
            }
        }
        return Ok(0);
    };

    // `z3d docs Light2d`: an item, looked up in every topic.
    let (topic, item_name) = match topic(topic_name) {
        Some(topic) => (Some(topic), item_name),
        None if item_name.is_none() => (None, Some(topic_name)),
        None => {
            let names: Vec<&str> = TOPICS.iter().map(|t| t.name).collect();
            return Err(format!("There's no topic `{topic_name}`. Topics: {}.", names.join(", ")));
        }
    };

    let Some(item_name) = item_name else {
        let topic = topic.expect("a topic when no item");
        let docs = read(&root, topic)?;
        if json {
            println!("{}", serde_json::to_string(&docs).map_err(|e| e.to_string())?);
            return Ok(0);
        }
        println!("# {}", topic.name);
        println!();
        if !docs.docs.is_empty() {
            println!("{}", docs.docs);
            println!();
        }
        println!("## Items (`z3d docs {} <Item>` for one in full)", topic.name);
        for item in &docs.items {
            println!();
            println!("{}", item.signature);
            let summary = first_paragraph(&item.docs);
            if !summary.is_empty() {
                println!("{}", indent(summary, "  "));
            }
        }
        return Ok(0);
    };

    let searched: Vec<&Topic> = match topic {
        Some(topic) => vec![topic],
        None => TOPICS.iter().collect(),
    };
    let mut found = Vec::new();
    let mut near = Vec::new();
    for topic in searched {
        for item in read(&root, topic)?.items {
            if item.name == item_name {
                found.push((topic.name, item));
            } else if item.name.eq_ignore_ascii_case(item_name) || item.name.to_ascii_lowercase().contains(&item_name.to_ascii_lowercase()) {
                near.push(format!("{} {}", topic.name, item.name));
            }
        }
    }
    if found.is_empty() {
        let mut message = match topic {
            Some(topic) => format!("The {} topic has no item `{item_name}`.", topic.name),
            None => format!("No topic or item is called `{item_name}`."),
        };
        if !near.is_empty() {
            near.truncate(12);
            message.push_str(&format!(" Close: {}.", near.join(", ")));
        } else {
            message.push_str(" `z3d docs` lists the topics; `z3d types <name>` lists the running game's types, Bevy's included.");
        }
        return Err(message);
    }
    if json {
        let items: Vec<_> = found.iter().map(|(t, i)| serde_json::json!({ "topic": t, "item": i })).collect();
        println!("{}", serde_json::json!({ "items": items }));
        return Ok(0);
    }
    for (i, (topic, item)) in found.iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("# {topic}");
        print_item(item);
    }
    Ok(0)
}
