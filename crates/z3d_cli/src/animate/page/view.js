// The 3D view: the model in the pose z3d worked out, its joints, and the handles to drag them.
import * as T from './three.js';
import { app, on, emit, api, wide, say } from './core.js';

const canvas = document.getElementById('scene'), over = document.getElementById('over'), ink = over.getContext('2d');
const box = document.getElementById('view');
const LEFT = '#4d9dff', RIGHT = '#ff6a5c', MIDDLE = '#f2f4f6', KEY = '#f2b63c';

const renderer = new T.WebGLRenderer({ canvas, antialias: true });
renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
renderer.toneMapping = T.NeutralToneMapping;
renderer.shadowMap.enabled = true;
const scene = new T.Scene();
scene.background = new T.Color('#2b2f34');
const camera = new T.PerspectiveCamera(35, 1, 0.01, 100);
const orbit = new T.OrbitControls(camera, canvas);
const gizmo = new T.TransformControls(camera, canvas);
const handle = new T.Object3D();
scene.add(handle, gizmo.getHelper(), new T.HemisphereLight('#ffffff', '#6a6f76', 2.2));
const sun = new T.DirectionalLight('#fff4e4', 2.4);
sun.castShadow = true;
sun.shadow.mapSize.set(2048, 2048);
scene.add(sun, sun.target);
const ground = new T.Mesh(new T.PlaneGeometry(1, 1), new T.ShadowMaterial({ opacity: 0.3 }));
ground.rotation.x = -Math.PI / 2;
ground.receiveShadow = true;
let grid = null;
scene.add(ground);

let model = null, objects = [], drawn = [], mark = null, props = new Map(), left = new T.Vector3(1, 0, 0), ahead = new T.Vector3(0, 0, 1);
let spots = [], dirty = true, dragging = null;
export const redraw = () => { dirty = true; };

const loader = new T.GLTFLoader().setMeshoptDecoder(T.MeshoptDecoder);
const load = async (path) => loader.parseAsync(await api(path, { raw: true }), '');

/** Scene to the character's own [left, up, forward] in metres, and back. */
export const toPeople = (p) => [p.dot(left), p.y - app.rig.floor, p.dot(ahead)].map((x) => +(x / app.rig.metre).toFixed(4));
const towards = (d) => [d.dot(left), d.y, d.dot(ahead)].map((x) => +x.toFixed(4));

/** The meshes on screen, each with its place in the file; and the object of every joint. */
export const meshes = () => drawn;
export const nodes = () => objects;
/** Something more to draw over the scene. */
export const over_ = (f) => { mark = f; };
/** From the eye through a place on the picture. */
export function ray(x, y) {
  const at = (z) => new T.Vector3((x / box.clientWidth) * 2 - 1, 1 - (y / box.clientHeight) * 2, z).unproject(camera);
  const from = at(-1);
  return { from, way: at(1).sub(from).normalize() };
}
/** How many pixels some metres are at a place. */
export function pixels(at, metres) {
  const far = at ? at.distanceTo(camera.position) : camera.position.distanceTo(orbit.target);
  return (metres * app.rig.metre * box.clientHeight) / (2 * far * Math.tan((camera.fov * Math.PI) / 360));
}
export const onScreen = (p) => screen(p);
/** Looks at a place from the side the eye is on, with this many metres round it. */
export function closer(at, metres) {
  const way = camera.position.clone().sub(orbit.target).normalize();
  orbit.target.copy(at);
  camera.position.copy(at).addScaledVector(way, (metres * app.rig.metre) / (2 * Math.tan((camera.fov * Math.PI) / 360)));
  orbit.update();
  redraw();
}

export async function loadModel(stay = false) {
  if (model) scene.remove(model);
  [model, objects, drawn, spots] = [null, [], [], []];
  gizmo.detach();
  for (const p of props.values()) scene.remove(p.object);
  props = new Map();
  const r = app.rig;
  left.fromArray(r.left);
  ahead.fromArray(r.forward);
  try {
    const gltf = await load('model');
    const byFile = new Map();
    gltf.scene.traverse((o) => {
      const n = gltf.parser.associations.get(o)?.nodes;
      if (n !== undefined && !byFile.has(n)) byFile.set(n, o);
      if (o.isMesh) drawn.push({ object: o, place: gltf.parser.associations.get(o) ?? {} });
      if (o.isMesh) [o.frustumCulled, o.castShadow, o.receiveShadow] = [false, true, true];
    });
    model = gltf.scene;
    objects = r.nodes.map((n) => byFile.get(n.file));
    scene.add(model);
  } catch (e) {
    say(`The model can't be drawn here (${e.message}). Its joints still work.`, true);
    // Bare joints, so posing goes on.
    model = new T.Object3D();
    objects = r.nodes.map(() => new T.Object3D());
    r.nodes.forEach((n, i) => (n.parent === null ? model : objects[n.parent]).add(objects[i]));
    scene.add(model);
  }
  const h = r.height;
  [camera.near, camera.far] = [h / 100, h * 60];
  if (grid) scene.remove(grid);
  grid = new T.GridHelper(20 * r.metre, 40, '#79828c', '#454b52');
  grid.position.y = ground.position.y = r.floor;
  scene.add(grid);
  ground.scale.setScalar(20 * r.metre);
  const s = sun.shadow.camera;
  [s.left, s.right, s.top, s.bottom, s.near, s.far] = [-h * 1.6, h * 1.6, h * 1.6, -h * 1.6, h * 0.1, h * 8];
  s.updateProjectionMatrix();
  sun.shadow.normalBias = h * 0.01;
  if (!stay) look(30);
}

export async function loadProps() {
  const list = app.state.props;
  for (const [name, p] of props) {
    if (list.every((q) => q.name !== name || q.model !== p.model)) {
      scene.remove(p.object);
      props.delete(name);
    }
  }
  for (const q of list) {
    if (props.has(q.name)) continue;
    const object = new T.Object3D();
    object.matrixAutoUpdate = false;
    object.visible = false;
    props.set(q.name, { object, model: q.model });
    scene.add(object);
    load(`prop?name=${encodeURIComponent(q.name)}`).then((g) => {
      g.scene.traverse((o) => { if (o.isMesh) o.castShadow = true; });
      object.add(g.scene);
      redraw();
    }, (e) => say(e.message, true));
  }
}

/** Looks from a side of the character: 0 its front, 90 its left; or 'top'. */
export function look(from) {
  const h = app.rig.height, far = h * 2.3;
  const at = spots[app.rig.hips]?.clone() ?? new T.Vector3(0, app.rig.floor + h * 0.5, 0);
  if (!spots.length) at.y = app.rig.floor + h * 0.5;
  const a = from === 'top' ? 0 : (from * Math.PI) / 180;
  orbit.target.copy(at);
  camera.position.copy(at).addScaledVector(ahead, from === 'top' ? h * 0.01 : Math.cos(a) * far).addScaledVector(left, from === 'top' ? 0 : Math.sin(a) * far);
  camera.position.y += from === 'top' ? far * 1.1 : from === 30 ? h * 0.25 : 0;
  orbit.update();
  redraw();
}

/** Brings the selected joint or the body to the middle; with `only`, just when it has left it. */
export function center(only = false) {
  const p = spots[(!only && app.node) || app.rig?.hips];
  if (!p || (only && p.distanceTo(orbit.target) < app.rig.height * 0.35)) return;
  camera.position.add(p).sub(orbit.target);
  orbit.target.copy(p);
  orbit.update();
  redraw();
}

const [qa, qb, m] = [new T.Quaternion(), new T.Quaternion(), new T.Matrix4()];

/** Shows a frame of numbers z3d sent; between two frames, a mix of both. */
export function pose(data, f = 0) {
  if (!model || !data) return;
  const { nodes, shapes } = app.rig, list = app.state.props;
  const wideness = nodes.length * 13 + shapes.length + list.length * 16;
  const last = data.length / wideness - 1;
  const a = Math.min(Math.floor(f), last) * wideness, b = Math.min(Math.ceil(f), last) * wideness, w = f - Math.floor(f);
  const mix = (k) => data[a + k] + (data[b + k] - data[a + k]) * w;
  nodes.forEach((_, i) => {
    const k = i * 13, o = objects[i];
    (spots[i] ??= new T.Vector3()).set(mix(k + 10), mix(k + 11), mix(k + 12));
    if (!o) return;
    o.position.set(mix(k), mix(k + 1), mix(k + 2));
    o.quaternion.copy(qa.fromArray(data, a + k + 3).slerp(qb.fromArray(data, b + k + 3), w));
    o.scale.set(mix(k + 7), mix(k + 8), mix(k + 9));
  });
  spots.length = nodes.length;
  shapes.forEach((s, j) => {
    const v = mix(nodes.length * 13 + j);
    for (const [node, target] of s.places) {
      const o = objects[node];
      for (const mesh of o?.isMesh ? [o] : o?.children ?? []) if (mesh.morphTargetInfluences) mesh.morphTargetInfluences[target] = v;
    }
  });
  list.forEach((p, j) => {
    const at = nodes.length * 13 + shapes.length + j * 16, o = props.get(p.name)?.object;
    if (!o) return;
    const near = w < 0.5 ? a : b, there = data[near + at + 15] !== 0;
    o.visible = there;
    if (there) o.matrix.copy(m.fromArray(data, near + at));
    o.matrixWorldNeedsUpdate = true;
  });
  if (!dragging) settle();
  emit('posed');
  redraw();
}

// ---------- what's selected, and dragging it ----------

/** What a joint can do: hands, feet and the hips move; elbows and knees point; all turn. */
export function grip(i) {
  const n = app.rig.nodes[i];
  for (const l of app.state.limbs) {
    if (l.bones[2] === i) return { move: 'reach', limb: l };
    if (l.bones[1] === i) return { move: 'bend', limb: l };
  }
  return { move: n.moves ? 'move' : null };
}

function settle() {
  const i = app.node;
  const free = i !== null && spots[i] && !app.playing && app.clip && !app.still && app.tab !== 'weights';
  const kind = free ? grip(i) : null;
  const tool = kind && (app.tool === 'move' && kind.move ? 'translate' : 'rotate');
  if (!free) { gizmo.detach(); return; }
  handle.position.copy(spots[i]);
  if (objects[i]) {
    model.updateWorldMatrix(true, true);
    objects[i].getWorldQuaternion(handle.quaternion);
  }
  gizmo.attach(handle);
  gizmo.setMode(tool);
  gizmo.setSpace(app.space);
  gizmo.setSize(tool === 'translate' ? 0.75 : 0.6);
}

/** What dragging the handle to where it is now asks for. */
function asked() {
  const i = dragging.node, n = app.rig.nodes[i];
  const more = wide();
  if (dragging.mode === 'rotate') {
    objects[i].parent.getWorldQuaternion(qa);
    return { op: 'set', bone: n.key, q: qa.invert().multiply(handle.quaternion).normalize().toArray().map((x) => +x.toFixed(6)), ...more };
  }
  if (dragging.kind.move === 'bend') {
    const [a, , b] = dragging.kind.limb.bones.map((k) => spots[k]);
    const way = handle.position.clone().sub(a.clone().add(b).multiplyScalar(0.5)).normalize();
    return { op: 'reach', limb: dragging.kind.limb.id, bend: towards(way), ...more };
  }
  const to = toPeople(handle.position);
  return dragging.kind.move === 'reach' ? { op: 'reach', limb: dragging.kind.limb.id, to, ...more } : { op: 'move', bone: n.key, to, ...more };
}

gizmo.addEventListener('dragging-changed', async ({ value }) => {
  orbit.enabled = !value;
  if (value) {
    dragging = { node: app.node, mode: gizmo.mode, kind: grip(app.node), moved: false };
    return;
  }
  const was = dragging;
  if (!was?.moved) { dragging = null; return; }
  const op = asked();
  await app.apply([op]);
  dragging = null;
  settle();
  redraw();
});
gizmo.addEventListener('objectChange', () => {
  if (!dragging) return;
  dragging.moved = true;
  app.preview([asked()]);
});
gizmo.addEventListener('change', redraw);
orbit.addEventListener('change', redraw);

const screen = (p) => {
  const v = p.clone().project(camera);
  return [((v.x + 1) / 2) * box.clientWidth, ((1 - v.y) / 2) * box.clientHeight, v.z];
};
const sideOf = (n) => (n.body?.startsWith('left') ? LEFT : n.body?.startsWith('right') ? RIGHT : MIDDLE);
/** Fingers show once one of them is chosen (or with All bones): they'd cover the hand. */
const nearHand = (n) => { const f = app.node !== null && app.rig.nodes[app.node]; return f && f.finger && f.body.split(' ')[0] === n.body.split(' ')[0]; };
const shown = (n, i) => i === app.node || (n.bone && (app.show.all || (n.body && (!n.finger || nearHand(n)))));

function hit(x, y, coarse) {
  let best = null;
  app.rig?.nodes.forEach((n, i) => {
    if (!spots[i] || !shown(n, i)) return;
    const [a, b, z] = screen(spots[i]);
    const d = Math.hypot(a - x, b - y);
    if (z < 1 && d < (coarse ? 26 : 13) && (!best || d < best.d - 2)) best = { i, d };
  });
  return best?.i ?? null;
}

let down = null;
canvas.addEventListener('pointerdown', (e) => { down = gizmo.axis ? null : [e.clientX, e.clientY]; });
canvas.addEventListener('pointerup', (e) => {
  if (!down || Math.hypot(e.clientX - down[0], e.clientY - down[1]) > 4) return;
  const r = canvas.getBoundingClientRect();
  app.select(hit(e.clientX - r.left, e.clientY - r.top, e.pointerType === 'touch'));
});
let hover = null;
canvas.addEventListener('pointermove', (e) => {
  if (e.buttons) return;
  const r = canvas.getBoundingClientRect(), h = gizmo.axis ? null : hit(e.clientX - r.left, e.clientY - r.top);
  if (h !== hover) [hover, dirty] = [h, true];
  canvas.style.cursor = h === null ? '' : 'pointer';
});

// ---------- drawing ----------

const line = (a, b, color, width = 1.5) => {
  const [p, q] = [screen(a), screen(b)];
  if (p[2] > 1 || q[2] > 1) return;
  ink.strokeStyle = color;
  ink.lineWidth = width;
  ink.beginPath();
  ink.moveTo(p[0], p[1]);
  ink.lineTo(q[0], q[1]);
  ink.stroke();
};
const baked = (f, i) => {
  const { nodes, shapes } = app.rig, w = nodes.length * 13 + shapes.length + app.state.props.length * 16;
  return new T.Vector3().fromArray(app.bake, f * w + i * 13 + 10);
};

function marks() {
  const { nodes } = app.rig, clip = app.clipHead();
  if (app.show.ghosts && clip && !app.playing) {
    const f = Math.round(app.frame), keys = app.keyFrames();
    const before = keys.filter((k) => k < f).pop(), after = keys.find((k) => k > f);
    for (const [k, color] of [[before, '#7fd1ae99'], [after, '#d79be899']]) {
      if (k === undefined || k > clip.length) continue;
      nodes.forEach((n, i) => { if (n.bone && n.body && !n.finger && n.up !== null) line(baked(k, n.up), baked(k, i), color, 2); });
    }
  }
  if (app.show.trail && clip && app.node !== null) {
    let last = null;
    for (let f = 0; f <= clip.length; f++) {
      const p = baked(f, app.node);
      if (last) line(last, p, f <= app.frame ? KEY : '#f2b63c77', 2);
      const [x, y, z] = screen(p);
      if (z < 1) { ink.fillStyle = KEY; ink.fillRect(x - 1.5, y - 1.5, 3, 3); }
      last = p;
    }
  }
  if (app.show.bones) {
    nodes.forEach((n, i) => { if (n.up !== null && shown(n, i) && spots[n.up]) line(spots[n.up], spots[i], '#f2f4f666'); });
    const f = Math.round(app.frame), held = new Set((clip?.pins ?? []).filter((p, k) => p.from <= f && f <= clip.pin_ends[k]).map((p) => p.limb));
    nodes.forEach((n, i) => {
      if (!shown(n, i) || !spots[i]) return;
      const [x, y, z] = screen(spots[i]);
      if (z > 1) return;
      const on_ = i === app.node, r = on_ ? 6 : n.finger || !n.body ? 3 : 4.5;
      const limb = app.state.limbs.find((l) => l.bones[2] === i);
      ink.fillStyle = on_ ? KEY : sideOf(n);
      ink.strokeStyle = '#14171acc';
      ink.lineWidth = 1.5;
      ink.beginPath();
      limb ? ink.rect(x - r, y - r, r * 2, r * 2) : ink.arc(x, y, r, 0, 7);
      ink.fill();
      ink.stroke();
      if (limb && held.has(limb.id)) {
        ink.strokeStyle = KEY;
        ink.lineWidth = 2;
        ink.strokeRect(x - r - 4, y - r - 4, r * 2 + 8, r * 2 + 8);
      }
      if (i === hover || on_) {
        ink.font = '12px system-ui';
        ink.lineWidth = 3;
        ink.strokeStyle = '#14171acc';
        ink.strokeText(n.body ?? n.label, x + 11, y - 9);
        ink.fillStyle = '#fff';
        ink.fillText(n.body ?? n.label, x + 11, y - 9);
      }
    });
  }
}

export function draw() {
  if (!dirty || !app.rig || !model) return;
  dirty = false;
  const [w, h] = [box.clientWidth, box.clientHeight];
  model.visible = app.show.skin;
  const at = spots[app.rig.hips];
  if (at) {
    sun.target.position.copy(at);
    sun.position.copy(at).addScaledVector(ahead, app.rig.height * 1.5).addScaledVector(left, app.rig.height * 1.2);
    sun.position.y += app.rig.height * 2.4;
  }
  renderer.render(scene, camera);
  ink.setTransform(over.width / w, 0, 0, over.height / h, 0, 0);
  ink.clearRect(0, 0, w, h);
  marks();
  mark?.(ink);
}

new ResizeObserver(() => {
  const [w, h] = [box.clientWidth, box.clientHeight];
  if (!w || !h) return;
  renderer.setSize(w, h, false);
  const d = renderer.getPixelRatio();
  [over.width, over.height] = [w * d, h * d];
  camera.aspect = w / h;
  camera.updateProjectionMatrix();
  redraw();
}).observe(box);

on('select', () => { settle(); redraw(); });
on('frame', redraw);
on('tool', () => { settle(); redraw(); });
on('tab', () => { settle(); redraw(); });
export const spot = (i) => spots[i];
