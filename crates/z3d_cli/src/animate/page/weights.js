// The skin's weights: colours that show them, the brush, and the panel that finds and mends.
import * as T from './three.js';
import { app, on, el, row, say, api, emit } from './core.js';
import * as view from './view.js';

/** What the tab is set to. */
export const set = { show: 'all', paint: false, tool: 'add', radius: 0.05, strength: 0.3, mirror: false, keep: false, part: '', stance: '' };
let skin = null, found = null, stale = true;

// ---------- the skin's own data ----------

const HELD = 24;
/** Reads the parts, where every point rests, and what holds it. */
async function read() {
  const bytes = await api('skin', { raw: true }), head = new DataView(bytes).getUint32(0, true);
  const info = JSON.parse(new TextDecoder().decode(new Uint8Array(bytes, 4, head)));
  const count = info.parts.reduce((n, p) => Math.max(n, p.start + p.count), 0), at = Math.ceil((4 + head) / 4) * 4;
  return { ...info, count, rest: new Float32Array(bytes, at, count * 3), ...unpack(bytes, at + count * 12, count) };
}
function unpack(bytes, at, count) {
  const v = new DataView(bytes), bones = new Uint16Array(count * 4), shares = new Float32Array(count * 4);
  for (let i = 0; i < count; i++) for (let k = 0; k < 4; k++) {
    bones[i * 4 + k] = v.getUint16(at + i * HELD + k * 2, true);
    shares[i * 4 + k] = v.getFloat32(at + i * HELD + 8 + k * 4, true);
  }
  return { bones, shares };
}

/** Joins the parts to the meshes on screen, each with its own copy of the weights. */
function join(s) {
  const nodes = new Map(view.nodes().map((o, i) => [o, i]));
  for (const p of s.parts) {
    p.meshes = view.meshes().filter((m) => m.place.meshes === p.mesh && (m.place.primitives ?? 0) === p.primitive && m.object.isSkinnedMesh).map(({ object }) => {
      const g = (object.geometry = object.geometry.clone());
      g.setAttribute('skinIndex', new T.BufferAttribute(new Uint16Array(p.count * 4), 4));
      g.setAttribute('skinWeight', new T.BufferAttribute(new Float32Array(p.count * 4), 4));
      g.setAttribute('color', new T.BufferAttribute(new Float32Array(p.count * 3), 3));
      const order = new Map(object.skeleton.bones.map((b, k) => [nodes.get(b), k]));
      return { object, order, plain: object.material };
    });
  }
}

/** Puts points into the meshes: all of them, or only some. */
function show(some = null) {
  if (!skin) return;
  for (const p of skin.parts) for (const m of p.meshes) {
    const { skinIndex, skinWeight, color } = m.object.geometry.attributes;
    let any = false;
    const put = (v) => {
      const i = v - p.start;
      if (i < 0 || i >= p.count) return;
      any = true;
      for (let k = 0; k < 4; k++) {
        const w = skin.shares[v * 4 + k];
        skinIndex.array[i * 4 + k] = w > 0 ? m.order.get(skin.bones[v * 4 + k]) ?? 0 : 0;
        skinWeight.array[i * 4 + k] = w;
      }
      paint(v, color.array, i * 3);
    };
    if (some) some.forEach(put);
    else for (let v = p.start; v < p.start + p.count; v++) put(v);
    if (any) skinIndex.needsUpdate = skinWeight.needsUpdate = color.needsUpdate = true;
  }
  posed = null;
  view.redraw();
}

// ---------- colours (the same as `z3d animate look --weights`) ----------

const RAMP = [[0.1, 0.25, 0.95], [0.05, 0.75, 0.9], [0.2, 0.8, 0.25], [0.98, 0.82, 0.1], [0.9, 0.1, 0.08]], NOT = [0.36, 0.37, 0.4];
const own = (order) => {
  const hue = ((order * 0.618034) % 1) * 6, light = [0.56, 0.7, 0.44][order % 3], strong = 0.72 * (1 - Math.abs(2 * light - 1)), x = strong * (1 - Math.abs((hue % 2) - 1));
  return [[strong, x, 0], [x, strong, 0], [0, strong, x], [0, x, strong], [x, 0, strong], [strong, 0, x]][Math.min(5, Math.floor(hue))].map((c) => (c + light - strong / 2) ** 2.2);
};
let known = new Map();
const colorOf = (bone) => {
  if (!known.has(bone)) known.set(bone, own(app.rig.nodes.slice(0, bone).filter((n) => n.bone).length));
  return known.get(bone);
};
function paint(v, out, at) {
  const one = set.show === 'one' ? app.node : null;
  if (one === null) {
    out[at] = out[at + 1] = out[at + 2] = 0;
    for (let k = 0; k < 4; k++) {
      const w = skin.shares[v * 4 + k];
      if (w > 0) colorOf(skin.bones[v * 4 + k]).forEach((c, j) => { out[at + j] += c * w; });
    }
    return;
  }
  let w = 0;
  for (let k = 0; k < 4; k++) if (skin.bones[v * 4 + k] === one) w += skin.shares[v * 4 + k];
  const x = Math.min(1, w) * 4, k = Math.min(3, Math.floor(x)), held = Math.min(1, w / 0.01);
  for (let j = 0; j < 3; j++) out[at + j] = NOT[j] ** 2.2 * (1 - held) + (RAMP[k][j] + (RAMP[k + 1][j] - RAMP[k][j]) * (x - k)) ** 2.2 * held;
}

// Lit from the eye, so a colour means the same on every side.
const colours = new T.MeshStandardMaterial({ vertexColors: true, side: T.DoubleSide, toneMapped: false });
colours.onBeforeCompile = (s) => { s.fragmentShader = s.fragmentShader.replace('#include <opaque_fragment>', 'outgoingLight = diffuseColor.rgb * (0.42 + 0.58 * abs(normal.z));\n#include <opaque_fragment>'); };
const coloured = () => app.tab === 'weights' && set.show !== 'model' && skin;
function dress() {
  if (skin) for (const p of skin.parts) for (const m of p.meshes) m.object.material = coloured() ? colours : m.plain;
  view.redraw();
}

// ---------- keeping up with the file ----------

/** Called when the model on screen was loaded anew. */
export function forget() {
  [skin, found, stale, posed] = [null, null, true, null];
  known = new Map();
}
/** Called when the model's file changed. False when it's another shape, to be loaded anew. */
export async function refresh() {
  stale = true;
  if (!skin) return false;
  const now = await read();
  if (now.shape !== skin.shape || now.count !== skin.count) return false;
  Object.assign(skin, { bones: now.bones, shares: now.shares });
  show();
  return true;
}
async function ready() {
  if (skin) return;
  const s = await read();
  join(s);
  skin = s;
  show();
}

// ---------- the brush ----------

let posed = null;
/** Where every point is in the pose on screen. */
function places() {
  if (posed) return posed;
  posed = new Float32Array(skin.count * 3);
  const v = new T.Vector3();
  for (const p of skin.parts) for (const { object } of p.meshes.slice(0, 1)) {
    object.updateWorldMatrix(true, false);
    for (let i = 0; i < p.count; i++) object.getVertexPosition(i, v).applyMatrix4(object.matrixWorld).toArray(posed, (p.start + i) * 3);
  }
  return posed;
}
on('posed', () => { posed = null; });

/** The spot on the surface under the pointer: where it is now, and where it is at rest. */
function under(x, y) {
  const at = places(), { from, way } = view.ray(x, y);
  let best = null;
  const [ox, oy, oz] = from.toArray(), [dx, dy, dz] = way.toArray();
  for (const p of skin.parts) {
    if (!p.meshes.length || !p.meshes[0].object.visible) continue;
    const index = p.meshes[0].object.geometry.index, n = index ? index.count : p.count;
    for (let t = 0; t + 2 < n; t += 3) {
      const [a, b, c] = [0, 1, 2].map((k) => (p.start + (index ? index.array[t + k] : t + k)) * 3);
      const ex = at[b] - at[a], ey = at[b + 1] - at[a + 1], ez = at[b + 2] - at[a + 2], fx = at[c] - at[a], fy = at[c + 1] - at[a + 1], fz = at[c + 2] - at[a + 2];
      const px = dy * fz - dz * fy, py = dz * fx - dx * fz, pz = dx * fy - dy * fx, det = ex * px + ey * py + ez * pz;
      if (Math.abs(det) < 1e-14) continue;
      const sx = ox - at[a], sy = oy - at[a + 1], sz = oz - at[a + 2], u = (sx * px + sy * py + sz * pz) / det;
      if (u < 0 || u > 1) continue;
      const qx = sy * ez - sz * ey, qy = sz * ex - sx * ez, qz = sx * ey - sy * ex, w = (dx * qx + dy * qy + dz * qz) / det;
      if (w < 0 || u + w > 1) continue;
      const far = (fx * qx + fy * qy + fz * qz) / det;
      if (far > 0 && (!best || far < best.far)) best = { far, a, b, c, u, w, part: p };
    }
  }
  if (!best) return null;
  const { a, b, c, u, w } = best, mix = (list) => new T.Vector3(...[0, 1, 2].map((k) => list[a + k] * (1 - u - w) + list[b + k] * u + list[c + k] * w));
  return { now: mix(at), rest: view.toPeople(mix(skin.rest)), part: best.part };
}

const box = document.getElementById('view');
let stroke = null, over = null;
const painting = () => app.tab === 'weights' && set.paint && skin && !app.playing;
const toolOf = (e) => (e.altKey ? 'remove' : e.shiftKey ? 'smooth' : set.tool);
const op = (s, dabs) => ({ op: 'weights-paint', tool: s.tool, ...(s.tool === 'smooth' ? {} : { bone: app.rig.nodes[s.bone].key }), radius: set.radius, strength: set.strength, mirror: set.mirror, ...(s.part ? { part: s.part } : {}), dabs });

/** Sends the dabs made since the last answer, and shows what they did. */
async function send(s) {
  if (s.busy) return;
  s.busy = true;
  try {
    while (s.next.length && !s.failed) {
      const dabs = s.next.splice(0);
      const bytes = await api('brush', { body: op(s, dabs), raw: true }), v = new DataView(bytes), some = [];
      for (let at = 0; at < bytes.byteLength; at += 4 + HELD) {
        const i = v.getUint32(at, true);
        some.push(i);
        for (let k = 0; k < 4; k++) {
          skin.bones[i * 4 + k] = v.getUint16(at + 4 + k * 2, true);
          skin.shares[i * 4 + k] = v.getFloat32(at + 12 + k * 4, true);
        }
      }
      show(some);
    }
  } catch (e) { s.failed = true; say(e.message, true); }
  s.busy = false;
  s.idle?.();
}

function dab(e) {
  const r = box.getBoundingClientRect(), x = e.clientX - r.left, y = e.clientY - r.top, step = Math.max(3, view.pixels(over?.now, set.radius) * 0.3);
  const last = stroke.last ?? [x, y], far = Math.hypot(x - last[0], y - last[1]), first = !stroke.last;
  if (!first && far < step) return;
  const n = first ? 1 : Math.floor(far / step);
  for (let k = 1; k <= n; k++) {
    const hit = under(last[0] + ((x - last[0]) * k) / n, last[1] + ((y - last[1]) * k) / n);
    if (!hit) continue;
    stroke.dabs.push(hit.rest);
    stroke.next.push(hit.rest);
  }
  stroke.last = [x, y];
  send(stroke);
}

box.addEventListener('pointerdown', (e) => {
  if (!painting() || e.button !== 0 || e.target.id !== 'scene') return;
  const r = box.getBoundingClientRect();
  over = under(e.clientX - r.left, e.clientY - r.top);
  // Beside the character the mouse looks round, as always.
  if (!over) return;
  const tool = toolOf(e);
  e.stopPropagation();
  e.preventDefault();
  if (tool !== 'smooth' && app.node === null) return say('Choose the joint to paint in the list on the left', true);
  stroke = { tool, bone: app.node, part: set.part, dabs: [], next: [], last: null };
  box.setPointerCapture(e.pointerId);
  dab(e);
}, true);
box.addEventListener('pointermove', (e) => {
  if (!painting()) { if (over) { over = null; view.redraw(); } return; }
  if (stroke) { e.stopPropagation(); dab(e); }
  if (e.buttons && !stroke) return;
  const r = box.getBoundingClientRect();
  over = under(e.clientX - r.left, e.clientY - r.top);
  view.redraw();
}, true);
box.addEventListener('pointerup', async (e) => {
  if (!stroke) return;
  e.stopPropagation();
  const s = stroke;
  stroke = null;
  if (s.busy) await new Promise((done) => { s.idle = done; });
  if (s.failed || !s.dabs.length || !(await app.apply([op(s, s.dabs)]))) { await refresh(); }
}, true);

/** The ring that shows the brush. */
export function ring(ink) {
  if (!painting() || !over) return;
  const [x, y] = view.onScreen(over.now);
  ink.strokeStyle = '#14171acc';
  ink.lineWidth = 3;
  ink.beginPath();
  ink.arc(x, y, Math.max(3, view.pixels(over.now, set.radius)), 0, 7);
  ink.stroke();
  ink.strokeStyle = '#fff';
  ink.lineWidth = 1.2;
  ink.stroke();
}
export function key(k) {
  if (!painting() || (k !== '[' && k !== ']')) return false;
  set.radius = +Math.min(0.5, Math.max(0.005, set.radius * (k === ']' ? 1.2 : 1 / 1.2))).toFixed(3);
  emit('weights');
  view.redraw();
  return true;
}

// ---------- the panel ----------

const button = (text, f, title = '', className = '') => el('button', { textContent: text, onclick: f, title, className });
const wrap = (...inside) => el('div', { className: 'wrap' }, ...inside);
const soft = (text) => el('p', { className: 'soft', textContent: text });
const pick = (list, value, f) => el('select', { onchange: (e) => f(e.target.value) }, list.map(([v, t]) => el('option', { value: v, textContent: t, selected: v === value })));
const again = () => emit('weights');

/** Shows a test pose, or a frame of the clip again. */
async function pose(name, query = { name }) {
  set.stance = name;
  if (name) { app.still = new Float32Array(await api('stance', { raw: true, ...query })); app.goTo(app.frame); } else { app.still = null; app.goTo(app.frame); }
  again();
}
async function goTo(t) {
  const bone = app.rig.nodes.findIndex((n) => n.body === (t.wrong ?? t.between?.[0]) || n.label === (t.wrong ?? t.between?.[0]));
  if (bone >= 0) { set.show = 'one'; app.select(bone); }
  if (t.frame !== undefined && app.state.clips.some((c) => c.name === t.pose)) {
    await pose('');
    if (app.clip !== t.pose) await app.showClip(t.pose);
    app.goTo(t.frame);
  } else await pose(t.pose, { trouble: t.id });
  const at = near(t);
  if (at) view.closer(at, Math.max(t.radius * 4, 0.35));
  show();
  dress();
}
/** Where a trouble's middle is in the pose on screen: that of the point nearest to it at rest. */
function near(t) {
  const list = places();
  let best = Infinity, at = null;
  for (let v = 0; v < skin.count; v++) {
    const p = view.toPeople(new T.Vector3().fromArray(skin.rest, v * 3)), d = Math.hypot(p[0] - t.at[0], p[1] - t.at[1], p[2] - t.at[2]);
    if (d < best) [best, at] = [d, v];
  }
  return at === null ? null : new T.Vector3().fromArray(list, at * 3);
}

let working = false;
async function mend(ops) {
  if (working) return;
  working = true;
  again();
  const r = await app.apply(ops.map((o) => (set.keep && o.op !== 'weights-paint' ? { ...o, keep: true } : o)));
  working = false;
  const d = r?.done.at(-1);
  if (d?.now) say(`Score ${d.score_before} to ${d.now.score}${d.not_mended ? `, ${d.not_mended.length} not mended` : ''}${d.starting_over_scores ? `. "Work out again" would come to ${Math.min(...d.starting_over_scores.map((o) => o.score))}` : ''}`);
  again();
}

export async function panel() {
  await ready();
  dress();
  if (stale) {
    found = await api('weights');
    stale = false;
  }
  const joint = app.node !== null ? app.rig.nodes[app.node] : null, name = joint ? joint.body ?? joint.label : null;
  const parts = [['', skin.parts.length > 1 ? 'every part' : skin.parts[0]?.name ?? ''], ...(skin.parts.length > 1 ? [...new Set(skin.parts.map((p) => p.name))].map((n) => [n, n]) : [])], part = set.part ? { part: set.part } : {};
  const slide = (label, k, min, max, step, unit) => {
    const range = el('input', { type: 'range', min, max, step, value: set[k] }), says = el('span', { className: 'soft', textContent: unit(set[k]) });
    range.setAttribute('aria-label', label);
    range.oninput = () => { set[k] = +range.value; says.textContent = unit(set[k]); view.redraw(); };
    return row(label, range, says);
  };
  const tick = (label, k, title, more = () => {}) => el('label', { className: 'check', title }, el('input', { type: 'checkbox', checked: set[k], onchange: (e) => { set[k] = e.target.checked; more(); } }), label);
  const bad = found.troubles.filter((t) => t.bad), slight = found.troubles.filter((t) => !t.bad);
  const entry = (t) => el('div', { className: `found trouble${t.bad ? '' : ' slight'}` }, el('div', { textContent: `${t.part}: ${t.what}` }),
    wrap(button('Show', () => goTo(t), 'Goes to the pose it\'s worst in, close up'), button('Fix', () => mend([{ op: 'weights-fix', trouble: t.id }]), 'Tries what usually helps and keeps the best', 'fix')));
  return [
    row('Show', pick([['all', 'Every bone, a colour each'], ['one', name ? `Only the ${name}` : 'One joint: choose it on the left'], ['model', 'The model as it is']], set.show, (v) => { set.show = v; show(); dress(); again(); })),
    set.show === 'one' && el('div', { className: 'ramp' }, el('span', { textContent: 'none' }), el('i'), el('span', { textContent: 'all of it' })),
    row('Pose', pick([['', app.clip ? 'The clip' : 'At rest'], ...skin.poses.map((p) => [p, p[0].toUpperCase() + p.slice(1)]), ...(set.stance && !skin.poses.includes(set.stance) ? [[set.stance, set.stance]] : [])], set.stance, pose)),
    el('h3', { textContent: bad.length ? `${bad.length} bad ${bad.length === 1 ? 'spot' : 'spots'}` : 'No bad spots' }),
    soft(`Looked at in ${found.poses.length} test poses and animations. Score ${found.score}: 0 is clean.`),
    found.troubles.length > 0 && wrap(button(working ? 'Working...' : 'Fix all', () => mend([{ op: 'weights-fix', ...part }]), 'Mends what it can, and keeps only what moves better', 'main')),
    ...bad.map(entry),
    slight.length > 0 && el('details', {}, el('summary', { textContent: `${slight.length} slight ${slight.length === 1 ? 'one' : 'ones'}` }), ...slight.map(entry)),
    el('h3', { textContent: 'Paint' }),
    wrap(button(set.paint ? 'Painting' : 'Paint', () => { set.paint = !set.paint; if (set.paint && name) set.show = 'one'; show(); dress(); again(); }, 'The mouse paints on the character. Beside it, it still looks round', set.paint ? 'on' : ''),
      ...[['add', 'Add'], ['remove', 'Remove'], ['smooth', 'Smooth']].map(([v, t]) => button(t, () => { set.tool = v; again(); }, { add: 'The joint holds more here', remove: 'The joint holds less here (Alt)', smooth: 'Evens all bones out (Shift)' }[v], set.tool === v ? 'on' : ''))),
    soft(set.tool === 'smooth' ? 'Evens out the bones under the brush.' : name ? `Paints the ${name}. Choose another joint on the left.` : 'Choose the joint to paint on the left.'),
    slide('Size', 'radius', 0.005, 0.3, 0.005, (v) => `${(v * 100).toFixed(1)} cm`), slide('Strength', 'strength', 0.02, 1, 0.02, (v) => `${Math.round(v * 100)}%`),
    wrap(tick('Both sides', 'mirror', 'Paints the other side the same, with its own joint')),
    el('h3', { textContent: 'Repair' }),
    row('On', pick(parts, set.part, (v) => { set.part = v; again(); })),
    name && wrap(button(`Take the ${name} off`, () => mend([{ op: 'weights-take-off', bones: [joint.key], ...part }]), 'What else holds the points takes over'), button(`Give it to the ${name}`, () => (set.part || skin.parts.length === 1 ? mend([{ op: 'weights-give', to: joint.key, ...part }]) : say('Choose the part first', true)), 'All of the part: a hat to the head'), button(`Smooth round the ${name}`, () => mend([{ op: 'weights-smooth', near: joint.key, radius: 0.12, ...part }]))),
    wrap(button('Left side to right', () => mend([{ op: 'weights-mirror', from: 'left', ...part }]), 'The character\'s own left'), button('Right side to left', () => mend([{ op: 'weights-mirror', from: 'right', ...part }]))),
    wrap(button('Work out again', () => mend([{ op: 'weights-again', ...part }]), 'From where the bones are. What was good there goes too')),
    el('p', {}, tick('Keep a change that moves worse', 'keep', 'Otherwise it is taken back')),
  ];
}

on('select', () => { if (app.tab === 'weights' && skin) { if (set.show === 'one') show(); again(); } });
on('tab', () => { if (app.tab !== 'weights' && app.still) pose(''); dress(); });
