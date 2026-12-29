// The timeline: keys in rows by part of the body, pins and props as bars.
import { app, on } from './core.js';

const canvas = document.getElementById('time'), ink = canvas.getContext('2d');
const NAMES = 168, RULER = 22, ROW = 20, SIDE = { left: '#4d9dff', right: '#ff6a5c' };
let zoom = 0, first = 0, scroll = 0, dirty = true, drag = null, rows = [], open = new Set();

const GROUPS = ['Hips', 'Torso', 'Head', 'Left arm', 'Right arm', 'Left hand', 'Right hand', 'Left leg', 'Right leg', 'Face', 'Other'];
function groupOf(i) {
  for (let k = i; k !== null && k !== undefined; k = app.rig.nodes[k].up) {
    const b = app.rig.nodes[k].body;
    if (!b) continue;
    const side = b.startsWith('left ') ? 'Left ' : b.startsWith('right ') ? 'Right ' : '';
    if (!side) return b === 'hips' ? (k === i ? 'Hips' : 'Other') : b === 'neck' || b === 'head' ? 'Head' : 'Torso';
    if (/leg|foot|toes/.test(b)) return `${side}leg`;
    return /shoulder|arm|hand/.test(b) ? `${side}arm` : `${side}hand`;
  }
  return 'Other';
}
const LIMB = { 'left-hand': 'Left arm', 'right-hand': 'Right arm', 'left-foot': 'Left leg', 'right-foot': 'Right leg' };
const CHANNEL = { q: 'turn', p: 'place', s: 'size' };

function build() {
  rows = [];
  const clip = app.clipHead();
  if (!clip || !app.rig) return;
  const by = new Map(app.rig.nodes.map((n, i) => [n.key, i])), groups = new Map();
  for (const [id, keys] of Object.entries(app.state.keys ?? {})) {
    const cut = id.lastIndexOf('|'), [name, channel] = [id.slice(0, cut), id.slice(cut + 1)], i = by.get(name);
    const g = channel === 'w' ? 'Face' : groupOf(i);
    if (!groups.has(g)) groups.set(g, []);
    groups.get(g).push({ id, keys, node: i, name: channel === 'w' ? name : `${app.rig.nodes[i]?.body ?? app.rig.nodes[i]?.label ?? name}${channel === 'q' ? '' : ` (${CHANNEL[channel]})`}` });
  }
  const gather = (tracks) => {
    const m = new Map();
    for (const t of tracks) for (const [f, e] of t.keys) m.has(f) ? m.get(f).ids.push(`${t.id}@${f}`) : m.set(f, { f, e: e ?? 'auto', ids: [`${t.id}@${f}`] });
    return [...m.values()];
  };
  rows.push({ name: 'All', all: true, keys: gather([...groups.values()].flat()) });
  for (const g of GROUPS) {
    const pins = clip.pins?.map((p, k) => ({ ...p, end: clip.pin_ends[k] })).filter((p) => (LIMB[p.limb] ?? 'Other') === g) ?? [];
    const tracks = groups.get(g);
    if (!tracks && !pins.length) continue;
    const side = g.split(' ')[0].toLowerCase();
    rows.push({ name: g, group: g, side, pins, keys: gather(tracks ?? []) });
    if (open.has(g)) for (const t of tracks ?? []) rows.push({ name: t.name, track: t, side, keys: gather([t]) });
  }
  for (const p of app.state.props) {
    const holds = (clip.holds ?? []).filter((h) => h.prop === p.name);
    const bars = [...(holds[0]?.from === 0 ? [] : [{ from: 0, bone: p.bone }]), ...holds];
    rows.push({ name: p.name, prop: p.name, keys: [], bars: bars.map((b, k) => ({ ...b, end: bars[k + 1]?.from ?? clip.length })) });
  }
  scroll = Math.max(0, Math.min(scroll, rows.length * ROW - (canvas.clientHeight - RULER)));
}

const width = () => canvas.clientWidth - NAMES - 16;
const scale = () => zoom || width() / Math.max(1, app.clipHead()?.length ?? 60);
const x = (f) => NAMES + 8 + (f - first) * scale();
const frameAt = (px) => Math.max(0, Math.min(app.clipHead()?.length ?? 0, Math.round((px - NAMES - 8) / scale() + first)));

export function draw() {
  if (!dirty) return;
  dirty = false;
  const [w, h, d] = [canvas.clientWidth, canvas.clientHeight, devicePixelRatio];
  if (canvas.width !== Math.round(w * d) || canvas.height !== Math.round(h * d)) [canvas.width, canvas.height] = [Math.round(w * d), Math.round(h * d)];
  ink.setTransform(d, 0, 0, d, 0, 0);
  ink.fillStyle = '#1e2125';
  ink.fillRect(0, 0, w, h);
  const clip = app.clipHead();
  if (!clip) return;
  ink.font = '12px system-ui';
  ink.textBaseline = 'middle';
  ink.save();
  ink.beginPath();
  ink.rect(NAMES, 0, w - NAMES, h);
  ink.clip();
  ink.fillStyle = '#23272c';
  ink.fillRect(x(0), 0, x(clip.length) - x(0), h);
  const step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000].find((s) => s * scale() > 38) ?? 5000;
  for (let f = Math.ceil(first / step) * step; f <= clip.length && x(f) < w; f += step) {
    ink.fillStyle = '#2f343a';
    ink.fillRect(x(f), RULER, 1, h);
    ink.fillStyle = '#9aa1a8';
    ink.fillText(f, x(f) + 3, RULER / 2);
  }
  ink.save();
  ink.beginPath();
  ink.rect(NAMES, RULER, w, h);
  ink.clip();
  rows.forEach((r, n) => {
    const y = RULER + n * ROW - scroll, mid = y + ROW / 2;
    if (y > h || y < RULER - ROW) return;
    if (r.all || (r.track && r.track.node === app.node && app.node !== null)) { ink.fillStyle = '#ffffff0c'; ink.fillRect(NAMES, y, w, ROW); }
    for (const p of r.pins ?? []) {
      ink.fillStyle = '#f2b63c3d';
      ink.fillRect(x(p.from), y + 3, Math.max(3, x(p.end) - x(p.from)), ROW - 6);
      ink.fillStyle = '#f2b63c';
      ink.fillRect(x(p.from) - 1, y + 3, 3, ROW - 6);
      ink.fillRect(x(p.end) - 1, y + 3, 3, ROW - 6);
    }
    for (const b of r.bars ?? []) {
      ink.fillStyle = b.bone ? '#7fd1ae44' : '#0004';
      ink.fillRect(x(b.from), y + 3, Math.max(3, x(b.end) - x(b.from) - 1), ROW - 6);
      ink.fillStyle = '#cfe9dd';
      const i = app.rig.nodes.find((k) => k.key === b.bone);
      ink.fillText(b.bone ? i?.body ?? b.bone : 'not there', x(b.from) + 5, mid);
    }
    for (const k of r.keys) {
      const chosen = k.ids.some((i) => app.keys.has(i));
      const px = x(k.f + (chosen && drag?.kind === 'keys' ? drag.by : 0)), s = r.track ? 4 : 5;
      if (px < NAMES - 8 || px > w + 8) continue;
      ink.fillStyle = chosen ? '#f2b63c' : r.all ? '#e4e6e8' : SIDE[r.side] ?? '#b9c0c7';
      ink.beginPath();
      if (k.e === 'hold') ink.rect(px - s + 1, mid - s + 1, s * 2 - 2, s * 2 - 2);
      else if (k.e === 'auto') { ink.moveTo(px, mid - s); ink.lineTo(px + s, mid); ink.lineTo(px, mid + s); ink.lineTo(px - s, mid); }
      else ink.arc(px, mid, s - 0.5, 0, 7);
      ink.fill();
    }
  });
  ink.restore();
  if (drag?.kind === 'box') {
    ink.strokeStyle = '#f2b63c';
    ink.fillStyle = '#f2b63c22';
    ink.fillRect(drag.x, drag.y, drag.x2 - drag.x, drag.y2 - drag.y);
    ink.strokeRect(drag.x, drag.y, drag.x2 - drag.x, drag.y2 - drag.y);
  }
  const now = x(app.frame);
  ink.fillStyle = '#f2b63c';
  ink.fillRect(now - 0.75, 0, 1.5, h);
  const label = String(Math.round(app.frame));
  ink.beginPath();
  ink.roundRect(now - 6 - label.length * 3.6, 2, 12 + label.length * 7.2, RULER - 5, 4);
  ink.fill();
  ink.fillStyle = '#1b1608';
  ink.textAlign = 'center';
  ink.fillText(label, now, RULER / 2);
  ink.textAlign = 'left';
  ink.restore();
  ink.save();
  ink.beginPath();
  ink.rect(0, RULER, NAMES, h);
  ink.clip();
  rows.forEach((r, n) => {
    const y = RULER + n * ROW - scroll;
    if (y > h || y < RULER - ROW) return;
    const on_ = r.track && r.track.node === app.node && app.node !== null;
    ink.fillStyle = on_ ? '#f2b63c' : r.track ? '#9aa1a8' : SIDE[r.side] ?? '#e4e6e8';
    if (r.group) ink.fillText(open.has(r.group) ? '−' : '+', 9, y + ROW / 2);
    let name = r.name;
    while (ink.measureText(name).width > NAMES - (r.track ? 38 : 28)) name = `${name.slice(0, -2)}…`;
    ink.fillText(name, r.track ? 32 : 22, y + ROW / 2);
  });
  ink.restore();
  ink.fillStyle = '#353a40';
  ink.fillRect(NAMES, 0, 1, h);
  ink.fillRect(0, RULER, w, 1);
}

// ---------- mouse ----------

const place = (e) => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
const rowAt = (y) => (y > RULER ? rows[Math.floor((y - RULER + scroll) / ROW)] : null);
const keyAt = (r, px) => r?.keys.map((k) => [Math.abs(x(k.f) - px), k]).filter(([d]) => d < 7).sort((a, b) => a[0] - b[0])[0]?.[1];
const pinAt = (r, px) => {
  for (const p of r?.pins ?? []) {
    if (Math.abs(x(p.end) - px) < 6) return { pin: p, edge: 'to' };
    if (Math.abs(x(p.from) - px) < 6) return { pin: p, edge: 'from' };
  }
  return null;
};

canvas.addEventListener('pointerdown', (e) => {
  const [px, py] = place(e), r = rowAt(py);
  if (!app.clipHead() || e.button) return;
  canvas.setPointerCapture(e.pointerId);
  dirty = true;
  if (px < NAMES) {
    if (r?.group) { open.has(r.group) ? open.delete(r.group) : open.add(r.group); build(); }
    if (r?.track?.node !== undefined) app.select(r.track.node);
    return;
  }
  if (py <= RULER) { drag = { kind: 'time' }; app.goTo(frameAt(px)); return; }
  // A pin's end has a key right on it: dragging there moves the pin, a click selects the key.
  const k = keyAt(r, px), p = pinAt(r, px);
  if (k && !p) {
    const on_ = k.ids.every((i) => app.keys.has(i)), more = e.shiftKey || e.metaKey || e.ctrlKey;
    if (!on_ && !more) app.keys.clear();
    k.ids.forEach((i) => (on_ && more ? app.keys.delete(i) : app.keys.add(i)));
    drag = { kind: 'keys', from: frameAt(px), by: 0, copy: e.altKey, key: k, alone: on_ && !more };
  } else if (p) drag = { kind: 'pin', ...p, key: k, was: p.pin[p.edge === 'to' ? 'end' : 'from'] };
  else {
    if (!e.shiftKey) app.keys.clear();
    drag = { kind: 'box', x: px, y: py, x2: px, y2: py };
  }
});
canvas.addEventListener('pointermove', (e) => {
  const [px, py] = place(e);
  if (!drag) {
    const r = px > NAMES && rowAt(py);
    canvas.style.cursor = r && pinAt(r, px) ? 'ew-resize' : r && keyAt(r, px) ? 'pointer' : '';
    return;
  }
  dirty = true;
  if (drag.kind === 'time') app.goTo(frameAt(px));
  else if (drag.kind === 'keys') drag.by = frameAt(px) - drag.from;
  else if (drag.kind === 'pin') {
    if (drag.edge === 'to') drag.pin.end = Math.max(drag.pin.from + 1, frameAt(px));
    else drag.pin.from = Math.min(drag.pin.end - 1, frameAt(px));
  } else [drag.x2, drag.y2] = [px, py];
});
canvas.addEventListener('pointerup', (e) => {
  const was = drag;
  drag = null;
  dirty = true;
  if (!was) return;
  if (was.kind === 'keys') {
    if (!was.by) {
      if (was.alone) { app.keys.clear(); was.key.ids.forEach((i) => app.keys.add(i)); }
      app.goTo(was.key.f);
      return;
    }
    const only = [...app.keys], low = Math.min(...only.map(frameOf));
    if (!was.copy) app.keys = new Set(only.map((k) => `${k.slice(0, k.lastIndexOf('@'))}@${frameOf(k) + was.by}`));
    app.apply([was.copy ? { op: 'keys', action: 'copy', only, to: low + was.by } : { op: 'keys', action: 'move', only, by: was.by }]);
  } else if (was.kind === 'pin') {
    const now = was.edge === 'to' ? was.pin.end : was.pin.from;
    if (now === was.was && was.key) {
      if (!e.shiftKey) app.keys.clear();
      was.key.ids.forEach((i) => app.keys.add(i));
      app.goTo(was.key.f);
    }
    if (now !== was.was) app.apply([{ op: 'pin-change', limb: was.pin.limb, frame: was.edge === 'from' ? was.was : was.pin.from, [was.edge]: now }]).then(() => app.goTo(app.frame));
  } else if (was.kind === 'box') {
    const [x1, x2] = [was.x, was.x2].sort((a, b) => a - b), [y1, y2] = [was.y, was.y2].sort((a, b) => a - b);
    if (x2 - x1 < 4 && y2 - y1 < 4) app.goTo(frameAt(place(e)[0]));
    else rows.forEach((r, n) => {
      const mid = RULER + n * ROW - scroll + ROW / 2;
      if (mid >= y1 && mid <= y2) for (const k of r.keys) if (x(k.f) >= x1 && x(k.f) <= x2) k.ids.forEach((i) => app.keys.add(i));
    });
  }
});
canvas.addEventListener('dblclick', (e) => {
  const [px, py] = place(e), k = px > NAMES && keyAt(rowAt(py), px);
  if (!k) { [zoom, first] = [0, 0]; dirty = true; }
});
canvas.addEventListener('wheel', (e) => {
  e.preventDefault();
  dirty = true;
  if (e.metaKey || e.ctrlKey) {
    const px = place(e)[0], f = (px - NAMES - 8) / scale() + first, full = width() / Math.max(1, app.clipHead()?.length ?? 60);
    zoom = Math.max(full, Math.min(60, scale() * Math.exp(-e.deltaY * 0.01)));
    first = Math.max(0, f - (px - NAMES - 8) / zoom);
    if (zoom === full) [zoom, first] = [0, 0];
    return;
  }
  const side = e.shiftKey ? e.deltaY || e.deltaX : e.deltaX;
  const seen = width() / scale();
  first = Math.max(0, Math.min((app.clipHead()?.length ?? 0) - seen, first + side / scale()));
  scroll = Math.max(0, Math.min(rows.length * ROW - (canvas.clientHeight - RULER), scroll + (e.shiftKey ? 0 : e.deltaY)));
}, { passive: false });

// ---------- what the bar's buttons and the keyboard do ----------

export const frameOf = (k) => +k.slice(k.lastIndexOf('@') + 1);
export const remove = () => { if (app.keys.size) app.apply([{ op: 'keys', action: 'delete', only: [...app.keys] }]); };
export const ease = (e) => { if (e && app.keys.size) app.apply([{ op: 'keys', action: 'ease', only: [...app.keys], ease: e }]); };
export const all = () => { rows[0]?.keys.forEach((k) => k.ids.forEach((i) => app.keys.add(i))); dirty = true; };

on('state', () => { build(); dirty = true; });
for (const e of ['frame', 'select', 'tool']) on(e, () => { dirty = true; });
new ResizeObserver(() => { dirty = true; }).observe(canvas);
