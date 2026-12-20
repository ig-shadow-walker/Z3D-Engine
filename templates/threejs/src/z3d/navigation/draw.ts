// z3d's runtime for three.js games: navigation drawn over the game (`z3d nav draw`,
// `nav.show(true)`): each kind's navmesh (see-through, its edges darker), agents' paths and
// links. Plain mesh and line materials, so it draws the same on WebGPU and the WebGL2 fallback.

import * as THREE from "three/webgpu";
import type { Game } from "../game";
import type { Vec3 } from "./config";
import type { Navigation } from "./index";

const COLORS = [0x2fb8ff, 0xffb02f, 0x7dff5a, 0xff5ad2];

export class NavDrawing {
  readonly group = new THREE.Group();
  private drawnGeneration = -1;
  private readonly meshes: THREE.Object3D[] = [];
  private readonly paths: THREE.LineSegments;
  private readonly links: THREE.LineSegments;

  constructor(
    private readonly game: Game,
    private readonly twoD: boolean,
  ) {
    this.group.name = "NavDebug";
    this.group.userData.NavIgnore = {};
    this.group.visible = false;
    this.paths = new THREE.LineSegments(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({ color: 0xffffff, depthTest: false, transparent: true }));
    this.links = new THREE.LineSegments(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({ color: 0xff4f4f, depthTest: false, transparent: true }));
    this.paths.renderOrder = 1001;
    this.links.renderOrder = 1001;
    this.paths.frustumCulled = false;
    this.links.frustumCulled = false;
    this.group.add(this.paths, this.links);
  }

  get shown(): boolean {
    return this.group.visible;
  }

  show(on: boolean): void {
    this.group.visible = on;
    if (on && !this.group.parent) this.game.scene.add(this.group);
    if (!on && this.group.parent) this.group.removeFromParent();
  }

  /** The game's point, lifted a little off the mesh so it isn't hidden in it. */
  private point(p: Vec3, out: number[]): void {
    if (this.twoD) out.push(p[0], p[1], p[2] + 0.01);
    else out.push(p[0], p[1] + 0.03, p[2]);
  }

  update(nav: Navigation): void {
    if (!this.group.visible) return;
    if (nav.generation !== this.drawnGeneration) {
      this.drawnGeneration = nav.generation;
      for (const m of this.meshes) {
        m.removeFromParent();
        m.traverse((o) => {
          const mesh = o as THREE.Mesh;
          if (mesh.geometry) mesh.geometry.dispose();
          if (mesh.material) (mesh.material as THREE.Material).dispose();
        });
      }
      this.meshes.length = 0;
      nav.config.kinds.forEach((_, k) => {
        const found = nav.triangles(k);
        if (!found) return;
        const [positions, indices] = found;
        const lifted: number[] = [];
        for (let i = 0; i < positions.length; i += 3) {
          const p = nav.fromRecast([positions[i], positions[i + 1], positions[i + 2]]);
          this.point([p[0], p[1] + k * 0.02, p[2]], lifted);
        }
        const geometry = new THREE.BufferGeometry();
        geometry.setAttribute("position", new THREE.Float32BufferAttribute(lifted, 3));
        geometry.setIndex(indices);
        const color = COLORS[k % COLORS.length];
        const fill = new THREE.Mesh(geometry, new THREE.MeshBasicMaterial({ color, transparent: true, opacity: 0.35, depthWrite: false, side: THREE.DoubleSide }));
        fill.renderOrder = 1000;
        const edges = new THREE.LineSegments(new THREE.EdgesGeometry(geometry, 1), new THREE.LineBasicMaterial({ color: new THREE.Color(color).lerp(new THREE.Color(0xffffff), 0.5), transparent: true, opacity: 0.9 }));
        edges.renderOrder = 1000;
        const holder = new THREE.Group();
        holder.add(fill, edges);
        this.group.add(holder);
        this.meshes.push(holder);
      });
    }
    // Agents' paths and the links: drawn anew each picture (they move).
    const pathPoints: number[] = [];
    for (const path of nav.paths()) {
      for (let i = 1; i < path.length; i++) {
        this.point(path[i - 1], pathPoints);
        this.point(path[i], pathPoints);
      }
    }
    this.paths.geometry.setAttribute("position", new THREE.Float32BufferAttribute(pathPoints, 3));
    const linkPoints: number[] = [];
    for (const [a, b] of nav.linkEnds()) {
      // An arc from one end to the other.
      const steps = 8;
      const rise = Math.max(0.5, Math.hypot(b[0] - a[0], b[2] - a[2]) * 0.25);
      let last: Vec3 = a;
      for (let s = 1; s <= steps; s++) {
        const t = s / steps;
        const lift = this.twoD ? 0 : Math.sin(t * Math.PI) * rise;
        const p: Vec3 = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t + lift, a[2] + (b[2] - a[2]) * t];
        this.point(last, linkPoints);
        this.point(p, linkPoints);
        last = p;
      }
    }
    this.links.geometry.setAttribute("position", new THREE.Float32BufferAttribute(linkPoints, 3));
  }
}
