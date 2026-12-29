// The right side: numbers for what's selected, hands, face, pictures, props, every operation as a
// form, checks and the history.
import { app, on, emit, el, row, say, api, wide } from './core.js';
import { panel as weights } from './weights.js';
import { grip } from './view.js';
import { frameOf } from './timeline.js';

const panel = document.getElementById('panel'), tabs = document.getElementById('tabs');
const TABS = { pose: 'Pose', props: 'Props', actions: 'Actions', weights: 'Weights', check: 'Check', history: 'History' };
const shut = new Set(['picture', 'face']);
let goal = null, now = null, ops = null, chosen = 'import', filled = {};

const button = (text, f, title = '', className = '') => el('button', { textContent: text, onclick: f, title, className });
const wrap = (...inside) => el('div', { className: 'wrap' }, ...inside);
const soft = (text) => el('p', { className: 'soft', textContent: text });
const fold = (id, title, ...inside) => {
  const d = el('details', { id: `fold-${id}`, open: !shut.has(id) }, el('summary', {}, el('h3', { textContent: title, style: 'display:inline' })), ...inside);
  d.ontoggle = () => (d.open ? shut.delete(id) : shut.add(id));
  return d;
};
/** A slider with its number. It shows what it does while it's dragged, and does it when let go. */
function slide(name, value, [min, max, step], op) {
  const range = el('input', { type: 'range', min, max, step, value }), number = el('input', { type: 'number', step, value: +(+value).toFixed(3) });
  range.setAttribute('aria-label', name);
  number.setAttribute('aria-label', name);
  range.oninput = () => { number.value = range.value; app.preview([op(+range.value)]); };
  range.onchange = () => app.apply([op(+range.value)]);
  number.onchange = () => app.apply([op(+number.value || 0)]);
  return row(name, range, number);
}

export function open(what) {
  shut.delete(what);
  const was = app.tab;
  app.tab = TABS[what] ? what : 'pose';
  if (was !== app.tab) emit('tab');
  goal = TABS[what] ? null : what;
  paint();
}

async function paint() {
  tabs.replaceChildren(...Object.entries(TABS).map(([k, v]) => el('button', { textContent: v, className: k === app.tab ? 'on' : '', onclick: () => open(k) })));
  if (!app.state || !app.rig) return panel.replaceChildren(soft('Start with New: pick a character in the game.'));
  const top = panel.scrollTop, tab = app.tab;
  try {
    const inside = await { pose, props, actions, weights, check, history }[tab]();
    if (tab !== app.tab) return;
    panel.replaceChildren(...inside.flat().filter(Boolean));
    panel.scrollTop = top;
    const at = goal && document.getElementById(`fold-${goal}`);
    if (at) {
      at.scrollIntoView();
      goal = null;
    }
  } catch (e) { panel.replaceChildren(el('p', { textContent: e.message })); }
}

// ---------- pose ----------

async function pose() {
  if (!app.clip) return [soft('Make a clip with +, or drop an animation file on the window.')];
  now = await api('pose');
  return [joint(), hands(), face(), await picture()];
}

function joint() {
  const i = app.node, whole = (action, more) => app.apply([{ op: 'pose', action, ...more }]);
  const all = wrap(
    button('Copy pose', () => { app.keys.clear(); copy(); }), button('Paste', () => paste(false)), button('Paste flipped', () => paste(true), 'Left and right swapped: the other half of a walk'),
    button('Flip', () => whole('flip'), 'Swaps left and right on this frame'), button('Rest', () => whole('rest'), 'Puts the whole body back to its resting pose'),
  );
  if (i === null) return fold('joint', 'Whole body', soft('Click a joint to pose it. The squares are hands and feet.'), all);
  const n = app.rig.nodes[i], b = now.bones[i], g = grip(i), out = [];
  if (g.limb && g.move === 'reach') {
    const f = Math.round(app.frame), clip = app.clipHead(), k = (clip.pins ?? []).findIndex((p, k) => p.limb === g.limb.id && p.from <= f && f <= clip.pin_ends[k]);
    const pin = clip.pins?.[k];
    out.push(wrap(...(pin
      ? [button('Let go here', () => app.apply([{ op: 'unpin', limb: g.limb.id }]), 'Ends the pin on this frame'), el('label', { className: 'check' }, el('input', { type: 'checkbox', checked: pin.hold_angle, onchange: (e) => app.apply([{ op: 'pin-change', limb: g.limb.id, hold_angle: e.target.checked }]) }), 'Holds its angle')]
      : [button('Pin from here', () => app.apply([{ op: 'pin', limb: g.limb.id }]), 'Holds it exactly in place while the body moves')])));
    if (pin) out.push(row('Eases over', el('input', { type: 'number', min: 0, value: pin.ease, onchange: (e) => app.apply([{ op: 'pin-change', limb: g.limb.id, ease: Math.max(0, Math.round(+e.target.value)) }]) }), 'frames'));
  }
  if (b && (g.move === 'reach' || g.move === 'move')) {
    const h = app.rig.height / app.rig.metre;
    ['Left', 'Up', 'Forward'].forEach((name, k) => out.push(slide(name, b.at[k], k === 1 ? [0, +(h * 1.4).toFixed(2), 0.005] : [-+h.toFixed(2), +h.toFixed(2), 0.005], (v) => {
      const to = b.at.map((x, j) => (j === k ? v : x));
      return g.move === 'reach' ? { op: 'reach', limb: g.limb.id, to, ...wide() } : { op: 'move', bone: n.key, to, ...wide() };
    })));
  }
  if (b) {
    const words = { pitch: 'Pitch', yaw: 'Yaw', roll: 'Roll' };
    for (const k of ['pitch', 'yaw', 'roll']) out.push(slide(words[k], b.turn[k], [-180, 180, 1], (v) => ({ op: 'turn', bones: { [n.key]: { ...b.turn, [k]: v } }, ...wide() })));
    out.push(wrap(button('Back to rest', () => app.apply([{ op: 'turn', bones: { [n.key]: { pitch: 0, yaw: 0, roll: 0 } }, ...wide() }])),
      button('Delete its keys here', () => { const f = Math.round(app.frame); app.apply([{ op: 'keys', action: 'delete', bones: [n.key], frames: [f, f] }]); })));
  }
  const missed = g.limb && now.missed?.[g.limb.id];
  if (missed) out.push(soft('It can\'t get to where it\'s pinned: bring the body closer.'));
  return [fold('joint', n.body ? `${n.body[0].toUpperCase()}${n.body.slice(1)}` : n.label, soft(`${n.label}. Degrees from rest: pitch + bends forward, yaw + turns to its left, roll + tilts to its left.`), ...out), fold('whole', 'Whole body', all)];
}

const SHAPES = ['open', 'wide', 'relaxed', 'fist', 'grip', 'point', 'peace', 'thumb-up'];
function hands() {
  const sides = Object.keys(now.hands ?? {});
  if (!sides.length) return null;
  return fold('hands', 'Hands', ...sides.flatMap((side) => {
    const op = (more) => ({ op: 'hand', side, ...more, ...wide() });
    const fingers = now.hands[side], names = ['thumb', 'index', 'middle', 'ring', 'little'];
    return [
      el('p', { className: side, textContent: side === 'left' ? 'Left hand' : 'Right hand' }), wrap(...SHAPES.map((shape) => button(shape, () => app.apply([op({ shape })])))),
      ...fingers.map((f, k) => slide(names[k], +(f.bend.reduce((a, b) => a + b, 0) / f.bend.length).toFixed(2), [0, 1, 0.01], (v) => op({ fingers: { [names[k]]: v } }))),
      slide('Fanned out', +(fingers.slice(1).reduce((a, f) => a + (f.spread ?? 0), 0) / Math.max(1, fingers.length - 1)).toFixed(2), [-1, 1, 0.01], (v) => op({ spread: v })),
    ];
  }));
}

function face() {
  const { shapes, nodes } = app.rig;
  if (!shapes.length) return null;
  const from = Math.round(app.frame) * (nodes.length * 13 + shapes.length + app.state.props.length * 16) + nodes.length * 13;
  return fold('face', 'Face', ...shapes.map((s, k) => slide(s.name, +(app.bake[from + k] ?? 0).toFixed(3), [0, 1, 0.01], (v) => ({ op: 'face', shapes: { [s.name]: v }, ...wide() }))));
}

// ---------- posing from a picture ----------

const POINTS = ['nose', 'neck', 'right_shoulder', 'right_elbow', 'right_wrist', 'left_shoulder', 'left_elbow', 'left_wrist', 'right_hip', 'right_knee', 'right_ankle', 'left_hip', 'left_knee', 'left_ankle', 'right_eye', 'left_eye', 'right_ear', 'left_ear'];
const LINES = [[1, 2], [1, 5], [2, 3], [3, 4], [5, 6], [6, 7], [1, 8], [8, 9], [9, 10], [1, 11], [11, 12], [12, 13], [1, 0], [0, 14], [14, 16], [0, 15], [15, 17]];
/** Someone standing with their arms down, as parts of the picture's height, seen from the front. */
const START = { nose: [0, 0.13], neck: [0, 0.22], shoulder: [0.09, 0.23], elbow: [0.13, 0.37], wrist: [0.15, 0.5], hip: [0.05, 0.52], knee: [0.055, 0.73], ankle: [0.06, 0.93], eye: [0.015, 0.11], ear: [0.035, 0.12] };
let points = null;

async function picture() {
  const f = Math.round(app.frame), p = app.clipHead().pictures?.find((q) => q.frame === f);
  const file = el('input', { type: 'file', accept: 'image/png,image/jpeg,image/webp', hidden: true, onchange: () => app.bring([...file.files]) });
  const add = button(p ? 'Other picture' : 'Choose a picture', () => file.click());
  if (!p) { points = null; return fold('picture', 'From a picture', soft('Put a picture of a pose on this frame, mark its joints, and the body takes the pose.'), add, file); }
  const img = new Image();
  img.src = URL.createObjectURL(new Blob([await api('picture', { raw: true })]));
  await img.decode().catch(() => {});
  const id = `${app.clip}|${f}|${p.file}`;
  if (points?.id !== id) {
    points = { id, at: {} };
    POINTS.forEach((n) => {
      const [side, part] = n.includes('_') ? n.split('_') : [null, n], [x, y] = START[part];
      const away = side === null ? 0 : (side === 'left' ? 1 : -1) * (Math.abs(p.view) > 90 ? -1 : 1);
      points.at[n] = p.points[n]?.slice() ?? [img.naturalWidth / 2 + x * away * img.naturalHeight, y * img.naturalHeight];
    });
  }
  const shot = el('canvas', { id: 'shot', width: img.naturalWidth, height: img.naturalHeight }), ink = shot.getContext('2d'), name = el('span', { className: 'soft' });
  const r = Math.max(img.naturalWidth, img.naturalHeight) / 75;
  const color = (n) => (n.startsWith('left') ? '#4d9dff' : n.startsWith('right') ? '#ff6a5c' : '#fff');
  const draw = () => {
    ink.drawImage(img, 0, 0);
    ink.lineWidth = r / 2.5;
    for (const [a, b] of LINES) {
      ink.strokeStyle = color(POINTS[b]);
      ink.beginPath();
      ink.moveTo(...points.at[POINTS[a]].slice(0, 2));
      ink.lineTo(...points.at[POINTS[b]].slice(0, 2));
      ink.stroke();
    }
    for (const n of POINTS) {
      ink.fillStyle = color(n);
      ink.strokeStyle = '#111';
      ink.beginPath();
      ink.arc(points.at[n][0], points.at[n][1], r, 0, 7);
      ink.fill();
      ink.stroke();
    }
  };
  draw();
  const spot = (e) => { const b = shot.getBoundingClientRect(); return [((e.clientX - b.left) / b.width) * shot.width, ((e.clientY - b.top) / b.height) * shot.height]; };
  let held = null;
  const closest = (e) => { const [x, y] = spot(e); return POINTS.map((n) => [Math.hypot(points.at[n][0] - x, points.at[n][1] - y), n]).sort((a, b) => a[0] - b[0])[0]; };
  shot.onpointerdown = (e) => { const [d, n] = closest(e); if (d < r * 4) { held = n; shot.setPointerCapture(e.pointerId); } };
  shot.onpointermove = (e) => {
    name.textContent = (held ?? closest(e)[1]).replace('_', ' ');
    if (!held) return;
    const [x, y] = spot(e);
    [points.at[held][0], points.at[held][1]] = [Math.round(x), Math.round(y)];
    draw();
  };
  shot.onpointerup = () => { held = null; };
  const view = el('select', { onchange: () => app.apply([{ op: 'picture', view: +view.value }]) }, [[0, 'its front'], [90, 'its left'], [180, 'its back'], [-90, 'its right']].map(([v, t]) => el('option', { value: v, textContent: t, selected: v === p.view })));
  const read = el('input', { type: 'file', accept: '.json', hidden: true, onchange: async () => {
    try { await app.apply([{ op: 'pose-from', file: (await api('drop', { body: read.files[0], bytes: true, name: read.files[0].name })).path }]); points = null; paint(); } catch (e) { say(e.message, true); }
  } });
  return fold('picture', 'From a picture', soft('Drag each joint to where it is in the picture. Blue is the character\'s own left, red its right.'), shot, name, row('It shows', view),
    wrap(button('Take this pose', () => app.apply([{ op: 'pose-from', points: points.at }]), '', 'main'), button('Read OpenPose file', () => read.click()), add, button('Remove', () => app.apply([{ op: 'picture', remove: true }]))), file, read);
}

// ---------- props ----------

async function props() {
  const bones = app.rig.nodes.filter((n) => n.bone && !n.finger), list = await api('files', { file: null, clip: null, frame: null });
  const pick = (value, f, extra = []) => el('select', { onchange: (e) => f(e.target.value) }, extra.map(([v, t]) => el('option', { value: v, textContent: t, selected: v === value })), bones.map((n) => el('option', { value: n.key, textContent: n.body ?? n.label, selected: n.key === value })));
  const out = app.state.props.map((p) => {
    const op = (more) => ({ op: 'prop', name: p.name, ...more });
    const at = (k) => (v) => op({ at: p.at.map((x, j) => (j === k ? v : x)) });
    const to = pick('', () => {}, [['none', 'nowhere (gone)'], ['always', 'its usual place, always']]);
    const f = Math.round(app.frame);
    return fold(`prop ${p.name}`, p.name, soft(p.model === 'sword' ? 'The built-in sword' : p.model),
      row('On', pick(p.bone, (bone) => app.apply([op({ bone })]))), row('Model', el('select', { onchange: (e) => app.apply([op({ model: e.target.value })]) }, ['sword', ...list.models].map((m) => el('option', { textContent: m, selected: m === p.model })))),
      ...['Left', 'Up', 'Forward'].map((n, k) => slide(n, p.at[k], [-0.5, 0.5, 0.002], at(k))),
      ...['pitch', 'yaw', 'roll'].map((k) => slide(k[0].toUpperCase() + k.slice(1), Math.round(p.turn[k] * 10) / 10, [-180, 180, 1], (v) => op({ turn: { ...p.turn, [k]: v } }))),
      slide('Size', p.size, [0.05, 4, 0.01], (v) => op({ size: v })),
      wrap(button('Close the fingers round it', () => app.apply([op({ grip: true })])), button('Remove', () => app.apply([{ op: 'prop-remove', name: p.name }]))),
      app.clip && [row(`From ${f} on`, to), wrap(button(`Move it there from frame ${f}`, () => app.apply([{ op: 'prop-move', prop: p.name, bone: to.value, ...(to.value === 'always' || !f ? {} : { from: f }) }])))]);
  });
  const model = el('select', {}, [['sword', 'The built-in sword'], ...list.models.map((m) => [m, m])].map(([v, t]) => el('option', { value: v, textContent: t })));
  const name = el('input', { value: 'Sword' });
  model.onchange = () => { name.value = model.value === 'sword' ? 'Sword' : model.value.split('/').pop().replace(/\.\w+$/, ''); };
  const hand = pick(bones.find((n) => n.body === 'right hand')?.key, () => {});
  return [...out, el('h3', { textContent: out.length ? 'Another prop' : 'Put something in a hand' }), row('Model', model), row('Name', name), row('On', hand), wrap(button('Add', () => app.apply([{ op: 'prop', name: name.value.trim(), model: model.value, bone: hand.value, ...(app.clip ? { grip: /hand/.test(hand.selectedOptions[0]?.textContent) } : {}) }]), '', 'main'))];
}

// ---------- every operation, as agents have them ----------

const LISTS = {
  limb: () => app.state.limbs.map((l) => l.id), animation: () => app.state.clips.map((c) => c.name), clip: () => app.state.clips.map((c) => c.name), prop: () => app.state.props.map((p) => p.name),
  bone: () => app.rig.nodes.filter((n) => n.bone).map((n) => n.body ?? n.key), bones: () => app.rig.nodes.filter((n) => n.bone).map((n) => n.body ?? n.key),
};
async function actions() {
  ops ??= (await api('ops')).ops.map((o) => ({ ...o, name: o.op }));
  const op = ops.find((o) => o.name === chosen) ?? ops[0], groups = new Map();
  for (const o of ops) groups.set(o.group, [...(groups.get(o.group) ?? []), o]);
  const pick = el('select', { onchange: () => { chosen = pick.value; filled = {}; paint(); } }, [...groups].map(([g, list]) => el('optgroup', { label: g }, list.map((o) => el('option', { value: o.name, textContent: o.name, selected: o === op })))));
  const shared = new Set(['clip', 'frame']);
  const fields = op.fields.filter((f) => !shared.has(f.name)).map((f) => {
    const value = filled[f.name] ?? '', keep = (e) => { filled[f.name] = e.target.value; };
    const choice = f.is.startsWith('one of ') ? f.is.slice(7).split(', ') : f.is === 'true or false' ? ['true', 'false'] : null;
    const eg = op.example[f.name], known = LISTS[f.name !== 'name' ? f.name : /clip/.test(op.name) ? 'clip' : op.name.startsWith('prop') ? 'prop' : ''];
    const input = choice
      ? el('select', { onchange: keep }, ['', ...choice].map((v) => el('option', { textContent: v, selected: v === value })))
      : el('input', { type: 'text', value, oninput: keep, placeholder: eg === undefined ? '' : typeof eg === 'string' ? eg : JSON.stringify(eg) });
    input.id = `field-${f.name}`;
    if (known && !choice) input.setAttribute('list', `list-${f.name}`);
    return el('div', {}, el('div', { className: 'row' }, el('label', { htmlFor: input.id, textContent: f.name + (f.needed ? ' *' : '') }), input),
      known && !choice && el('datalist', { id: `list-${f.name}` }, [...new Set(known())].map((v) => el('option', { value: v }))), soft(f.about));
  });
  const make = () => {
    const out = { op: op.name };
    for (const f of op.fields) {
      const t = `${filled[f.name] ?? ''}`.trim();
      if (!t) continue;
      const list = t.replace(/^\[|\]$/g, '').split(',').map((s) => s.trim().replace(/^"|"$/g, '')).filter(Boolean);
      if (f.is === 'text' || f.is.startsWith('one of ')) out[f.name] = t;
      else if (f.is === 'true or false') out[f.name] = t === 'true';
      else if (f.is === 'a list of names') out[f.name] = list;
      else if (f.is.startsWith('a number') || f.is.startsWith('a whole')) out[f.name] = +t;
      else if (/^\[|^a list of frames|^\d+ numbers/.test(f.is)) out[f.name] = list.map(Number);
      else try { out[f.name] = JSON.parse(t); } catch { throw new Error(`${f.name} is written like ${JSON.stringify(op.example[f.name] ?? { pitch: 10 })}`); }
    }
    return out;
  };
  const go = async () => {
    try { const r = await app.apply([make()]); if (r) say(`Done: ${op.name}`); } catch (e) { say(e.message, true); }
  };
  return [el('p', { className: 'soft', textContent: 'Everything an agent can do, on this clip and frame.' }), row('Do', pick), el('p', { textContent: op.about }), ...fields, wrap(button('Do it', go, '', 'main'))];
}

// ---------- check and history ----------

/** The joint a finding is about: it names a bone or a limb. */
const where = (f) => app.state.limbs.find((l) => l.id === f.where)?.bones[2] ?? app.rig.nodes.findIndex((n) => n.key === f.where);
async function check() {
  if (!app.clip) return [soft('No clip to check yet.')];
  const r = await api('check');
  return [
    el('p', { textContent: r.ok ? 'Nothing looks wrong in this clip: no sliding or sinking feet, no jumps.' : 'These look wrong. Click one to go there.' }),
    ...r.findings.map((f) => el('button', { className: 'found', onclick: () => { if (where(f) >= 0) app.select(where(f)); app.goTo(f.frames[0]); } },
      el('div', { textContent: `${f.what}${f.centimetres ? ` (${f.centimetres} cm)` : ''}` }), el('div', { className: 'soft', textContent: `${app.rig.nodes[where(f)]?.body ?? f.where}, frames ${f.frames.join(' to ')}. ${f.fix}` }))),
    r.note && soft(r.note), r.more && soft(typeof r.more === 'string' ? r.more : `And ${r.more} more.`),
  ];
}

const WHO = { agent: 'Agent', person: 'You', file: 'Text editor' };
async function history() {
  const { steps, at } = app.state;
  const ago = (t) => { const s = Date.now() / 1000 - t; return s < 60 ? 'just now' : s < 3600 ? `${Math.floor(s / 60)} min ago` : s < 86400 ? `${Math.floor(s / 3600)} h ago` : `${Math.floor(s / 86400)} days ago`; };
  return [soft('Click a step to go back or forward to it. Agents\' changes are here too.'), ...steps.map((s, i) => el('button', { className: `step ${s.by}${i > at ? ' later' : ''}${i === at ? ' on' : ''}`, onclick: () => i !== at && app.undo(at - i) },
    el('span', { textContent: s.what }), el('small', { textContent: WHO[s.by] ?? s.by }), el('small', { textContent: s.clip ? `${s.clip}, frame ${s.frame}` : '' }), el('small', { textContent: ago(s.time) }))).reverse()];
}

// ---------- copying ----------

/** Copies the selected keys, or the whole pose on this frame. */
export function copy() {
  if (!app.clip) return;
  app.copied = { clip: app.clip, frame: Math.round(app.frame), keys: app.keys.size ? [...app.keys] : null };
  say(!app.keys.size ? 'Copied the pose' : app.keys.size === 1 ? 'Copied a key' : `Copied ${app.keys.size} keys`);
}
export function paste(flipped) {
  const c = app.copied, f = Math.round(app.frame);
  if (!c) return say('Copy a pose or some keys first');
  if (c.clip !== app.clip) return say(`That was copied in ${c.clip}. To take motion from another clip, use Actions, borrow`, true);
  if (c.keys && !flipped) return app.apply([{ op: 'keys', action: 'copy', only: c.keys, to: f }]);
  const from = c.keys ? Math.min(...c.keys.map(frameOf)) : c.frame;
  if (from === f && flipped) return app.apply([{ op: 'pose', action: 'flip' }]);
  if (from !== f) app.apply([{ op: 'pose', action: flipped ? 'copy-flipped' : 'copy', frame: from, to: [f] }, { op: 'clip', name: app.clip }]).then(() => app.goTo(f));
}

// ---------- the list of the body's parts, and when to draw again ----------

const ORDER = ['hips', 'spine', 'neck', 'head', 'shoulder', 'upper arm', 'lower arm', 'hand', 'thumb', 'index', 'middle', 'ring', 'little', 'upper leg', 'lower leg', 'foot', 'toes'];
/** From the hips up, then the left limbs, then the right, then what isn't a part of a body. */
const rank = (n) => (!n.body ? 1000 : (n.body.startsWith('left ') ? 100 : n.body.startsWith('right ') ? 200 : 0) + ORDER.findIndex((o) => n.body.replace(/^(left|right) /, '').startsWith(o)));

function body() {
  const place = document.getElementById('body');
  if (!app.rig) return place.replaceChildren();
  const parts = app.rig.nodes.map((n, i) => ({ n, i })).filter(({ n }) => n.bone && (app.show.all || (n.body && !n.finger))).sort((a, b) => rank(a.n) - rank(b.n) || a.i - b.i);
  place.replaceChildren(...parts.map(({ n, i }) => el('button', { className: `item${i === app.node ? ' on' : ''}`, title: n.label, onclick: () => app.select(i) }, el('span', { className: i === app.node ? '' : n.body?.split(' ')[0] ?? '', textContent: n.body ?? n.label }), el('span', { textContent: { reach: 'reaches', move: 'moves', bend: '' }[grip(i).move] ?? '' }))));
}

let soon = 0;
const later = () => { clearTimeout(soon); soon = setTimeout(paint, 60); };
on('state', () => { body(); later(); });
on('select', () => { body(); if (app.tab === 'pose') later(); });
on('weights', () => { if (app.tab === 'weights') later(); });
on('tool', body);
on('frame', () => { if (!app.playing && (app.tab === 'pose' || app.tab === 'props')) later(); });
paint();
