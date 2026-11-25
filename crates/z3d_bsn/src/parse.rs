//! Reading BSN text: a tokenizer, then a recursive parser over the tokens.

use crate::query::{Compare, Query};
use crate::{Entity, Entry, Error, Field, Path, Span, Value, ValueKind};

/// Reads a scene file: one entity, with its children.
pub fn parse(source: &str) -> Result<Entity, Error> {
    let tokens = tokenize(source)?;
    let mut parser = Parser { tokens, position: 0 };
    let entity = parser.entity()?;
    match parser.peek() {
        Token { kind: Kind::End, .. } => Ok(entity),
        Token { kind: Kind::DashDash, span } => Err(Error::new("a scene file describes one entity", *span)
            .with_help("list more entities as its children: `Children [ first -- second ]`")),
        other => Err(parser.unexpected(other.clone(), "a component, `#Name`, or `Children [ ... ]`")),
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Ident(String),
    Integer(i128),
    Float(f64),
    String(String),
    Hash,
    Colon,
    PathSeparator,
    At,
    Tilde,
    Pipe,
    Minus,
    DashDash,
    Dot,
    Comma,
    OpenParen,
    CloseParen,
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Less,
    Other(char),
    End,
}

#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    span: Span,
}

fn describe(kind: &Kind) -> String {
    match kind {
        Kind::Ident(name) => format!("`{name}`"),
        Kind::Integer(_) | Kind::Float(_) => "a number".into(),
        Kind::String(_) => "text in quotes".into(),
        Kind::End => "the end of the file".into(),
        Kind::Hash => "`#`".into(),
        Kind::Colon => "`:`".into(),
        Kind::PathSeparator => "`::`".into(),
        Kind::At => "`@`".into(),
        Kind::Tilde => "`~`".into(),
        Kind::Pipe => "`|`".into(),
        Kind::Minus => "`-`".into(),
        Kind::DashDash => "`--`".into(),
        Kind::Dot => "`.`".into(),
        Kind::Comma => "`,`".into(),
        Kind::OpenParen => "`(`".into(),
        Kind::CloseParen => "`)`".into(),
        Kind::OpenBrace => "`{`".into(),
        Kind::CloseBrace => "`}`".into(),
        Kind::OpenBracket => "`[`".into(),
        Kind::CloseBracket => "`]`".into(),
        Kind::Less => "`<`".into(),
        Kind::Other(c) => format!("`{c}`"),
    }
}

/// A token as text, for keeping type parameters as written.
fn describe_text(kind: &Kind) -> String {
    match kind {
        Kind::Ident(name) => name.clone(),
        Kind::PathSeparator => "::".into(),
        Kind::Comma => ", ".into(),
        Kind::Less => "<".into(),
        Kind::Other(c) => c.to_string(),
        Kind::Integer(n) => n.to_string(),
        _ => String::new(),
    }
}

fn tokenize(source: &str) -> Result<Vec<Token>, Error> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        // Whitespace and comments.
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if source[i..].starts_with("//") {
            i = source[i..].find('\n').map_or(bytes.len(), |n| i + n);
            continue;
        }
        if source[i..].starts_with("/*") {
            // Block comments nest, as in Rust.
            let mut depth = 0;
            loop {
                if source[i..].starts_with("/*") {
                    depth += 1;
                    i += 2;
                } else if source[i..].starts_with("*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else if i >= bytes.len() {
                    return Err(Error::new("this comment is never closed with `*/`", Span::new(start, start + 2)));
                } else {
                    i += source[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        let single = |kind: Kind| Token { kind, span: Span::new(start, start + 1) };
        let token = match c {
            b'#' => single(Kind::Hash),
            b'@' => single(Kind::At),
            b'~' => single(Kind::Tilde),
            b'|' => single(Kind::Pipe),
            b'.' => single(Kind::Dot),
            b',' => single(Kind::Comma),
            b'(' => single(Kind::OpenParen),
            b')' => single(Kind::CloseParen),
            b'{' => single(Kind::OpenBrace),
            b'}' => single(Kind::CloseBrace),
            b'[' => single(Kind::OpenBracket),
            b']' => single(Kind::CloseBracket),
            b'<' => single(Kind::Less),
            b':' if bytes.get(i + 1) == Some(&b':') => Token { kind: Kind::PathSeparator, span: Span::new(start, start + 2) },
            b':' => single(Kind::Colon),
            b'-' if bytes.get(i + 1) == Some(&b'-') => Token { kind: Kind::DashDash, span: Span::new(start, start + 2) },
            b'-' => single(Kind::Minus),
            b'"' => string(source, start)?,
            b'0'..=b'9' => number(source, start)?,
            c if c == b'_' || c.is_ascii_alphabetic() || c >= 0x80 => {
                let len = source[i..]
                    .char_indices()
                    .find(|(_, ch)| !(ch.is_alphanumeric() || *ch == '_'))
                    .map_or(source.len() - i, |(n, _)| n);
                Token { kind: Kind::Ident(source[i..i + len].to_string()), span: Span::new(start, start + len) }
            }
            _ => {
                let ch = source[i..].chars().next().unwrap_or('?');
                Token { kind: Kind::Other(ch), span: Span::new(start, start + ch.len_utf8()) }
            }
        };
        i = token.span.end;
        tokens.push(token);
    }
    tokens.push(Token { kind: Kind::End, span: Span::new(source.len(), source.len()) });
    Ok(tokens)
}

fn string(source: &str, start: usize) -> Result<Token, Error> {
    let mut text = String::new();
    let mut chars = source[start + 1..].char_indices();
    while let Some((offset, c)) = chars.next() {
        match c {
            '"' => return Ok(Token { kind: Kind::String(text), span: Span::new(start, start + 1 + offset + 1) }),
            '\\' => {
                let Some((escape_offset, escaped)) = chars.next() else { break };
                let at = Span::new(start + 1 + offset, start + 1 + escape_offset + escaped.len_utf8());
                text.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    '\\' => '\\',
                    '"' => '"',
                    '\'' => '\'',
                    'u' => {
                        let rest = &source[start + 1 + escape_offset + 1..];
                        let code = rest
                            .strip_prefix('{')
                            .and_then(|r| r.split_once('}'))
                            .and_then(|(hex, _)| u32::from_str_radix(hex, 16).ok())
                            .and_then(char::from_u32)
                            .ok_or_else(|| Error::new("`\\u` needs a character code like `\\u{e9}`", at))?;
                        let skip = rest.find('}').unwrap_or(0) + 1;
                        for _ in 0..rest[..skip].chars().count() {
                            chars.next();
                        }
                        code
                    }
                    other => return Err(Error::new(format!("`\\{other}` isn't an escape that text can use"), at)),
                });
            }
            c => text.push(c),
        }
    }
    Err(Error::new("this text is never closed with `\"`", Span::new(start, start + 1)))
}

fn number(source: &str, start: usize) -> Result<Token, Error> {
    let bytes = source.as_bytes();
    let mut i = start;
    let digits = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i].is_ascii_digit() || bytes[*i] == b'_') {
            *i += 1;
        }
    };
    let radix = match (bytes[start], bytes.get(start + 1)) {
        (b'0', Some(b'x')) => 16,
        (b'0', Some(b'b')) => 2,
        (b'0', Some(b'o')) => 8,
        _ => 10,
    };
    if radix != 10 {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
        let text: String = source[start + 2..i].chars().filter(|c| *c != '_').collect();
        let value = i128::from_str_radix(&text, radix)
            .map_err(|_| Error::new("this number isn't valid", Span::new(start, i)))?;
        return Ok(Token { kind: Kind::Integer(value), span: Span::new(start, i) });
    }
    digits(&mut i);
    let mut is_float = false;
    // `1.5` and `1.` are floats; in `1.max(2)` the dot starts a method.
    if bytes.get(i) == Some(&b'.') && !bytes.get(i + 1).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_' || *b == b'.') {
        is_float = true;
        i += 1;
        digits(&mut i);
    }
    if matches!(bytes.get(i), Some(b'e' | b'E'))
        && (bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
            || (matches!(bytes.get(i + 1), Some(b'+' | b'-')) && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)))
    {
        is_float = true;
        i += 2;
        digits(&mut i);
    }
    let number_end = i;
    // A Rust type suffix, such as `1.0f32` or `5u8`.
    let suffix_end = source[i..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(source.len(), |n| i + n);
    let suffix = &source[i..suffix_end];
    match suffix {
        "" => {}
        "f32" | "f64" => is_float = true,
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" if !is_float => {}
        _ => {
            return Err(Error::new(format!("`{suffix}` isn't a number type"), Span::new(number_end, suffix_end))
                .with_help("number types are written like `1.0f32` or `5u8`, or left out"));
        }
    }
    let text: String = source[start..number_end].chars().filter(|c| *c != '_').collect();
    let span = Span::new(start, suffix_end);
    let kind = if is_float {
        Kind::Float(text.parse().map_err(|_| Error::new("this number isn't valid", span))?)
    } else {
        Kind::Integer(text.parse().map_err(|_| Error::new("this number is too large", span))?)
    };
    Ok(Token { kind, span })
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.position]
    }

    fn peek_at(&self, ahead: usize) -> &Kind {
        &self.tokens[(self.position + ahead).min(self.tokens.len() - 1)].kind
    }

    fn next(&mut self) -> Token {
        let token = self.tokens[self.position].clone();
        if self.position < self.tokens.len() - 1 {
            self.position += 1;
        }
        token
    }

    fn eat(&mut self, kind: &Kind) -> Option<Token> {
        (self.peek().kind == *kind).then(|| self.next())
    }

    fn expect(&mut self, kind: &Kind, what: &str) -> Result<Token, Error> {
        match self.eat(kind) {
            Some(token) => Ok(token),
            None => Err(self.unexpected(self.peek().clone(), what)),
        }
    }

    fn unexpected(&self, token: Token, expected: &str) -> Error {
        Error::new(format!("expected {expected}, found {}", describe(&token.kind)), token.span)
    }

    /// The entries of one entity, up to `--`, `]` or the end of the file.
    fn entity(&mut self) -> Result<Entity, Error> {
        let start = self.peek().span.start;
        let mut entries = Vec::new();
        loop {
            let token = self.peek().clone();
            let entry = match &token.kind {
                Kind::End | Kind::DashDash | Kind::CloseBracket => break,
                Kind::Hash => {
                    self.next();
                    let name = self.next();
                    match name.kind {
                        Kind::Ident(name_text) => Entry::Name { name: name_text, span: token.span.to(name.span) },
                        other => return Err(self.unexpected(Token { kind: other, span: name.span }, "a name after `#`")),
                    }
                }
                Kind::Colon => {
                    self.next();
                    let path = self.next();
                    match path.kind {
                        Kind::String(path_text) => Entry::Include { path: path_text, span: token.span.to(path.span) },
                        _ => {
                            return Err(Error::new("only scene files can be included here", token.span.to(path.span))
                                .with_help("include a file with its path in quotes: `:\"prefabs/enemy.bsn\"`"));
                        }
                    }
                }
                Kind::At => {
                    return Err(Error::new("`@` includes a scene made by Rust code, which a scene file can't run", token.span)
                        .with_help("include another scene file instead: `:\"prefabs/enemy.bsn\"`"));
                }
                Kind::Tilde => {
                    return Err(Error::new("`~` templates are Rust code, which a scene file can't run", token.span)
                        .with_help("list the component itself, such as `Transform { ... }`"));
                }
                Kind::OpenBrace => return Err(rust_code(token.span)),
                Kind::Ident(name) if matches!(name.as_str(), "on" | "template" | "template_value") && *self.peek_at(1) == Kind::OpenParen => {
                    return Err(Error::new(format!("`{name}(...)` runs Rust code, which a scene file can't"), token.span)
                        .with_help("add behaviour in Rust, with systems that act on this entity's components"));
                }
                Kind::Ident(_) => {
                    let path = self.path()?;
                    if self.peek().kind == Kind::OpenBracket {
                        let open = self.next();
                        let mut entities = vec![self.entity()?];
                        while self.eat(&Kind::DashDash).is_some() {
                            entities.push(self.entity()?);
                        }
                        let close = self.expect(&Kind::CloseBracket, "`--` or `]`").map_err(|e| {
                            if e.span.start == self.peek().span.start && self.peek().kind == Kind::End {
                                Error::new("this list is never closed with `]`", open.span)
                            } else {
                                e
                            }
                        })?;
                        // An empty `Children []` lists no entities.
                        entities.retain(|entity| !entity.entries.is_empty());
                        Entry::Related { span: path.span.to(close.span), relationship: path, entities }
                    } else {
                        Entry::Component(self.after_path(path)?)
                    }
                }
                _ => return Err(self.unexpected(token, "a component, `#Name`, or `Children [ ... ]`")),
            };
            entries.push(entry);
        }
        let end = entries.last().map_or(start, |entry| entry.span().end);
        Ok(Entity { entries, span: Span::new(start, end.max(start)) })
    }

    /// `Name` or `a::b::Name`.
    fn path(&mut self) -> Result<Path, Error> {
        let first = self.next();
        let Kind::Ident(name) = first.kind else {
            return Err(self.unexpected(first, "a name"));
        };
        let mut segments = vec![name];
        let mut span = first.span;
        while self.peek().kind == Kind::PathSeparator {
            self.next();
            let segment = self.next();
            match segment.kind {
                Kind::Ident(name) => {
                    segments.push(name);
                    span = span.to(segment.span);
                }
                other => return Err(self.unexpected(Token { kind: other, span: segment.span }, "a name after `::`")),
            }
        }
        // Type parameters, as in `MeshMaterial3d<MyMaterial>`: kept as part of the last
        // segment, without spaces, the way Bevy writes type names.
        if self.peek().kind == Kind::Less {
            let mut depth = 0;
            let mut text = String::new();
            loop {
                let token = self.next();
                match &token.kind {
                    Kind::Less => depth += 1,
                    Kind::Other('>') => depth -= 1,
                    Kind::End => return Err(Error::new("`<` is never closed with `>`", span)),
                    _ => {}
                }
                text.push_str(&describe_text(&token.kind));
                span = span.to(token.span);
                if depth == 0 {
                    break;
                }
            }
            if let Some(last) = segments.last_mut() {
                last.push_str(&text);
            }
        }
        Ok(Path { segments, span })
    }

    /// What can follow a name: `(args)`, `{ fields }`, or nothing, then `.method(args)`s.
    fn after_path(&mut self, path: Path) -> Result<Value, Error> {
        let value = match self.peek().kind {
            Kind::OpenParen => {
                let (args, close) = self.arguments()?;
                Value { span: path.span.to(close), kind: ValueKind::Call { path, args } }
            }
            Kind::OpenBrace => {
                self.next();
                let mut fields = Vec::new();
                let close = loop {
                    if let Some(close) = self.eat(&Kind::CloseBrace) {
                        break close.span;
                    }
                    let name = self.next();
                    let (name_text, name_span) = match name.kind {
                        Kind::Ident(text) => (text, name.span),
                        Kind::Dot if self.peek().kind == Kind::Dot => {
                            return Err(Error::new("`..` isn't needed in scene files", name.span)
                                .with_help("fields that aren't listed keep their values"));
                        }
                        Kind::At => {
                            return Err(Error::new("`@` properties pass values to Rust code, which a scene file can't run", name.span));
                        }
                        Kind::End => return Err(Error::new("these fields are never closed with `}`", path.span)),
                        other => return Err(self.unexpected(Token { kind: other, span: name.span }, "a field name or `}`")),
                    };
                    if self.eat(&Kind::Colon).is_none() {
                        return Err(Error::new(format!("`{name_text}` needs a value"), name_span)
                            .with_help(format!("write `{name_text}: value`")));
                    }
                    let value = self.value()?;
                    fields.push(Field { name: name_text, name_span, value });
                    if self.eat(&Kind::Comma).is_none() && self.peek().kind != Kind::CloseBrace {
                        return Err(self.unexpected(self.peek().clone(), "`,` or `}`"));
                    }
                };
                Value { span: path.span.to(close), kind: ValueKind::Struct { path, fields } }
            }
            _ => Value { span: path.span, kind: ValueKind::Path(path) },
        };
        self.methods(value)
    }

    /// `.method(args)` after a value, any number of times.
    fn methods(&mut self, mut value: Value) -> Result<Value, Error> {
        while self.peek().kind == Kind::Dot {
            let dot = self.next();
            let name = self.next();
            let Kind::Ident(method) = name.kind else {
                return Err(self.unexpected(name, "a method name after `.`"));
            };
            if self.peek().kind != Kind::OpenParen {
                return Err(Error::new(format!("`.{method}` reads a field, which a scene file can't"), dot.span.to(name.span))
                    .with_help("only method calls like `.looking_at(Vec3::ZERO, Vec3::Y)` can follow a value"));
            }
            let (args, close) = self.arguments()?;
            value = Value {
                span: value.span.to(close),
                kind: ValueKind::Method { receiver: Box::new(value), method, method_span: name.span, args },
            };
        }
        Ok(value)
    }

    /// `(a, b, c)`. Returns the values and the closing parenthesis's span.
    fn arguments(&mut self) -> Result<(Vec<Value>, Span), Error> {
        let open = self.expect(&Kind::OpenParen, "`(`")?;
        self.values_until(&Kind::CloseParen, "`)`", open.span)
    }

    fn values_until(&mut self, close: &Kind, close_text: &str, open: Span) -> Result<(Vec<Value>, Span), Error> {
        let mut values = Vec::new();
        loop {
            if let Some(token) = self.eat(close) {
                return Ok((values, token.span));
            }
            if self.peek().kind == Kind::End {
                return Err(Error::new(format!("this is never closed with {close_text}"), open));
            }
            values.push(self.value()?);
            if self.peek().kind == Kind::End {
                return Err(Error::new(format!("this is never closed with {close_text}"), open));
            }
            if self.eat(&Kind::Comma).is_none() && self.peek().kind != *close {
                return Err(self.unexpected(self.peek().clone(), &format!("`,` or {close_text}")));
            }
        }
    }

    fn value(&mut self) -> Result<Value, Error> {
        let token = self.peek().clone();
        let value = match token.kind {
            Kind::Integer(n) => {
                self.next();
                Value { kind: ValueKind::Integer(n), span: token.span }
            }
            Kind::Float(n) => {
                self.next();
                Value { kind: ValueKind::Float(n), span: token.span }
            }
            Kind::Minus => {
                self.next();
                let number = self.next();
                let span = token.span.to(number.span);
                match number.kind {
                    Kind::Integer(n) => Value { kind: ValueKind::Integer(-n), span },
                    Kind::Float(n) => Value { kind: ValueKind::Float(-n), span },
                    _ => return Err(Error::new("`-` can only come before a number", span)),
                }
            }
            Kind::String(text) => {
                self.next();
                Value { kind: ValueKind::String(text), span: token.span }
            }
            Kind::Hash => {
                self.next();
                let name = self.next();
                match name.kind {
                    Kind::Ident(mut text) => {
                        // A path of names: `#Level/Frame`.
                        let mut end = name.span;
                        while self.peek().kind == Kind::Other('/') && matches!(self.peek_at(1), Kind::Ident(_)) {
                            self.next();
                            let part = self.next();
                            if let Kind::Ident(part_text) = part.kind {
                                text.push('/');
                                text.push_str(&part_text);
                            }
                            end = part.span;
                        }
                        Value { kind: ValueKind::EntityRef(text), span: token.span.to(end) }
                    }
                    other => return Err(self.unexpected(Token { kind: other, span: name.span }, "an entity's name after `#`")),
                }
            }
            Kind::OpenParen => {
                let open = self.next();
                let (mut values, close) = self.values_until(&Kind::CloseParen, "`)`", open.span)?;
                let had_comma = self.tokens[self.position.saturating_sub(2)].kind == Kind::Comma;
                if values.len() == 1 && !had_comma {
                    // `(x)` is just `x`, as in Rust.
                    let mut inner = values.remove(0);
                    inner.span = open.span.to(close);
                    inner
                } else {
                    Value { kind: ValueKind::Tuple(values), span: open.span.to(close) }
                }
            }
            Kind::OpenBracket => {
                let open = self.next();
                let (values, close) = self.values_until(&Kind::CloseBracket, "`]`", open.span)?;
                Value { kind: ValueKind::List(values), span: open.span.to(close) }
            }
            Kind::Ident(ref name) if name == "true" || name == "false" => {
                self.next();
                Value { kind: ValueKind::Bool(name == "true"), span: token.span }
            }
            Kind::Ident(_) => {
                let path = self.path()?;
                return self.after_path(path);
            }
            Kind::OpenBrace => return Err(rust_code(token.span)),
            Kind::Pipe => {
                return Err(Error::new("closures are Rust code, which a scene file can't run", token.span)
                    .with_help("add behaviour in Rust, with systems that act on this entity's components"));
            }
            _ => return Err(self.unexpected(token, "a value")),
        };
        self.methods(value)
    }
}

/// Reads a query (see [`crate::query`]).
pub fn parse_query(source: &str) -> Result<Query, Error> {
    let tokens = tokenize(source)?;
    let mut parser = Parser { tokens, position: 0 };
    if parser.peek().kind == Kind::End {
        return Ok(Query::All);
    }
    let result = parser.query_or(source).and_then(|query| match parser.peek() {
        Token { kind: Kind::End, .. } => Ok(query),
        other => Err(parser.unexpected(other.clone(), "`&&`, `||` or the end of the query")),
    });
    result.map_err(|mut e| {
        e.message = e.message.replace("the end of the file", "the end of the query");
        e
    })
}

impl Parser {
    fn is_word(&self, word: &str) -> bool {
        matches!(&self.peek().kind, Kind::Ident(w) if w == word)
    }

    /// Two tokens written together, such as `&&` or `<=`.
    fn pair(&self, first: char, second: char) -> bool {
        let a = &self.tokens[self.position];
        let b = &self.tokens[(self.position + 1).min(self.tokens.len() - 1)];
        let is = |token: &Token, c: char| match (&token.kind, c) {
            (Kind::Other(k), c) => *k == c,
            (Kind::Pipe, '|') | (Kind::Less, '<') => true,
            _ => false,
        };
        is(a, first) && is(b, second) && a.span.end == b.span.start
    }

    fn query_or(&mut self, source: &str) -> Result<Query, Error> {
        let mut left = self.query_and(source)?;
        loop {
            if self.pair('|', '|') {
                self.next();
                self.next();
            } else if self.is_word("or") {
                self.next();
            } else {
                return Ok(left);
            }
            left = Query::Or(Box::new(left), Box::new(self.query_and(source)?));
        }
    }

    fn query_and(&mut self, source: &str) -> Result<Query, Error> {
        let mut left = self.query_not(source)?;
        loop {
            if self.pair('&', '&') {
                self.next();
                self.next();
            } else if self.is_word("and") {
                self.next();
            } else {
                return Ok(left);
            }
            left = Query::And(Box::new(left), Box::new(self.query_not(source)?));
        }
    }

    fn query_not(&mut self, source: &str) -> Result<Query, Error> {
        if (self.peek().kind == Kind::Other('!') && !self.pair('!', '=')) || self.is_word("not") {
            self.next();
            return Ok(Query::Not(Box::new(self.query_not(source)?)));
        }
        self.query_atom(source)
    }

    fn query_atom(&mut self, source: &str) -> Result<Query, Error> {
        let token = self.peek().clone();
        match &token.kind {
            Kind::OpenParen => {
                self.next();
                let inner = self.query_or(source)?;
                self.expect(&Kind::CloseParen, "`)`")?;
                Ok(inner)
            }
            Kind::Ident(word) if matches!(word.as_str(), "tag" | "prefab" | "name" | "in") && self.tokens[self.position + 1].kind == Kind::Colon => {
                let word = word.clone();
                self.next();
                let colon = self.next();
                let text = self.word_after(source, colon.span)?;
                Ok(match word.as_str() {
                    "tag" => Query::Tag(text),
                    "prefab" => Query::Prefab(text),
                    "name" => Query::Name(text),
                    _ => Query::In(text),
                })
            }
            Kind::Ident(_) => {
                // A component's name, without type parameters (`<` compares here).
                let first = self.next();
                let Kind::Ident(name) = first.kind else { unreachable!() };
                let mut component = Path { segments: vec![name], span: first.span };
                while self.peek().kind == Kind::PathSeparator {
                    self.next();
                    let segment = self.next();
                    let Kind::Ident(name) = segment.kind else {
                        return Err(self.unexpected(segment, "a name after `::`"));
                    };
                    component.segments.push(name);
                    component.span = component.span.to(segment.span);
                }
                let mut field = Vec::new();
                while self.peek().kind == Kind::Dot {
                    self.next();
                    let segment = self.next();
                    match segment.kind {
                        Kind::Ident(name) => field.push(name),
                        Kind::Integer(n) => field.push(n.to_string()),
                        other => return Err(self.unexpected(Token { kind: other, span: segment.span }, "a field name after `.`")),
                    }
                }
                let op = if self.pair('=', '=') {
                    Some(Compare::Equal)
                } else if self.pair('!', '=') {
                    Some(Compare::NotEqual)
                } else if self.pair('<', '=') {
                    Some(Compare::LessOrEqual)
                } else if self.pair('>', '=') {
                    Some(Compare::GreaterOrEqual)
                } else if self.peek().kind == Kind::Less {
                    Some(Compare::Less)
                } else if self.peek().kind == Kind::Other('>') {
                    Some(Compare::Greater)
                } else {
                    None
                };
                let Some(op) = op else {
                    if !field.is_empty() {
                        return Err(Error::new("a field needs a comparison, such as `== 5` or `< 20`", component.span));
                    }
                    return Ok(Query::Has(component));
                };
                let width = if matches!(op, Compare::Less | Compare::Greater) { 1 } else { 2 };
                for _ in 0..width {
                    self.next();
                }
                // Another field of the same entity: `Health.max` (a name and `.`, which no
                // value written as in scene files has).
                if matches!(self.peek().kind, Kind::Ident(_)) && *self.peek_at(1) == Kind::Dot {
                    let first = self.next();
                    let Kind::Ident(name) = first.kind else { unreachable!() };
                    let other = Path { segments: vec![name], span: first.span };
                    let mut other_field = Vec::new();
                    let mut end = first.span;
                    while self.peek().kind == Kind::Dot {
                        self.next();
                        let segment = self.next();
                        end = segment.span;
                        match segment.kind {
                            Kind::Ident(name) => other_field.push(name),
                            Kind::Integer(n) => other_field.push(n.to_string()),
                            other => return Err(self.unexpected(Token { kind: other, span: segment.span }, "a field name after `.`")),
                        }
                    }
                    let span = component.span.to(end);
                    return Ok(Query::CompareFields { component, field, op, other, other_field, span });
                }
                let value = self.value()?;
                let span = component.span.to(value.span);
                Ok(Query::Compare { component, field, op, value, span })
            }
            _ => Err(self.unexpected(token, "a component, `tag:`, `prefab:`, `name:`, `in:` or `(`")),
        }
    }

    /// The word right after `tag:` and the like: text in quotes, or everything up to a
    /// space or bracket.
    fn word_after(&mut self, source: &str, colon: Span) -> Result<String, Error> {
        if let Kind::String(text) = &self.peek().kind {
            let text = text.clone();
            self.next();
            return Ok(text);
        }
        let start = colon.end;
        let mut end = start;
        while self.peek().span.start == end && !matches!(self.peek().kind, Kind::End | Kind::OpenParen | Kind::CloseParen) && !self.pair('&', '&') && !self.pair('|', '|') {
            end = self.next().span.end;
        }
        if end == start {
            return Err(Error::new("expected a word right after `:`", colon));
        }
        Ok(source[start..end].to_string())
    }
}

fn rust_code(span: Span) -> Error {
    Error::new("`{ ... }` runs Rust code, which a scene file can't", span)
        .with_help("write the value itself, such as `1.5`, `\"text\"` or `Vec3 { x: 1.0, y: 0.0, z: 0.0 }`")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location;

    fn component(entity: &Entity, index: usize) -> &Value {
        match &entity.entries[index] {
            Entry::Component(value) => value,
            other => panic!("expected a component, got {other:?}"),
        }
    }

    #[test]
    fn reads_every_kind_of_entry() {
        let source = r#"
            // The level.
            #Level
            :"prefabs/base.bsn"
            Sword
            Score(10)
            Visibility::Hidden
            Transform { translation: Vec3 { x: 1.0, y: -2.5, z: 3e2 }, scale: Vec3::ONE }
            Children [
                #Floor
                Mesh3d(Plane3d { half_size: Vec2 { x: 3.0, y: 3.0 } })
                --
                #Camera /* a block /* nested */ comment */ Camera3d
                Transform::from_xyz(-2.5, 2.8, 5.0).looking_at(Vec3::new(0.0, 0.5, 0.0), Vec3::Y)
                --
                Target(#Floor)
                Tags(["a", "b"], (1u8, 2.0f32))
            ]
        "#;
        let level = parse(source).unwrap();
        assert_eq!(level.name(), Some("Level"));
        assert!(matches!(&level.entries[1], Entry::Include { path, .. } if path == "prefabs/base.bsn"));
        assert!(matches!(&component(&level, 2).kind, ValueKind::Path(p) if p.to_string() == "Sword"));
        assert!(matches!(&component(&level, 3).kind, ValueKind::Call { path, args } if path.last() == "Score" && args[0].kind == ValueKind::Integer(10)));
        assert!(matches!(&component(&level, 4).kind, ValueKind::Path(p) if p.segments == ["Visibility", "Hidden"]));
        let ValueKind::Struct { fields, .. } = &component(&level, 5).kind else { panic!() };
        let ValueKind::Struct { fields: xyz, .. } = &fields[0].value.kind else { panic!() };
        assert_eq!(xyz[1].value.kind, ValueKind::Float(-2.5));
        assert_eq!(xyz[2].value.kind, ValueKind::Float(300.0));

        let children: Vec<&Entity> = level.related("Children").collect();
        assert_eq!(children.len(), 3);
        assert_eq!(children[1].name(), Some("Camera"));
        let ValueKind::Method { receiver, method, args, .. } = &component(children[1], 2).kind else { panic!() };
        assert_eq!(method, "looking_at");
        assert_eq!(args.len(), 2);
        assert!(matches!(&receiver.kind, ValueKind::Call { path, .. } if path.to_string() == "Transform::from_xyz"));
        assert!(matches!(&component(children[2], 0).kind, ValueKind::Call { args, .. } if args[0].kind == ValueKind::EntityRef("Floor".into())));
        let path = crate::parse_value("Joint { to: #Level/Frame }").unwrap();
        assert!(matches!(&path.kind, ValueKind::Struct { fields, .. } if fields[0].value.kind == ValueKind::EntityRef("Level/Frame".into())));
        let ValueKind::Call { args, .. } = &component(children[2], 1).kind else { panic!() };
        assert!(matches!(&args[0].kind, ValueKind::List(items) if items.len() == 2));
        assert!(matches!(&args[1].kind, ValueKind::Tuple(items) if items[0].kind == ValueKind::Integer(1)));
    }

    #[test]
    fn spans_point_at_the_text() {
        let source = "#Cube\nTransform { scale: Vec3::splat(2.0) }\n";
        let entity = parse(source).unwrap();
        let ValueKind::Struct { fields, .. } = &component(&entity, 1).kind else { panic!() };
        assert_eq!(fields[0].name_span.text(source), "scale");
        assert_eq!(fields[0].value.span.text(source), "Vec3::splat(2.0)");
        assert_eq!(location(source, fields[0].value.span.start), crate::Location { line: 2, column: 20 });
    }

    #[test]
    fn errors_say_where_and_how_to_fix() {
        let cases = [
            ("Transform { translation: { Vec3::ZERO } }", "runs Rust code", "1:26"),
            ("#A\n--\n#B", "describes one entity", "2:1"),
            ("@player_scene()", "made by Rust code", "1:1"),
            ("Score(1", "never closed", "1:6"),
            ("Health { value }", "needs a value", "1:10"),
            ("Children [ #A", "never closed with `]`", "1:10"),
            ("Name(\"oops)", "never closed with `\"`", "1:6"),
            ("Score(1x)", "isn't a number type", "1:8"),
            ("Transform { ..default() }", "isn't needed", "1:13"),
            ("Thing(5).value", "reads a field", "1:9"),
        ];
        for (source, message, at) in cases {
            let error = parse(source).expect_err(source);
            assert!(error.message.contains(message), "{source}: {}", error.message);
            let place = location(source, error.span.start);
            assert_eq!(format!("{}:{}", place.line, place.column), at, "{source}: {}", error.message);
        }
        let error = parse("@player_scene()").unwrap_err();
        assert_eq!(
            error.display("scenes/main.bsn", "@player_scene()"),
            "scenes/main.bsn:1:1: `@` includes a scene made by Rust code, which a scene file can't run\n  help: include another scene file instead: `:\"prefabs/enemy.bsn\"`"
        );
    }

    #[test]
    fn reads_numbers_and_text() {
        let entity = parse(r#"N(1_000, 0xff, 1., 2.5e-3, -7, "a\"b\u{e9}\n")"#).unwrap();
        let ValueKind::Call { args, .. } = &component(&entity, 0).kind else { panic!() };
        let kinds: Vec<&ValueKind> = args.iter().map(|a| &a.kind).collect();
        assert_eq!(
            kinds,
            [
                &ValueKind::Integer(1000),
                &ValueKind::Integer(255),
                &ValueKind::Float(1.0),
                &ValueKind::Float(0.0025),
                &ValueKind::Integer(-7),
                &ValueKind::String("a\"bé\n".into())
            ]
        );
    }

    #[test]
    fn keeps_type_parameters() {
        let entity = parse("MeshMaterial3d<my_game::Glow<f32, u8>>(Glow { strength: 2.0 })").unwrap();
        let ValueKind::Call { path, .. } = &component(&entity, 0).kind else { panic!() };
        assert_eq!(path.last(), "MeshMaterial3d<my_game::Glow<f32, u8>>");
        assert!(parse("Handle<Mesh").unwrap_err().message.contains("never closed"));
    }

    #[test]
    fn reads_queries() {
        use crate::query::{Compare, Query};
        let query = parse_query("tag:enemy && (Health.current < 20 || !Shield) and prefab:\"prefabs/big boss\" or name:Boss* && in:Enemies/Wave2").unwrap();
        let text = format!("{query:?}");
        for part in ["Tag(\"enemy\")", "Prefab(\"prefabs/big boss\")", "Name(\"Boss*\")", "In(\"Enemies/Wave2\")", "Not(Has(", "Or("] {
            assert!(text.contains(part), "{part} in {text}");
        }
        let Query::Compare { component, field, op, value, .. } = parse_query("Transform.translation.y >= -1.5").unwrap() else { panic!() };
        assert_eq!((component.to_string(), field, op, value.kind), ("Transform".into(), vec!["translation".to_string(), "y".to_string()], Compare::GreaterOrEqual, ValueKind::Float(-1.5)));
        assert!(matches!(parse_query("Visibility::Hidden").unwrap(), Query::Has(p) if p.segments == ["Visibility", "Hidden"]));
        assert!(matches!(parse_query("Team != Team::Red").unwrap(), Query::Compare { op: Compare::NotEqual, .. }));
        // Two fields of the same entity.
        let Query::CompareFields { component, field, op, other, other_field, .. } = parse_query("Health.current < Health.max").unwrap() else { panic!() };
        assert_eq!((component.to_string(), field, op, other.to_string(), other_field), ("Health".into(), vec!["current".to_string()], Compare::Less, "Health".into(), vec!["max".to_string()]));
        assert!(matches!(parse_query("Transform.translation.y > 1.5").unwrap(), Query::Compare { .. }), "a number stays a value");
        assert_eq!(parse_query("").unwrap(), Query::All);
        assert!(parse_query("Health.current").unwrap_err().message.contains("needs a comparison"));
        assert!(parse_query("tag:").unwrap_err().message.contains("right after"));
        assert!(crate::query::matches_pattern("Boss*", "BossWave") && crate::query::matches_pattern("*oss", "Boss") && !crate::query::matches_pattern("Boss", "Bosses"));
    }

    #[test]
    fn empty_files_and_lists_are_fine() {
        assert!(parse("// nothing yet\n").unwrap().entries.is_empty());
        assert_eq!(parse("Children []").unwrap().related("Children").count(), 0);
    }
}
