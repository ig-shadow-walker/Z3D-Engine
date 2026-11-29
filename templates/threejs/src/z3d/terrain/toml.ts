// z3d's runtime for three.js games: just enough TOML for terrain.toml. Tables (`[mesh]`), arrays
// of tables (`[[textures]]`), `key = value` with strings, numbers, booleans and (multi-line)
// arrays of them, inline tables, and # comments. What Z3D's engine writes, and what people
// write by hand.

export type Value = string | number | boolean | Value[] | Table;
export interface Table {
  [key: string]: Value;
}

class Reader {
  at = 0;
  line = 1;
  constructor(readonly text: string) {}

  fail(message: string): never {
    throw new Error(`line ${this.line}: ${message}`);
  }

  peek(): string {
    return this.text[this.at] ?? "";
  }

  next(): string {
    const c = this.text[this.at++] ?? "";
    if (c === "\n") this.line++;
    return c;
  }

  // Spaces and tabs (and, with `lines`, newlines and comments).
  skip(lines: boolean): void {
    for (;;) {
      const c = this.peek();
      if (c === " " || c === "\t" || c === "\r") this.at++;
      else if (lines && c === "\n") this.next();
      else if (lines && c === "#") this.comment();
      else return;
    }
  }

  comment(): void {
    while (this.at < this.text.length && this.peek() !== "\n") this.at++;
  }

  // The rest of the line must be empty (or a comment).
  endLine(): void {
    this.skip(false);
    if (this.peek() === "#") this.comment();
    const c = this.peek();
    if (c !== "\n" && c !== "") this.fail(`unexpected \`${c}\` after the value`);
  }

  key(): string {
    this.skip(false);
    const c = this.peek();
    if (c === '"' || c === "'") return this.string();
    const start = this.at;
    while (/[A-Za-z0-9_-]/.test(this.peek())) this.at++;
    if (start === this.at) this.fail(`expected a key, found \`${c}\``);
    return this.text.slice(start, this.at);
  }

  keyPath(): string[] {
    const parts = [this.key()];
    this.skip(false);
    while (this.peek() === ".") {
      this.at++;
      parts.push(this.key());
      this.skip(false);
    }
    return parts;
  }

  string(): string {
    const quote = this.next();
    let out = "";
    for (;;) {
      const c = this.next();
      if (c === "" || c === "\n") this.fail("a string isn't closed");
      if (c === quote) return out;
      if (c === "\\" && quote === '"') {
        const e = this.next();
        const simple: Record<string, string> = { n: "\n", t: "\t", r: "\r", '"': '"', "\\": "\\", b: "\b", f: "\f" };
        if (e in simple) out += simple[e];
        else if (e === "u" || e === "U") {
          const digits = this.text.slice(this.at, this.at + (e === "u" ? 4 : 8));
          this.at += digits.length;
          out += String.fromCodePoint(parseInt(digits, 16));
        } else this.fail(`unknown escape \\${e}`);
      } else out += c;
    }
  }

  value(): Value {
    this.skip(false);
    const c = this.peek();
    if (c === '"' || c === "'") return this.string();
    if (c === "[") {
      this.next();
      const items: Value[] = [];
      for (;;) {
        this.skip(true);
        if (this.peek() === "]") {
          this.next();
          return items;
        }
        items.push(this.value());
        this.skip(true);
        if (this.peek() === ",") this.next();
        else if (this.peek() !== "]") this.fail("expected `,` or `]` in an array");
      }
    }
    if (c === "{") {
      this.next();
      const table: Table = {};
      this.skip(false);
      if (this.peek() === "}") {
        this.next();
        return table;
      }
      for (;;) {
        const path = this.keyPath();
        if (this.next() !== "=") this.fail("expected `=` in an inline table");
        assign(table, path, this.value(), this);
        this.skip(false);
        const d = this.next();
        if (d === "}") return table;
        if (d !== ",") this.fail("expected `,` or `}` in an inline table");
      }
    }
    const start = this.at;
    while (this.at < this.text.length && !/[\s,\]}#]/.test(this.peek())) this.at++;
    const word = this.text.slice(start, this.at);
    if (word === "true" || word === "false") return word === "true";
    if (word === "inf" || word === "+inf") return Infinity;
    if (word === "-inf") return -Infinity;
    if (word === "nan" || word === "+nan" || word === "-nan") return NaN;
    const n = Number(word.replace(/_/g, ""));
    if (word === "" || Number.isNaN(n)) this.fail(`\`${word || c}\` isn't a value`);
    return n;
  }
}

function assign(table: Table, path: string[], value: Value, reader: Reader): void {
  let at = table;
  for (const key of path.slice(0, -1)) {
    at[key] ??= {};
    if (typeof at[key] !== "object" || Array.isArray(at[key])) reader.fail(`${key} isn't a table`);
    at = at[key] as Table;
  }
  const last = path[path.length - 1];
  if (last in at) reader.fail(`${path.join(".")} is set twice`);
  at[last] = value;
}

/** Parses TOML text, saying the line of the first mistake. */
export function parseToml(text: string): Table {
  const root: Table = {};
  let current = root;
  const reader = new Reader(text);
  for (;;) {
    reader.skip(true);
    if (reader.at >= text.length) return root;
    if (reader.peek() === "[") {
      reader.next();
      const many = reader.peek() === "[";
      if (many) reader.next();
      const path = reader.keyPath();
      if (reader.next() !== "]" || (many && reader.next() !== "]")) reader.fail("a table's name isn't closed");
      reader.endLine();
      current = root;
      for (const [i, key] of path.entries()) {
        const last = i === path.length - 1;
        if (last && many) {
          current[key] ??= [];
          if (!Array.isArray(current[key])) reader.fail(`${key} isn't an array of tables`);
          const table: Table = {};
          (current[key] as Value[]).push(table);
          current = table;
        } else {
          current[key] ??= {};
          let next = current[key];
          if (Array.isArray(next)) next = next[next.length - 1];
          if (typeof next !== "object" || Array.isArray(next)) reader.fail(`${key} isn't a table`);
          current = next as Table;
        }
      }
      continue;
    }
    const path = reader.keyPath();
    if (reader.next() !== "=") reader.fail(`expected \`=\` after ${path.join(".")}`);
    assign(current, path, reader.value(), reader);
    reader.endLine();
  }
}
