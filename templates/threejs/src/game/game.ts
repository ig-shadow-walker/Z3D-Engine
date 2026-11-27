// A new z3d game made with three.js: a cube turning on a floor, and a ball the player moves
// (WASD, arrows or a stick) and hops (Space or the gamepad's South button). Every hop counts.
//
// The scene's objects are entities z3d's tools can find by name (`z3d query "name:Ball"`), and
// `component()` gives them data the tools read (`z3d query "Spin.speed > 0"`).

import * as THREE from "three/webgpu";
import { component, state, type Game } from "../z3d";

interface Spin {
  // Radians a second.
  speed: number;
}

interface Ball {
  // Metres a second.
  speed: number;
  // Metres a second upwards, while in the air.
  rise: number;
}

export function setup(game: Game): void {
  const { scene, camera } = game;
  const hud = document.querySelector<HTMLDivElement>("#hud")!;
  hud.innerHTML = `<div class="score" data-z3d="Hops">Hops: 0</div>`;
  const hopsText = hud.querySelector<HTMLDivElement>("[data-z3d=Hops]")!;
  const progress = state("Game", { hops: 0 });

  camera.position.set(-2.5, 2.8, 5);
  camera.lookAt(0, 0.5, 0);

  const sun = new THREE.DirectionalLight(0xffffff, 3);
  sun.name = "Sun";
  sun.position.set(4, 8, 4);
  sun.castShadow = true;
  scene.add(sun);
  const sky = new THREE.HemisphereLight(0xbfd4ff, 0x30333a, 0.8);
  sky.name = "Sky";
  scene.add(sky);

  const floor = new THREE.Mesh(new THREE.PlaneGeometry(6, 6), new THREE.MeshStandardMaterial({ color: 0x3a3c44, roughness: 0.9 }));
  floor.name = "Floor";
  floor.rotation.x = -Math.PI / 2;
  floor.receiveShadow = true;
  scene.add(floor);

  const cube = new THREE.Mesh(new THREE.BoxGeometry(1, 1, 1), new THREE.MeshStandardMaterial({ color: 0xd0d3da, roughness: 0.5 }));
  cube.name = "Cube";
  cube.position.set(0, 0.75, 0);
  cube.castShadow = true;
  component<Spin>(cube, "Spin", { speed: 0.8 });
  scene.add(cube);

  const ball = new THREE.Mesh(new THREE.SphereGeometry(0.25, 32, 16), new THREE.MeshStandardMaterial({ color: 0xd95a40, roughness: 0.4 }));
  ball.name = "Ball";
  ball.position.set(1.5, 0.25, 0.8);
  ball.castShadow = true;
  const motion = component<Ball>(ball, "Ball", { speed: 2.5, rise: 0 });
  scene.add(ball);

  // Every tick: the cube turns, the ball moves and hops.
  game.each((time) => {
    cube.rotation.y += cube.userData.Spin.speed * time.delta;

    const move = game.input.axis("move");
    ball.position.x = THREE.MathUtils.clamp(ball.position.x + move.x * motion.speed * time.delta, -2.75, 2.75);
    ball.position.z = THREE.MathUtils.clamp(ball.position.z - move.y * motion.speed * time.delta, -2.75, 2.75);

    const grounded = ball.position.y <= 0.25 + 1e-4;
    if (grounded && game.input.justPressed("jump")) {
      motion.rise = 4;
      progress.hops += 1;
      hopsText.textContent = `Hops: ${progress.hops}`;
      game.shake.add(0.15);
    }
    motion.rise -= 12 * time.delta;
    ball.position.y = Math.max(0.25, ball.position.y + motion.rise * time.delta);
    if (ball.position.y <= 0.25) motion.rise = 0;
  });
}
