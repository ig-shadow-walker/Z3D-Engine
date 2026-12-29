// The page's main part: opens files, follows changes, plays, and sends every edit to z3d as the
// same operations `z3d animate do` takes.
import { app, on, emit, el, row, say, api } from './core.js';
import * as view from './view.js';
import * as timeline from './timeline.js';
import * as panels from './panels.js';
import * as weights from './weights.js';

const $ = (id) => document.getElementById(id);
let files = null, events = null;

// ---------- opening and following ----------

async function listFiles() {
  files = await api('files', { file: null, clip: null, frame: null });
  $('file').replaceChildren(...files.files.map((f) => el('option', { value: f, textContent: f })));
  $('file').value = app.file ?? '';
  $('file').hidden = !files.files.length;
  document.title = app.file ? `${app.file} - Animate` : 'Animate';
}

async function open(name) {
  stop();
  Object.assign(app, { file: name, state: null, rig: null, bake: null, clip: null, frame: 0, still: null, node: null, copied: null });
  weights.set.stance = '';
  app.keys.clear();
  history.replaceState(null, '', `#${encodeURIComponent(name)}`);
  $('file').value = name;
  document.title = `${name} - Animate`;
  try {
    const s = await api('state');
    app.clip = s.clips[0]?.name ?? null;
    await take(app.clip ? await api('state') : s);
  } catch (e) { say(e.message, true); }
  follow();
}

let shownModel = null;
/** Takes in the file as z3d has it now. */
async function take(state) {
  const old = app.state;
  app.state = state;
  if (!app.clipHead()) {
    app.clip = state.clips[0]?.name ?? null;
    app.frame = 0;
    if (app.clip) app.state = await api('state');
  }
  const model = `${app.file}|${state.model}`;
  if (shownModel !== model || !app.rig) {
    app.rig = await api('rig');
    weights.forget();
    await view.loadModel();
    shownModel = model;
  } else if (old?.model_at !== state.model_at && !(await weights.refresh())) {
    // The model's file was changed: by new weights, or made again.
    app.rig = await api('rig');
    if (app.node >= app.rig.nodes.length) app.node = null;
    weights.forget();
    await view.loadModel(true);
  }
  await view.loadProps();
  app.frame = Math.min(app.frame, app.clipHead()?.length ?? 0);
  for (const k of app.keys) {
    const at = k.lastIndexOf('@');
    if (!app.state.keys?.[k.slice(0, at)]?.some((x) => x[0] === +k.slice(at + 1))) app.keys.delete(k);
  }
  app.bake = new Float32Array(await api('bake', { raw: true }));
  view.pose(...app.shown());
  emit('state', old);
  emit('frame');
  see();
}

const steps = (s) => JSON.stringify([s?.steps, s?.at, s?.model, s?.model_at]);
let turn = Promise.resolve();
/** One thing at a time: an edit and an agent's change never cross. */
const inTurn = (f) => (turn = turn.then(f, f).catch((e) => say(e.message, true)));

function follow() {
  events?.close();
  events = new EventSource(`api/events?file=${encodeURIComponent(app.file ?? '')}`);
  let lost = false;
  events.onopen = () => {
    if (lost) location.reload();
  };
  events.onerror = () => {
    if (!lost) $('live').textContent = 'Not connected. Open again with: z3d animate open';
    $('live').classList.toggle('lost', (lost = true));
  };
  events.onmessage = ({ data }) => {
    if (data === 'files') return listFiles();
    inTurn(async () => {
      const now = await api('state');
      if (steps(now) === steps(app.state)) return;
      const step = now.steps[now.at], new_ = step && now.at !== app.state?.at && step.by !== 'person';
      if (new_ && $('follow').checked && step.clip && now.clips.some((c) => c.name === step.clip)) {
        stop();
        if (app.clip !== step.clip) app.keys.clear();
        [app.clip, app.frame] = [step.clip, step.frame ?? 0];
        await take(await api('state'));
        view.center(true);
      } else await take(now);
      if (new_) $('live').textContent = `${step.by === 'agent' ? 'Agent' : 'Text editor'}: ${step.what}${step.clip ? ` (${step.clip})` : ''}`;
    });
  };
}

let seeing = 0;
/** Tells agents what the person looks at (`z3d animate info`). */
function see() {
  clearTimeout(seeing);
  seeing = setTimeout(() => {
    const n = app.node !== null && app.rig?.nodes[app.node];
    api('see', { body: { clip: app.clip, frame: Math.round(app.frame), selected: n ? n.body ?? n.key : null, keys: [...app.keys].slice(0, 40) } }).catch(() => {});
  }, 300);
}

// ---------- changing things ----------

/** Does operations, the same ones agents use, on the frame that shows. */
app.apply = (ops) => inTurn(async () => {
  if (!app.file) return null;
  const clip = app.clip;
  const r = await api('do', { body: ops });
  if (r.clip && r.clip !== clip) [app.clip, app.frame] = [r.clip, r.frame];
  await take(r.state);
  const far = r.done.find((d) => d.too_far_by);
  if (far) say(`Out of reach by ${Math.round(far.too_far_by * 100)} cm`);
  return r;
}).then((r) => { if (!r) view.pose(...app.shown()); return r; });

let waiting = null, busy = false;
/** Shows what operations would do, while something is dragged. Only the newest counts. */
app.preview = async (ops) => {
  waiting = ops;
  if (busy) return;
  busy = true;
  while (waiting) {
    const now = waiting;
    waiting = null;
    try { view.pose(new Float32Array(await api('preview', { body: now, raw: true }))); } catch { /* the drag's end says it */ }
  }
  busy = false;
};

const undo = (n) => inTurn(async () => { const r = await api('undo', { body: {}, steps: n }); await take(r.state); if (r.note) say(r.note, true); });
app.undo = undo;

app.select = (i) => { app.node = i; emit('select'); see(); };
app.showClip = (name) => inTurn(async () => {
  stop();
  Object.assign(app, { clip: name, frame: 0, still: null });
  weights.set.stance = '';
  app.keys.clear();
  await take(await api('state'));
  view.center(true);
});
app.goTo = (f, keep = false) => {
  if (!keep) stop();
  if (app.still && Math.round(f) !== Math.round(app.frame)) { app.still = null; weights.set.stance = ''; emit('weights'); }
  app.frame = Math.max(0, Math.min(app.clipHead()?.length ?? 0, f));
  view.pose(...app.shown());
  emit('frame');
  see();
};

// ---------- playing ----------

let last = 0;
function stop() {
  if (!app.playing) return;
  app.playing = false;
  app.frame = Math.round(app.frame);
  $('play').textContent = 'Play';
  view.pose(app.bake, app.frame);
  emit('frame');
}
function play() {
  const clip = app.clipHead();
  if (app.playing) return stop();
  if (!clip) return;
  if (app.still) { app.still = null; weights.set.stance = ''; emit('weights'); }
  if (app.frame >= clip.length) app.frame = 0;
  app.playing = true;
  last = performance.now();
  $('play').textContent = 'Stop';
}
function tick(now) {
  const clip = app.clipHead();
  if (app.playing && clip) {
    app.frame += ((now - last) / 1000) * clip.fps * +$('rate').value;
    last = now;
    if (app.frame > clip.length) {
      if (clip.loop) app.frame %= clip.length;
      else { app.frame = clip.length; stop(); }
    }
    view.pose(app.bake, app.frame);
    emit('frame');
  }
  view.draw();
  timeline.draw();
  requestAnimationFrame(tick);
}

// ---------- the bars ----------

const jump = (way) => {
  const f = Math.round(app.frame), keys = app.keyFrames();
  const k = way < 0 ? keys.filter((x) => x < f).pop() : keys.find((x) => x > f);
  if (k !== undefined) app.goTo(k);
};
const click = { undo: () => undo(1), redo: () => undo(-1), play, first: () => app.goTo(0), last: () => app.goTo(Infinity), prev: () => jump(-1), next: () => jump(1), key: () => app.apply([{ op: 'pose', action: 'key' }]), delete: () => timeline.remove(), new: () => start(), help: () => help(), 'clip-new': () => newClip() };
for (const [id, f] of Object.entries(click)) $(id).onclick = f;
$('file').onchange = () => inTurn(() => open($('file').value));
$('frame').onchange = () => app.goTo(Math.round(+$('frame').value || 0));
$('ease').onchange = () => { timeline.ease($('ease').value); $('ease').value = ''; };
$('wide').onchange = () => { app.wide = $('wide').value; };
const choose = (id, get, set) => {
  const paint = () => { for (const b of $(id).children) b.classList.toggle('on', get(b.dataset.v)); };
  $(id).onclick = (e) => { if (e.target.dataset.v) { set(e.target.dataset.v); paint(); emit('tool'); } };
  paint();
  return paint;
};
const tool = choose('tool', (v) => v === app.tool, (v) => { app.tool = v; });
const space = choose('space', (v) => v === app.space, (v) => { app.space = v; });
choose('show', (v) => app.show[v], (v) => { app.show[v] = !app.show[v]; });
$('side').onclick = (e) => { const a = e.target.dataset.a; if (a) view.look(a === 'top' ? a : +a); };

addEventListener('keydown', (e) => {
  if (/^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName) && e.target.type !== 'range' && e.target.type !== 'checkbox') return;
  if ($('dialog').open) return;
  const cmd = e.metaKey || e.ctrlKey, key = e.key.toLowerCase();
  const does = cmd
    ? { z: () => undo(e.shiftKey ? -1 : 1), y: () => undo(-1), c: () => panels.copy(), v: () => panels.paste(e.shiftKey), a: () => timeline.all() }[key]
    : { ' ': play, w: () => { app.tool = 'move'; tool(); emit('tool'); }, e: () => { app.tool = 'turn'; tool(); emit('tool'); }, x: () => { app.space = app.space === 'world' ? 'local' : 'world'; space(); emit('tool'); }, k: click.key, f: () => view.center(), ',': click.prev, '.': click.next, home: click.first, end: click.last, delete: click.delete, backspace: click.delete, arrowleft: () => app.goTo(Math.round(app.frame) - (e.shiftKey ? 10 : 1)), arrowright: () => app.goTo(Math.round(app.frame) + (e.shiftKey ? 10 : 1)), escape: () => { app.keys.clear(); app.select(null); }, '?': help }[key];
  if (!does) { if (weights.key(e.key)) e.preventDefault(); return; }
  e.preventDefault();
  if (e.target.tagName === 'BUTTON') e.target.blur();
  does();
});

on('frame', () => {
  if (document.activeElement !== $('frame')) $('frame').value = Math.round(app.frame);
});
on('state', () => {
  const s = app.state;
  [$('undo').disabled, $('redo').disabled] = [!s.can_undo, !s.can_redo];
  $('undo').title = s.can_undo ? `Undo: ${s.steps[s.at]?.what}` : 'Nothing to undo';
  $('redo').title = s.can_redo ? `Redo: ${s.steps[s.at + 1]?.what}` : 'Nothing to redo';
  $('clips').replaceChildren(...s.clips.map((c) => el('button', { className: `item${c.name === app.clip ? ' on' : ''}`, onclick: () => app.showClip(c.name) }, el('span', { textContent: c.name, title: c.name }), el('span', { textContent: `${(c.length / c.fps).toFixed(2)} s` }))));
  if (!s.clips.length) $('clips').append(el('p', { className: 'soft', textContent: 'No clips yet. Make one with +, or drop an animation file here.' }));
  const c = app.clipHead();
  const change = (v) => app.apply([{ op: 'clip', name: c.name, ...v }]);
  const number = (k, min) => el('input', { type: 'number', min, value: c[k], onchange: (e) => change({ [k]: Math.max(min, Math.round(+e.target.value || min)) }) });
  $('clip-box').hidden = !c;
  if (c) {
    $('clip-box').replaceChildren(
      row('Name', el('input', { value: c.name, onchange: (e) => e.target.value.trim() && change({ rename: e.target.value.trim() }) })),
      row('Last frame', number('length', 1)), row('Frames/s', number('fps', 1)),
      el('div', { className: 'wrap' }, el('label', { className: 'check' }, el('input', { type: 'checkbox', checked: c.loop, onchange: (e) => change({ loop: e.target.checked }) }), 'Loops')),
      el('div', { className: 'wrap' }, el('button', { textContent: 'Copy', onclick: () => app.apply([{ op: 'new-clip', name: `${c.name} copy`, copy: c.name }]) }), el('button', { textContent: 'Delete', onclick: () => app.apply([{ op: 'delete-clip', name: c.name }]) })),
    );
  }
});

// ---------- starting and importing ----------

function dialog(title, fields, button, done) {
  const form = el('form', { method: 'dialog' }, el('h2', { textContent: title }), ...fields, el('div', { className: 'wrap' }, button && el('button', { className: 'main', textContent: button }), el('button', { type: 'button', textContent: button ? 'Cancel' : 'Close', onclick: () => $('dialog').close() })));
  form.onsubmit = (e) => { e.preventDefault(); $('dialog').close(); done(); };
  $('dialog').replaceChildren(form);
  $('dialog').showModal();
}

async function start() {
  await listFiles();
  if (!files.models.length) return dialog('No models yet', [el('p', { textContent: 'Put a character (GLB, glTF or FBX with a skeleton) in the game\'s assets first.' })]);
  const model = el('select', {}, files.models.map((m) => el('option', { textContent: m })));
  const name = el('input', { required: true, pattern: '[A-Za-z0-9_\\-]+', title: 'Letters, numbers, - and _' });
  const guess = () => { name.value = model.value.split('/').pop().replace(/\.\w+$/, '').replace(/[^\w-]+/g, '-').toLowerCase(); };
  model.onchange = guess;
  guess();
  const takes = el('input', { type: 'checkbox' });
  dialog('Animate a model', [row('Model', model), row('Name', name), el('label', { className: 'check' }, takes, 'Bring in the animations the model has')], 'Start', () => inTurn(async () => {
    await api('new', { body: { name: name.value, model: model.value, takes: takes.checked }, file: null, clip: null, frame: null });
    await listFiles();
    await open(name.value);
  }));
}

function newClip() {
  if (!app.file) return start();
  const name = el('input', { value: 'Animation', required: true }), length = el('input', { type: 'number', min: 1, value: 60 }), loop = el('input', { type: 'checkbox', checked: true });
  dialog('New clip', [row('Name', name), row('Last frame', length), el('label', { className: 'check' }, loop, 'Loops')], 'Make', () => app.apply([{ op: 'new-clip', name: name.value.trim(), length: +length.value, loop: loop.checked }]));
}

const help = () => dialog('Keys and mouse', [el('table', {}, [
  ['Drag, scroll, right-drag', 'Look round, closer, sideways'], ['Click a joint', 'Select it. Squares are hands and feet: moving one bends the whole limb'],
  ['W, E, X', 'Move, turn, along the scene or the bone'], ['Space', 'Play, stop'], ['F', 'Bring the body, or the selected joint, back to the middle'], ['Left, Right', 'A frame, with Shift ten'], [', and .', 'The key before, the next key'], ['K', 'Key the whole pose'],
  ['Cmd/Ctrl+C, V', 'Copy the selected keys, or the pose when none is selected, and paste on this frame. Shift+V pastes the pose flipped'], ['Drag keys', 'Move them. With Alt, copy them'], ['Drag the ends of a yellow bar', 'When a pinned hand or foot is held'], ['Scroll, Shift+scroll on the timeline', 'Up and down, sideways. With Cmd/Ctrl, zoom'], ['Alt, Shift, [ and ]', 'When painting weights: take away, smooth, brush size'], ['Cmd/Ctrl+Z', 'Undo, with Shift redo. Agents\' changes too'],
].map(([a, b]) => el('tr', {}, el('td', { textContent: a }), el('td', { textContent: b })))), el('p', {}, el('a', { href: 'licences.txt', target: '_blank', textContent: 'Built on open-source work: licences' }))]);

let over = 0;
addEventListener('dragenter', (e) => { if (e.dataTransfer?.types.includes('Files')) { over++; document.body.classList.add('dropping'); } });
addEventListener('dragleave', () => { over = Math.max(0, over - 1); if (!over) document.body.classList.remove('dropping'); });
addEventListener('dragover', (e) => e.preventDefault());
addEventListener('drop', (e) => {
  e.preventDefault();
  over = 0;
  document.body.classList.remove('dropping');
  app.bring([...e.dataTransfer.files]);
});
/** Files from this computer: animations are imported, a picture goes on the frame. */
app.bring = async (list) => {
  if (!app.file) return say('Start a file for a model first', true);
  const is = (f, kinds) => kinds.includes(f.name.split('.').pop().toLowerCase());
  const send = async (f) => (await api('drop', { body: f, bytes: true, name: f.name })).path;
  try {
    const moves = list.filter((f) => is(f, ['fbx', 'glb', 'gltf'])), pictures = list.filter((f) => is(f, ['png', 'jpg', 'jpeg', 'webp']));
    if (moves.length) {
      const paths = [];
      for (const f of moves) paths.push(await send(f));
      const simplify = el('input', { type: 'checkbox', checked: true }), place = el('input', { type: 'checkbox' });
      dialog(`Import ${moves.length === 1 ? moves[0].name : `${moves.length} files`}`, [
        el('p', { className: 'soft', textContent: 'It may be made for another skeleton: z3d fits it to this character.' }),
        el('p', {}, el('label', { className: 'check' }, simplify, 'Keep only the keys the motion needs, to edit it by hand')), el('p', {}, el('label', { className: 'check' }, place, 'Take out the travel along the floor')),
      ], 'Import', () => app.apply([{ op: 'import', files: paths, simplify: simplify.checked, in_place: place.checked }]));
    }
    if (pictures[0]) {
      if (!app.clip) return say('Make a clip first, then drop the picture on a frame', true);
      await app.apply([{ op: 'picture', file: await send(pictures[0]) }]);
      panels.open('picture');
    }
    if (!moves.length && !pictures.length) say('Drop an FBX or GLB animation, or a PNG or JPG picture', true);
  } catch (e) { say(e.message, true); }
};

// The timeline's height.
document.querySelector('footer').addEventListener('pointerdown', (e) => {
  if (e.target.tagName !== 'FOOTER') return;
  const move = (m) => document.documentElement.style.setProperty('--bar', `${Math.max(120, Math.min(innerHeight * 0.7, innerHeight - m.clientY))}px`);
  addEventListener('pointermove', move);
  addEventListener('pointerup', () => removeEventListener('pointermove', move), { once: true });
});

(async () => {
  view.over_(weights.ring);
  requestAnimationFrame(tick);
  try {
    await listFiles();
    const asked = decodeURIComponent(location.hash.slice(1));
    const name = files.files.includes(asked) ? asked : files.files[0];
    if (name) await inTurn(() => open(name));
    else { follow(); await start(); }
  } catch (e) { say(e.message, true); }
})();
