// Starts the game. The game itself is in src/game/.
import { Game } from "./z3d";
import { setup } from "./game/game";

const canvas = document.querySelector<HTMLCanvasElement>("#game")!;
const game = await Game.create(canvas, {
  // What the player does, and what does it (see src/z3d/input.ts for every binding).
  input: {
    move: ["WASD", "Arrows", "gamepad:LeftStick"],
    jump: ["Space", "gamepad:South"],
    pause: ["Escape", "gamepad:Start"],
  },
});
// `z3d open systems/<name>` (or a playtest's `scene = "systems/<name>"`) plays that system's
// sandbox (src/game/systems/<name>/sandbox.ts) in place of the game, while it's developed.
// A `setup` may be async (physics and navigation load WebAssembly): the game starts after it.
const sandbox = import.meta.env.DEV ? new URLSearchParams(location.search).get("z3d-scene") : null;
if (sandbox) {
  const sandboxes = import.meta.glob<{ setup: (game: Game) => unknown }>("./game/systems/*/sandbox.ts");
  const open = sandboxes[`./game/${sandbox}/sandbox.ts`];
  if (!open) throw new Error(`there's no src/game/${sandbox}/sandbox.ts`);
  await (await open()).setup(game);
} else {
  await setup(game);
}
game.start();
