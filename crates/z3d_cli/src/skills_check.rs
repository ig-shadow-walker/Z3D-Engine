//! Checks the skills against the engine, so they can't silently go stale: every `z3d`
//! command they show parses with z3d's own command line (and its queries with z3d's query
//! parser), every type they name exists in the engine or Bevy (and its fields and variants,
//! for z3d's own types), every `z3d docs` topic and item exists, and every example file
//! (z3d.toml, playtests, scene files) is valid.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use clap::Parser;
use clap::error::ErrorKind;

use crate::skills::split_frontmatter;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// Words written in backticks that look like type names but aren't: key and button names,
/// file kinds and the like.
const NOT_TYPES: &[&str] = &[
    // Keys and buttons, as `z3d press` and bindings name them.
    "Space", "Enter", "Escape", "Shift", "Tab", "Up", "Down", "Left", "Right", "Backspace",
    "South", "East", "West", "North", "Start", "Select", "LeftTrigger", "RightTrigger",
    "LeftShoulder", "RightShoulder", "LeftStick", "RightStick", "DPadUp", "DPadDown",
    "DPadLeft", "DPadRight", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "ControlLeft",
    "ShiftLeft", "KeyW", "KeyA", "KeyS", "KeyD",
    // Platforms and tools.
    "Xcode", "Android", "Windows", "Linux", "macOS", "Metal", "Vulkan", "DirectX", "Rosetta",
    "PowerShell", "SmartScreen", "Gatekeeper", "TestFlight",
];

/// Every type name (and enum variant) in a folder of Rust source.
/// A skill in the skills repository, as the checks read it.
struct RepoText {
    name: String,
    /// In the repository's `threejs/` folder.
    threejs: bool,
    source: String,
    /// Its other Markdown files (path in its folder, text).
    texts: Vec<(String, String)>,
    /// Its other files (pictures).
    others: Vec<String>,
}

/// The skills repository's checkout beside the engine's (or `Z3D_SKILLS_DIR`). None there:
/// nothing to check (the test says so), unless `Z3D_REQUIRE_SKILLS_REPO` is set.
fn skills_checkout() -> Option<PathBuf> {
    let dir = std::env::var_os(crate::skill_repo::DIR_VAR)
        .map(PathBuf::from)
        .or_else(|| repo_root().parent().map(|p| p.join(crate::skill_repo::CHECKOUT)))
        .filter(|d| d.is_dir());
    if dir.is_none() {
        assert!(std::env::var_os("Z3D_REQUIRE_SKILLS_REPO").is_none(), "the skills repository's checkout isn't beside the engine's");
        eprintln!("skipped the skills: no checkout of {} beside the engine's", crate::skill_repo::REPOSITORY);
    }
    dir
}

/// Every z3d and three.js skill in the skills repository (z3d's own sets included). A skill
/// in both folders (`z3d-zetta`, the concept skills) is read once, from `z3d/`; the test checks
/// the two copies are the same.
fn repository_skills() -> Vec<RepoText> {
    let Some(dir) = skills_checkout() else { return Vec::new() };
    let mut out: Vec<RepoText> = Vec::new();
    for kind in [crate::skills::Kind::Z3d, crate::skills::Kind::Threejs] {
        let catalog = crate::skill_repo::read_catalog(&dir.join(crate::skill_repo::platform(kind)), String::new());
        for skill in catalog.skills {
            let source = fs::read_to_string(skill.dir.join("SKILL.md")).unwrap();
            let mut texts = Vec::new();
            let mut others = Vec::new();
            let mut stack = vec![skill.dir.clone()];
            while let Some(at) = stack.pop() {
                for entry in fs::read_dir(&at).unwrap().flatten() {
                    let path = entry.path();
                    let relative = path.strip_prefix(&skill.dir).unwrap().to_string_lossy().replace('\\', "/");
                    if entry.file_name().to_string_lossy().starts_with('.') {
                        continue;
                    } else if path.is_dir() {
                        stack.push(path);
                    } else if relative.ends_with(".md") && relative != "SKILL.md" {
                        texts.push((relative, fs::read_to_string(&path).unwrap()));
                    } else if relative != "SKILL.md" && relative != "skill.json" {
                        others.push(relative);
                    }
                }
            }
            texts.sort();
            others.sort();
            if let Some(first) = out.iter().find(|s| s.name == skill.id) {
                assert!(first.source == source && first.texts == texts && first.others == others, "{} differs between the repository's z3d/ and threejs/ folders", skill.id);
                continue;
            }
            out.push(RepoText { name: skill.id, threejs: kind == crate::skills::Kind::Threejs, source, texts, others });
        }
    }
    out
}

fn scan_types(dir: &Path, names: &mut HashSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let file = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !["target", ".git", "examples", "benches", "tests", "assets", "node_modules"].contains(&file.as_str()) {
                scan_types(&path, names);
            }
            continue;
        }
        if !file.ends_with(".rs") {
            continue;
        }
        let Ok(source) = fs::read_to_string(&path) else { continue };
        let mut in_enum: i32 = -1;
        let mut depth: i32 = 0;
        for line in source.lines() {
            let code = line.split("//").next().unwrap_or("");
            let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
            for pair in words.windows(2) {
                if ["struct", "enum", "trait", "type", "union"].contains(&pair[0]) {
                    names.insert(pair[1].to_string());
                }
                if pair[0] == "enum" {
                    in_enum = depth;
                }
            }
            // Variants: capitalised first words of lines one level inside an enum.
            if in_enum >= 0 && depth == in_enum + 1 {
                if let Some(first) = words.first() {
                    if first.chars().next().is_some_and(|c| c.is_uppercase()) && !code.trim_start().starts_with('#') {
                        names.insert(first.to_string());
                    }
                }
            }
            for c in code.chars() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth <= in_enum {
                            in_enum = -1;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn known_types() -> HashSet<String> {
    let root = repo_root();
    let mut names = HashSet::new();
    for krate in ["z3d_engine", "z3d_physics", "z3d_presets", "z3d_bsn"] {
        scan_types(&root.join("crates").join(krate).join("src"), &mut names);
    }
    // The template game's own (`Spin`).
    scan_types(&root.join("templates/game/src"), &mut names);
    let engine = crate::engine::Engine::find().expect("the engine checkout");
    scan_types(&engine.bevy_fork.join("crates"), &mut names);
    scan_types(&engine.bevy_fork.join("src"), &mut names);
    names
}

/// Splits a command line as a shell would (quotes, no expansions).
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// Checks one command: it parses with some value for each `<placeholder>`. None when fine.
fn check_command(line: &str) -> Option<String> {
    let line = line.trim();
    // Shell plumbing after the command (`| head`, `&&`, `2>&1`).
    let line = line.split(" | ").next().unwrap_or(line).split(" && ").next().unwrap_or(line).split(" 2>").next().unwrap_or(line).trim();
    let words = shell_words(line);
    let holes: Vec<usize> = words.iter().enumerate().filter(|(_, w)| w.contains('<') && w.contains('>')).map(|(i, _)| i).collect();
    const DUMMIES: &[&str] = &["1", "x", "1,2,3", "scenes/main.bsn", "run", "macos", "physics", "fire", "on"];
    let tries = DUMMIES.len().pow(holes.len() as u32).min(4096);
    let mut first_error = String::new();
    for attempt in 0..tries {
        let mut filled = words.clone();
        let mut n = attempt;
        for &hole in &holes {
            let dummy = DUMMIES[n % DUMMIES.len()];
            n /= DUMMIES.len();
            let word = &words[hole];
            let (start, end) = (word.find('<').unwrap(), word.rfind('>').unwrap());
            filled[hole] = format!("{}{dummy}{}", &word[..start], &word[end + 1..]);
        }
        match crate::Cli::try_parse_from(&filled) {
            Ok(cli) => {
                if let crate::Command::Query { query, .. } = &cli.command {
                    if holes.is_empty() {
                        if let Err(e) = z3d_bsn::parse_query(query) {
                            return Some(format!("`{line}`: the query doesn't parse: {}", e.display("query", query)));
                        }
                    }
                }
                return None;
            }
            Err(e) if matches!(
                e.kind(),
                ErrorKind::MissingRequiredArgument | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand | ErrorKind::DisplayHelp | ErrorKind::DisplayVersion | ErrorKind::MissingSubcommand
            ) =>
            {
                return None;
            }
            Err(e) => {
                if first_error.is_empty() {
                    first_error = e.to_string().lines().next().unwrap_or("").to_string();
                }
            }
        }
    }
    Some(format!("`{line}` isn't a z3d command: {first_error}"))
}

/// Inline code spans (outside fenced blocks), and fenced blocks as (language, first line, text).
fn markdown_parts(body: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut spans = Vec::new();
    let mut blocks = Vec::new();
    let mut fence: Option<(String, String)> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            match fence.take() {
                Some(block) => blocks.push(block),
                None => fence = Some((rest.trim().to_string(), String::new())),
            }
            continue;
        }
        if let Some((_, text)) = &mut fence {
            text.push_str(line);
            text.push('\n');
            continue;
        }
        let mut parts = line.split('`');
        parts.next();
        while let (Some(code), Some(_)) = (parts.next(), parts.next().or(Some(""))) {
            spans.push(code.to_string());
        }
    }
    (spans, blocks)
}

/// A temporary folder of its own.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("z3d-skills-check-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn check_block(language: &str, text: &str, problems: &mut Vec<String>) {
    let first = text.lines().next().unwrap_or("").trim();
    match language {
        "toml" => {
            if let Err(e) = text.parse::<toml::Table>() {
                problems.push(format!("a toml block ({first}) isn't valid TOML: {e}"));
                return;
            }
            if first == "# z3d.toml" && text.contains("engine = \"threejs\"") {
                // A three.js game's settings: z3d reads only these keys.
                let table: toml::Table = text.parse().unwrap();
                for key in table.keys() {
                    if !["engine", "app", "window", "web", "packs"].contains(&key.as_str()) {
                        problems.push(format!("a three.js game's z3d.toml has no `{key}` (it has engine, [app], [window], [web] and [packs])"));
                    }
                }
            } else if first == "# z3d.toml" {
                let dir = scratch("settings");
                fs::write(dir.join("z3d.toml"), text).unwrap();
                let table: toml::Table = text.parse().unwrap();
                if let Some(scene) = table.get("start_scene").and_then(|s| s.as_str()) {
                    let file = dir.join("assets").join(scene);
                    fs::create_dir_all(file.parent().unwrap()).unwrap();
                    fs::write(file, "").unwrap();
                }
                let project = crate::engine::Project { dir: dir.clone(), name: "check".into() };
                if let Err(e) = crate::settings::Settings::read(&project) {
                    problems.push(format!("a z3d.toml example isn't valid: {e}"));
                }
                let _ = fs::remove_dir_all(&dir);
            } else if first.starts_with("# playtests/") {
                let dir = scratch("playtest");
                let path = dir.join("test.toml");
                fs::write(&path, text).unwrap();
                if let Err(e) = crate::agent::playtest::Playtest::read(&path) {
                    problems.push(format!("the playtest example {first} isn't valid: {e}"));
                }
                let _ = fs::remove_dir_all(&dir);
            } else if let Some(key) = first.strip_prefix("# assets/looks/").and_then(|f| f.strip_suffix(".look.toml")) {
                // A look file: valid, and its settings work at every level (on a built-in base).
                let mut looks = z3d_presets::Looks::presets();
                let result = looks.add_file(key, text).and_then(|()| {
                    let base_is_built_in = looks.get(key).and_then(|l| l.base.clone()).is_none_or(|b| looks.get(&b).is_some_and(|l| l.preset));
                    if !base_is_built_in {
                        return Ok(());
                    }
                    let mut table = toml::Table::new();
                    table.insert("look".into(), toml::Value::String(key.into()));
                    z3d_presets::RenderConfig::from_table(&table, &looks).map(|_| ())
                });
                if let Err(e) = result {
                    problems.push(format!("the look file example {first} isn't valid: {e}"));
                }
            } else if !first.starts_with("# ") {
                problems.push(format!("a toml block doesn't start with `# <file>` saying which file it is (it starts `{first}`)"));
            }
        }
        "wgsl" => {
            // A look's shader: an image effect, or surface lighting (`fn shade`).
            let result = if text.contains("fn shade(") { z3d_presets::shader::check_surface(text) } else { z3d_presets::shader::check_effect(text) };
            if let Err(e) = result {
                problems.push(format!("a wgsl example ({first}) doesn't compile: {e}"));
            }
        }
        "bsn" => {
            // A whole scene file, or entities as they'd be written in a `Children [ ... ]` list.
            if let Err(e) = z3d_bsn::parse(text) {
                let as_children = format!("#Root\nChildren [\n{text}\n]\n");
                if z3d_bsn::parse(&as_children).is_err() {
                    problems.push(format!("a bsn block doesn't parse: {}", e.display("example", text)));
                }
            }
        }
        "bash" | "sh" | "shell" | "console" => {
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with("z3d ") {
                    if let Some(problem) = check_command(line) {
                        problems.push(problem);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Checks a skill's text (SKILL.md's body or a reference file): its commands, `z3d docs`
/// topics, type names and example blocks.
/// For a z3d-threejs skill (`threejs`), names in backticks are three.js's, which its
/// TypeScript samples check instead (see `threejs_samples_typecheck`).
fn check_body(body: &str, types: &HashSet<String>, topics: &[crate::docs::TopicDocs], z3d_items: &[&crate::docs::Item], threejs: bool, problems: &mut Vec<String>) {
    let (spans, blocks) = markdown_parts(body);
    for span in &spans {
        let span = span.trim();
        if span.starts_with("z3d ") {
            if let Some(problem) = check_command(span) {
                problems.push(problem);
            }
            // `z3d docs <topic> [<Item>]`.
            let words = shell_words(span);
            if words.get(1).map(String::as_str) == Some("docs") {
                if let Some(topic) = words.get(2).filter(|w| !w.contains('<')) {
                    let item = words.get(3).filter(|w| !w.contains('<'));
                    match crate::docs::topic(topic) {
                        Some(t) => {
                            if let Some(item) = item {
                                let docs = topics.iter().find(|d| d.topic == t.name).unwrap();
                                if !docs.items.iter().any(|i| &i.name == item) {
                                    problems.push(format!("`{span}`: the {topic} topic has no item {item}"));
                                }
                            }
                        }
                        None if item.is_none() => {
                            if !z3d_items.iter().any(|i| &i.name == topic) {
                                problems.push(format!("`{span}`: no topic or item is called {topic}"));
                            }
                        }
                        None => problems.push(format!("`{span}`: there's no topic {topic}")),
                    }
                }
            }
            continue;
        }
        if threejs {
            continue;
        }
        // File names (`Cargo.toml`, `Fox.glb`) aren't types.
        if span.rsplit_once('.').is_some_and(|(_, ext)| ["toml", "rs", "md", "bsn", "json", "png", "glb", "gltf", "ogg", "wav", "mp3", "ttf", "otf", "lock"].contains(&ext)) {
            continue;
        }
        // A type, or a type's field or variant: `Light2d`, `Light2d.radius`, `Visibility::Hidden`.
        let first = span.split(['.', ':', '<', '(', ' ', '{']).next().unwrap_or("");
        let looks_like_type = first.len() > 1
            && first.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && first.chars().all(|c| c.is_ascii_alphanumeric())
            && first.chars().any(|c| c.is_ascii_lowercase());
        if !looks_like_type || NOT_TYPES.contains(&first) {
            continue;
        }
        if !types.contains(first) {
            problems.push(format!("`{span}`: there's no type {first} in the engine or Bevy"));
            continue;
        }
        // Fields and variants of z3d's own types.
        let rest = &span[first.len()..];
        let member = if let Some(field) = rest.strip_prefix('.') {
            Some((field.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or(""), false))
        } else if let Some(variant) = rest.strip_prefix("::") {
            Some((variant.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or(""), true))
        } else {
            None
        };
        let Some((member, is_path)) = member else { continue };
        if member.is_empty() || (is_path && member.chars().next().is_some_and(|c| c.is_lowercase())) {
            // `Type::new(...)`: a function; methods aren't checked.
            continue;
        }
        let owners: Vec<&&crate::docs::Item> = z3d_items.iter().filter(|i| i.name == first).collect();
        if owners.is_empty() {
            continue;
        }
        let found = owners.iter().any(|item| {
            item.members.iter().any(|m| {
                let sig = m.signature.trim_start_matches("pub ");
                let name: String = sig.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                name == member
            }) || item.signature.contains(&format!("({member}")) // tuple newtypes: `.0`
                || member.chars().all(|c| c.is_ascii_digit())
        });
        if !found {
            problems.push(format!("`{span}`: {first} has no {} {member}", if is_path { "variant" } else { "field" }));
        }
    }
    for (language, text) in &blocks {
        check_block(language, text, problems);
    }
}

#[test]
fn skills_match_the_engine() {
    let root = repo_root();
    let types = known_types();
    let topics: Vec<crate::docs::TopicDocs> = crate::docs::TOPICS.iter().map(|t| crate::docs::read(&root, t).unwrap()).collect();
    let z3d_items: Vec<&crate::docs::Item> = topics.iter().flat_map(|t| t.items.iter()).collect();

    // Every skill in the skills repository: z3d's own (its engine sets) and the craft sets.
    let mut all_problems = Vec::new();
    let skills = repository_skills();
    if let Some(dir) = skills_checkout() {
        for kind in [crate::skills::Kind::Z3d, crate::skills::Kind::Threejs] {
            let catalog = crate::skill_repo::read_catalog(&dir.join(crate::skill_repo::platform(kind)), String::new());
            assert!(catalog.set(crate::skill_repo::engine_set(kind)).is_some_and(|s| s.skills.len() > 3), "the repository has z3d's skills for {kind:?}");
        }
    }
    for skill in &skills {
        let mut problems = Vec::new();
        let Some((front, body)) = split_frontmatter(&skill.source) else {
            all_problems.push(format!("{}: SKILL.md must start with `---` frontmatter (coding agents read its name and description)", skill.name));
            continue;
        };
        let front: serde_yaml_lite::Front = serde_yaml_lite::parse(front);
        if front.name.as_deref() != Some(skill.name.as_str()) {
            problems.push(format!("the frontmatter's name must be `{}`", skill.name));
        }
        match front.description.as_deref() {
            None | Some("") => problems.push("the frontmatter needs a description".into()),
            Some(d) if d.len() > 1024 => problems.push(format!("the description is {} characters; the limit is 1024", d.len())),
            _ => {}
        }
        if front.other.iter().any(|k| k == "metadata") {
            problems.push("the frontmatter can't have `metadata`: z3d adds it".into());
        }
        let threejs = skill.name.starts_with("z3d-threejs-") || (skill.threejs && !skill.name.starts_with("z3d-concept-"));
        check_body(body, &types, &topics, &z3d_items, threejs, &mut problems);

        // Its other files: SKILL.md (or another of its files) says when to read each, and their
        // text passes the same checks.
        for file in &skill.others {
            if !body.contains(file.as_str()) && !skill.texts.iter().any(|(_, t)| t.contains(file.rsplit('/').next().unwrap())) {
                problems.push(format!("nothing in the skill says what {file} is for"));
            }
        }
        for (file, text) in &skill.texts {
            if !body.contains(file.as_str()) && !skill.texts.iter().any(|(_, t)| t.contains(file.as_str())) {
                problems.push(format!("SKILL.md never points to {file} (say when to read it)"));
            }
            if text.starts_with("---") {
                problems.push(format!("{file} can't have frontmatter"));
            }
            let mut found = Vec::new();
            check_body(text, &types, &topics, &z3d_items, threejs, &mut found);
            problems.extend(found.into_iter().map(|p| format!("{file}: {p}")));
        }
        all_problems.extend(problems.into_iter().map(|p| format!("skills repository, {}: {p}", skill.name)));
    }

    // AGENTS.md's commands too.
    for kind in [crate::skills::Kind::Z3d, crate::skills::Kind::Threejs] {
        let agents = crate::skills::agents_file("Check", kind);
        let (spans, _) = markdown_parts(&agents);
        for span in spans.iter().filter(|s| s.starts_with("z3d ")) {
            if let Some(problem) = check_command(span) {
                all_problems.push(format!("AGENTS.md ({kind:?}): {problem}"));
            }
        }
    }

    assert!(all_problems.is_empty(), "The skills don't match the engine:\n  {}", all_problems.join("\n  "));
}

/// Every TypeScript sample (```ts blocks) in the z3d-threejs skills compiles against the
/// three.js the template pins, with z3d's runtime beside it, as a module in a game's
/// src/game/. Needs Node.js (the test says so and passes without it, unless
/// Z3D_REQUIRE_NODE is set); the template's packages are installed once into target/.
#[test]
fn threejs_samples_typecheck() {
    use std::process::Command;
    if Command::new("node").arg("--version").output().is_err() {
        assert!(std::env::var_os("Z3D_REQUIRE_NODE").is_none(), "Node.js isn't installed");
        eprintln!("skipped: the three.js samples need Node.js to be checked");
        return;
    }
    let root = repo_root();
    let dir = root.join("target").join("z3d-threejs-samples");
    let template = root.join("templates").join("threejs");
    let package = fs::read_to_string(template.join("package.json.tmpl")).unwrap().replace("{{name}}", "samples");
    fs::create_dir_all(&dir).unwrap();
    let package_path = dir.join("package.json");
    if fs::read_to_string(&package_path).ok().as_deref() != Some(package.as_str()) || !dir.join("node_modules/three").is_dir() {
        fs::write(&package_path, &package).unwrap();
        let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
        let status = Command::new(npm).args(["install", "--no-audit", "--no-fund"]).current_dir(&dir).status().expect("npm runs");
        assert!(status.success(), "npm install failed in {}", dir.display());
    }
    // The template's settings, without the unused-name errors samples would trip.
    let tsconfig = fs::read_to_string(template.join("tsconfig.json")).unwrap().replace("\"noUnusedLocals\": true", "\"noUnusedLocals\": false").replace("\"noUnusedParameters\": true", "\"noUnusedParameters\": false");
    fs::write(dir.join("tsconfig.json"), tsconfig).unwrap();
    let _ = fs::remove_dir_all(dir.join("src"));
    fs::create_dir_all(dir.join("src/game")).unwrap();
    fs::create_dir_all(dir.join("src/z3d")).unwrap();
    for (file, source) in crate::threejs::RUNTIME {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    // Packs' three.js code, where a game has it (src/packs/<name>/), and their skills' samples.
    let mut pack_texts: Vec<(String, String, String)> = Vec::new();
    for pack in repo_packs() {
        for (to, from) in pack.files(crate::skills::Kind::Threejs) {
            if to.starts_with("src/") {
                let path = dir.join(&to);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::copy(&from, path).unwrap();
            } else if to.starts_with(".agents/") && to.ends_with(".md") {
                let text = fs::read_to_string(&from).unwrap();
                let body = if to.ends_with("SKILL.md") { split_frontmatter(&text).map_or(String::new(), |(_, b)| b.to_string()) } else { text };
                let skill = to.split('/').nth(2).unwrap().to_string();
                pack_texts.push((skill, to.rsplit('/').next().unwrap().to_string(), body));
            }
        }
    }
    let mut samples: Vec<(String, String)> = Vec::new();
    for (skill, file, text) in &pack_texts {
        let (_, blocks) = markdown_parts(text);
        for (n, (_, code)) in blocks.iter().filter(|(l, _)| l == "ts" || l == "typescript").enumerate() {
            let name = format!("{skill}__{}__{}.ts", file.replace(['/', '.'], "_"), n + 1);
            fs::write(dir.join("src/game").join(&name), code).unwrap();
            samples.push((name, format!("{skill} {file}, TypeScript sample {}", n + 1)));
        }
    }
    // The skills repository's three.js skills (z3d's own included).
    let mut threejs_skills: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for skill in repository_skills().into_iter().filter(|s| s.threejs || s.name.starts_with("z3d-threejs-")) {
        let mut texts = vec![("SKILL.md".to_string(), split_frontmatter(&skill.source).map_or(String::new(), |(_, b)| b.to_string()))];
        texts.extend(skill.texts);
        threejs_skills.push((skill.name, texts));
    }
    for (skill_name, texts) in &threejs_skills {
        for (file, text) in texts {
            let (_, blocks) = markdown_parts(text);
            for (n, (language, code)) in blocks.iter().filter(|(l, _)| l == "ts" || l == "typescript").enumerate() {
                let _ = language;
                // A sample that names its file on its first line (`// src/game/systems/x/index.ts`)
                // is written there, so samples of several files import each other.
                let named = code.lines().next().map(str::trim).and_then(|l| l.strip_prefix("// ")).filter(|p| p.starts_with("src/game/") && p.ends_with(".ts") && !p.contains(' '));
                let name = match named {
                    Some(path) => path.trim_start_matches("src/game/").to_string(),
                    None => format!("{}__{}__{}.ts", skill_name, file.replace(['/', '.'], "_"), n + 1),
                };
                let path = dir.join("src/game").join(&name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, code).unwrap();
                samples.push((name, format!("{skill_name} {file}, TypeScript sample {}", n + 1)));
            }
        }
    }
    let npx = if cfg!(windows) { "npx.cmd" } else { "npx" };
    let output = Command::new(npx).args(["--no-install", "tsc", "--noEmit", "--pretty", "false"]).current_dir(&dir).output().expect("tsc runs");
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let problems: Vec<String> = text
        .lines()
        .filter(|l| l.contains("error TS"))
        .map(|line| {
            let named = samples.iter().find(|(file, _)| line.contains(file.as_str()));
            match named {
                Some((file, what)) => format!("{what}: {}", line.replace(&format!("src/game/{file}"), "line")),
                None => line.to_string(),
            }
        })
        .collect();
    assert!(problems.is_empty(), "The z3d-threejs skills' TypeScript doesn't compile ({} samples):\n  {}", samples.len(), problems.join("\n  "));
    assert!(output.status.success(), "tsc failed: {text}");
    // z3d's runtime and the packs' code compile under the template's own (strict) settings, as
    // in every game.
    let strict = fs::read_to_string(template.join("tsconfig.json")).unwrap().replace("\"include\": [\"src\"]", "\"include\": [\"src/z3d\", \"src/packs\"]");
    fs::write(dir.join("tsconfig.runtime.json"), strict).unwrap();
    let output = Command::new(npx).args(["--no-install", "tsc", "--noEmit", "--pretty", "false", "-p", "tsconfig.runtime.json"]).current_dir(&dir).output().expect("tsc runs");
    assert!(output.status.success(), "z3d's three.js runtime or a pack's code doesn't compile under the template's settings:\n{}", String::from_utf8_lossy(&output.stdout));
}

/// The official packs, from the packs repository's checkout beside the engine's (or
/// `Z3D_PACKS_DIR`). None there: nothing to check (the test says so), unless
/// `Z3D_REQUIRE_PACKS` is set.
fn repo_packs() -> Vec<crate::packs::Pack> {
    let Some(dir) = crate::packs::sources_dir() else {
        assert!(std::env::var_os("Z3D_REQUIRE_PACKS").is_none(), "the packs repository's checkout isn't beside the engine's");
        eprintln!("skipped the packs: no checkout of {} beside the engine's", crate::packs::REPOSITORY);
        return Vec::new();
    };
    let mut packs: Vec<crate::packs::Pack> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().join(crate::packs::MANIFEST).is_file())
        .map(|e| crate::packs::Pack::load(&e.path()).unwrap())
        .collect();
    packs.sort_by(|a, b| a.name().cmp(b.name()));
    packs
}

/// The packs' skills pass the same checks as z3d's own: frontmatter, commands, and (for Z3D
/// games) type names, which may also be the pack's own types.
#[test]
fn packs_skills_match_the_engine() {
    let root = repo_root();
    let topics: Vec<crate::docs::TopicDocs> = crate::docs::TOPICS.iter().map(|t| crate::docs::read(&root, t).unwrap()).collect();
    let z3d_items: Vec<&crate::docs::Item> = topics.iter().flat_map(|t| t.items.iter()).collect();
    let base = known_types();
    let mut all_problems = Vec::new();
    for pack in repo_packs() {
        let mut types = base.clone();
        if let Some(dir) = pack.crate_dir() {
            scan_types(&dir.join("src"), &mut types);
        }
        for kind in pack.engines() {
            let threejs = kind == crate::skills::Kind::Threejs;
            for (to, from) in pack.files(kind).into_iter().filter(|(to, _)| to.starts_with(".agents/") && to.ends_with(".md")) {
                let text = fs::read_to_string(&from).unwrap();
                let mut problems = Vec::new();
                let body = if to.ends_with("/SKILL.md") {
                    let Some((front, body)) = split_frontmatter(&text) else {
                        all_problems.push(format!("{to}: SKILL.md must start with `---` frontmatter"));
                        continue;
                    };
                    let front = serde_yaml_lite::parse(front);
                    match front.description.as_deref() {
                        None | Some("") => problems.push("the frontmatter needs a description".into()),
                        Some(d) if d.len() > 1024 => problems.push(format!("the description is {} characters; the limit is 1024", d.len())),
                        _ => {}
                    }
                    if front.other.iter().any(|k| k == "metadata") {
                        problems.push("the frontmatter can't have `metadata`".into());
                    }
                    body.to_string()
                } else {
                    text
                };
                check_body(&body, &types, &topics, &z3d_items, threejs, &mut problems);
                all_problems.extend(problems.into_iter().map(|p| format!("the {} pack, {}: {p}", pack.name(), to.trim_start_matches(".agents/skills/"))));
            }
        }
    }
    assert!(all_problems.is_empty(), "The packs' skills don't match the engine:\n  {}", all_problems.join("\n  "));
}

/// Just enough YAML for SKILL.md frontmatter: top-level `key: value` lines.
mod serde_yaml_lite {
    pub struct Front {
        pub name: Option<String>,
        pub description: Option<String>,
        pub other: Vec<String>,
    }

    pub fn parse(text: &str) -> Front {
        let mut front = Front { name: None, description: None, other: Vec::new() };
        for line in text.lines() {
            if line.starts_with(' ') || line.trim().is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once(':') else { continue };
            let value = value.trim().trim_matches('"').to_string();
            match key.trim() {
                "name" => front.name = Some(value),
                "description" => front.description = Some(value),
                other => front.other.push(other.to_string()),
            }
        }
        front
    }
}

#[test]
fn the_check_catches_mistakes() {
    assert!(check_command("z3d shot").is_none());
    assert!(check_command("z3d nav go <agent> <place>").is_none());
    assert!(check_command("z3d teleport Hero").is_some(), "an unknown command");
    assert!(check_command("z3d shot --colour").is_some(), "an unknown flag");
    assert!(check_command("z3d query \"Health.current <\"").is_some(), "a broken query");
    let mut problems = Vec::new();
    check_block("toml", "# z3d.toml\n[physics]\nengine = \"havok\"\n", &mut problems);
    check_block("toml", "# playtests/x.toml\n[[steps]]\nwait = 1\npress = \"Space\"\n", &mut problems);
    check_block("bsn", "#A\nTransform {\n", &mut problems);
    assert_eq!(problems.len(), 3, "{problems:?}");
    let types = known_types();
    assert!(types.contains("Light2d") && types.contains("Transform") && types.contains("Hidden") && !types.contains("Teleporter"));
}
