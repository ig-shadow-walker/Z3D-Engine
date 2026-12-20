// z3d's runtime for three.js games: cloth drawn over the game (`z3d cloth draw`): every
// cloth's edges (cyan), its held vertices (red) and the shapes it collides with (fitted to
// the body green, listed in the file yellow). Lines only, so it draws the same on WebGPU and
// the WebGL2 fallback.

import * as THREE from "three/webgpu";
import type { Game } from "../game";
import type { Collider } from "../physics/components";
import { outline } from "../physics/geometry";
import type { Shape } from "./colliders";
import type { Cloth } from "./index";

const colour = (r: number, g: number, b: number) => new THREE.Color().setRGB(r, g, b, THREE.SRGBColorSpace);
const EDGE = colour(0.4, 0.9, 1.0);
const HELD = colour(1.0, 0.25, 0.2);
const LISTED = colour(1.0, 0.85, 0.2);
const FITTED = colour(0.5, 1.0, 0.4);

function colliderOf(shape: Shape): Collider {
  if (shape.kind === "sphere") return { Sphere: { radius: shape.radius } };
  if (shape.kind === "capsule") return { Capsule: { radius: shape.radius, half_length: shape.halfLength } };
  return { Cuboid: { half_size: shape.half } };
}

/** A ball as three circles of a few lines each: six numbers a line. */
function rings(radius: number): number[] {
  const lines: number[] = [];
  const N = 8;
  for (let axis = 0; axis < 3; axis++) {
    for (let i = 0; i < N; i++) {
      for (const step of [i, i + 1]) {
        const angle = (step / N) * Math.PI * 2;
        const p = [0, 0, 0];
        p[(axis + 1) % 3] = Math.cos(angle) * radius;
        p[(axis + 2) % 3] = Math.sin(angle) * radius;
        lines.push(p[0], p[1], p[2]);
      }
    }
  }
  return lines;
}

export class ClothDrawing {
  readonly group = new THREE.Group();
  private readonly edges: THREE.LineSegments;
  private readonly marks: THREE.LineSegments;
  private readonly point = new THREE.Vector3();

  constructor(private readonly game: Game) {
    this.group.name = "ClothDebug";
    this.group.userData.NavIgnore = {};
    const lines = (opacity: number) => {
      const made = new THREE.LineSegments(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({ vertexColors: true, depthTest: false, depthWrite: false, transparent: true, opacity, toneMapped: false }));
      made.renderOrder = 1003;
      made.frustumCulled = false;
      return made;
    };
    this.edges = lines(0.7);
    this.marks = lines(1);
    this.group.add(this.edges, this.marks);
  }

  get shown(): boolean {
    return this.group.parent !== null;
  }

  show(on: boolean): void {
    if (on && !this.group.parent) this.game.scene.add(this.group);
    if (!on && this.group.parent) this.group.removeFromParent();
  }

  /** Draws them anew, where the cloths are now. */
  update(cloths: readonly Cloth[]): void {
    if (!this.shown) return;
    const edges: number[] = [];
    const edgeColours: number[] = [];
    const marks: number[] = [];
    const markColours: number[] = [];
    const p = this.point;
    for (const cloth of cloths) {
      const live = cloth.live;
      if (!live) continue;
      const { model, positions } = live;
      for (let e = 0; e < model.edges.length; e++) {
        const i = model.edges[e] * 3;
        edges.push(positions[i], positions[i + 1], positions[i + 2]);
        edgeColours.push(EDGE.r, EDGE.g, EDGE.b);
      }
      // A held vertex: a little ball (three circles).
      const ball = rings(model.meanEdge * 0.25);
      for (let i = 0; i < model.count; i++) {
        if (model.invMass[i] > 0) continue;
        for (let k = 0; k + 2 < ball.length; k += 3) {
          marks.push(positions[i * 3] + ball[k], positions[i * 3 + 1] + ball[k + 1], positions[i * 3 + 2] + ball[k + 2]);
          markColours.push(HELD.r, HELD.g, HELD.b);
        }
      }
      for (const collider of live.colliders) {
        const tint = collider.fitted ? FITTED : LISTED;
        const shape = outline(colliderOf(collider.shape), null);
        for (let k = 0; k + 2 < shape.length; k += 3) {
          p.set(shape[k], shape[k + 1], shape[k + 2]).applyQuaternion(collider.turn).add(collider.place);
          marks.push(p.x, p.y, p.z);
          markColours.push(tint.r, tint.g, tint.b);
        }
      }
    }
    const set = (lines: THREE.LineSegments, places: number[], colours: number[]) => {
      lines.geometry.setAttribute("position", new THREE.Float32BufferAttribute(places, 3));
      lines.geometry.setAttribute("color", new THREE.Float32BufferAttribute(colours, 3));
    };
    set(this.edges, edges, edgeColours);
    set(this.marks, marks, markColours);
  }
}
