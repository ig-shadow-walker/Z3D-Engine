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
setup(game);
game.start();
