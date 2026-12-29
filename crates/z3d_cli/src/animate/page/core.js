// What every part of the page shares: the open file, and the way to z3d.

const listeners = {};
export const on = (what, f) => (listeners[what] ??= []).push(f);
export const emit = (what, v) => (listeners[what] ?? []).forEach((f) => f(v));

export const app = {
  file: null, state: null, rig: null, bake: null,
  clip: null, frame: 0, playing: false, still: null, node: null, keys: new Set(), copied: null,
  tool: 'move', space: 'world', wide: '0', tab: 'pose',
  show: { skin: true, bones: true, all: false, ghosts: false, trail: false },
  clipHead() { return this.state?.clips.find((c) => c.name === this.clip); },
  /** What shows now: the clip, or a pose that isn't of one. */
  shown() { return this.still ? [this.still, 0] : [this.bake, this.frame]; },
  /** Frames that have a key, in order. */
  keyFrames() { return [...new Set(Object.values(this.state?.keys ?? {}).flat().map((k) => k[0]))].sort((a, b) => a - b); },
};

export const el = (tag, props = {}, ...inside) => {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...inside.flat().filter((x) => x !== null && x !== undefined && x !== false));
  return e;
};
export const row = (name, ...inside) => el('div', { className: 'row' }, el('span', { className: 'name', textContent: name, title: name }), ...inside);

export function say(text, bad = false) {
  const t = el('div', { textContent: text, className: bad ? 'bad' : '' });
  const list = document.getElementById('toasts');
  list.append(t);
  while (list.children.length > 4) list.firstChild.remove();
  setTimeout(() => t.remove(), bad ? 9000 : 4000);
}

/** Asks z3d something about the open file. A body makes it a change. */
export async function api(path, { body, raw = false, bytes = false, ...query } = {}) {
  const url = new URL(`api/${path}`, location.href.split('#')[0]);
  const all = { file: app.file, clip: app.clip, frame: Math.round(app.frame), ...query };
  for (const [k, v] of Object.entries(all)) if (v !== null && v !== undefined && !url.searchParams.has(k)) url.searchParams.set(k, v);
  const post = body !== undefined;
  const r = await fetch(url, post ? { method: 'POST', body: bytes ? body : JSON.stringify(body) } : {}).catch(() => { throw new Error('z3d isn\'t answering. Open the window again with: z3d animate open'); });
  if (!r.ok) throw new Error((await r.json().catch(() => null))?.error ?? `z3d answered ${r.status}`);
  return raw ? r.arrayBuffer() : r.json();
}

/** The frames a change should count for, as the operations take it. */
export function wide() {
  const clip = app.clipHead();
  if (app.wide === '0' || !clip) return {};
  return app.wide === 'all' ? { over: [0, clip.length], fade: 0 } : { fade: +app.wide };
}
