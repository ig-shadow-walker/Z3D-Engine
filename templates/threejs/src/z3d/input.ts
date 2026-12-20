// z3d's runtime for three.js games: player input as actions, the same way z3d games name
// them. The game reads actions (`input.justPressed("jump")`, `input.axis("move")`), never keys,
// so players' keyboards and gamepads, touch controls and z3d's own presses all work alike.
//
// Bindings, per action:
// - keys by their code: "Space", "Enter", "Escape", "KeyE", "ShiftLeft", "ArrowUp"; or a
//   letter or digit on its own: "E", "1";
// - "WASD" and "Arrows": a direction (an axis action);
// - gamepad buttons by position: "gamepad:South" (Xbox A, PlayStation Cross), "gamepad:East",
//   "gamepad:West", "gamepad:North", "gamepad:LeftShoulder", "gamepad:RightShoulder",
//   "gamepad:LeftTrigger", "gamepad:RightTrigger", "gamepad:Select", "gamepad:Start",
//   "gamepad:DPadUp" (and Down, Left, Right); sticks: "gamepad:LeftStick", "gamepad:RightStick";
//   "gamepad:DPad": the D-pad as a direction (an axis action);
// - mouse buttons: "mouse:Left", "mouse:Right", "mouse:Middle".
// An axis's y is up: W, ArrowUp and a stick pushed forward give y = 1.

export type Bindings = Record<string, string[]>;

export interface Axis {
  x: number;
  y: number;
}

const BUTTONS: Record<string, number> = {
  South: 0, East: 1, West: 2, North: 3, LeftShoulder: 4, RightShoulder: 5, LeftTrigger: 6, RightTrigger: 7,
  Select: 8, Start: 9, LeftStickPress: 10, RightStickPress: 11, DPadUp: 12, DPadDown: 13, DPadLeft: 14, DPadRight: 15,
};

const MOUSE: Record<string, number> = { Left: 0, Middle: 1, Right: 2 };

// A key binding written as a letter or digit becomes its code: "E" is "KeyE", "1" is "Digit1".
function keyCode(binding: string): string {
  if (/^[A-Z]$/.test(binding)) return "Key" + binding;
  if (/^[0-9]$/.test(binding)) return "Digit" + binding;
  return binding;
}

interface Held {
  value: Axis;
  // Ticks left (z3d's presses), or Infinity until released.
  left: number;
}

export class Input {
  private readonly keys = new Set<string>();
  private readonly mouse = new Set<number>();
  private readonly state = new Map<string, { active: boolean; value: Axis }>();
  private readonly before = new Map<string, boolean>();
  // Presses from z3d (`z3d press`, playtests) and touch controls, by action or binding.
  private readonly held = new Map<string, Held>();
  // Gamepad sticks set by z3d (`stick` playtest steps).
  private readonly sticks = new Map<string, Axis>();
  private readonly bindings: Bindings;

  constructor(bindings: Bindings, target: Window = window) {
    this.bindings = bindings;
    target.addEventListener("keydown", (e) => {
      this.keys.add(e.code);
      if (this.boundKey(e.code)) e.preventDefault();
    });
    target.addEventListener("keyup", (e) => this.keys.delete(e.code));
    target.addEventListener("blur", () => {
      this.keys.clear();
      this.mouse.clear();
    });
    target.addEventListener("pointerdown", (e) => this.mouse.add(e.button));
    target.addEventListener("pointerup", (e) => this.mouse.delete(e.button));
    target.addEventListener("pointercancel", () => this.mouse.clear());
  }

  // The actions and their bindings.
  actions(): Bindings {
    return this.bindings;
  }

  pressed(action: string): boolean {
    return this.state.get(action)?.active ?? false;
  }

  justPressed(action: string): boolean {
    return this.pressed(action) && !(this.before.get(action) ?? false);
  }

  justReleased(action: string): boolean {
    return !this.pressed(action) && (this.before.get(action) ?? false);
  }

  // A direction action's value, each part from -1 to 1 (0, 0 when nothing's pressed).
  axis(action: string): Axis {
    return this.state.get(action)?.value ?? { x: 0, y: 0 };
  }

  // Presses an action (or a binding, such as "Space") from code or touch controls, until
  // released or for `ticks` ticks.
  press(input: string, ticks = Infinity, value: Axis = { x: 1, y: 0 }): void {
    this.held.set(input, { value, left: ticks });
  }

  release(input: string): void {
    this.held.delete(input);
  }

  releaseAll(): void {
    this.held.clear();
    this.sticks.clear();
  }

  // Sets a gamepad stick ("left" or "right") as if pushed (0, 0 lets go).
  setStick(stick: string, value: Axis): void {
    if (value.x === 0 && value.y === 0) this.sticks.delete(stick);
    else this.sticks.set(stick, value);
  }

  private boundKey(code: string): boolean {
    const groups: Record<string, string[]> = { WASD: ["KeyW", "KeyA", "KeyS", "KeyD"], Arrows: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"] };
    return Object.values(this.bindings).some((list) => list.some((b) => keyCode(b) === code || (groups[b]?.includes(code) ?? false)));
  }

  private heldValue(name: string): Axis | undefined {
    return this.held.get(name)?.value;
  }

  // Reads every action for this tick. Called by the game before its systems.
  update(): void {
    const pads = typeof navigator.getGamepads === "function" ? navigator.getGamepads().filter((p): p is Gamepad => p !== null) : [];
    const button = (index: number) => pads.some((p) => p.buttons[index]?.pressed);
    const stick = (which: "left" | "right"): Axis => {
      const set = this.sticks.get(which);
      if (set) return set;
      const [ax, ay] = which === "left" ? [0, 1] : [2, 3];
      for (const pad of pads) {
        const x = pad.axes[ax] ?? 0;
        const y = -(pad.axes[ay] ?? 0);
        if (Math.hypot(x, y) > 0.15) return { x, y };
      }
      return { x: 0, y: 0 };
    };
    // z3d presses a key by its code or, for a letter or digit, by itself ("W" is "KeyW").
    const key = (code: string) => this.keys.has(code) || this.held.has(code) || this.held.has(code.replace(/^(Key|Digit)(?=.$)/, ""));

    for (const [action, list] of Object.entries(this.bindings)) {
      this.before.set(action, this.state.get(action)?.active ?? false);
      let x = 0;
      let y = 0;
      let active = false;
      for (const binding of list) {
        if (binding === "WASD" || binding === "Arrows") {
          const [up, down, left, right] = binding === "WASD" ? ["KeyW", "KeyS", "KeyA", "KeyD"] : ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"];
          x += (key(right) ? 1 : 0) - (key(left) ? 1 : 0);
          y += (key(up) ? 1 : 0) - (key(down) ? 1 : 0);
        } else if (binding === "gamepad:LeftStick" || binding === "gamepad:RightStick") {
          const v = stick(binding === "gamepad:LeftStick" ? "left" : "right");
          x += v.x;
          y += v.y;
        } else if (binding === "gamepad:DPad") {
          x += (button(15) || this.held.has("gamepad:DPadRight") ? 1 : 0) - (button(14) || this.held.has("gamepad:DPadLeft") ? 1 : 0);
          y += (button(12) || this.held.has("gamepad:DPadUp") ? 1 : 0) - (button(13) || this.held.has("gamepad:DPadDown") ? 1 : 0);
        } else if (binding.startsWith("gamepad:")) {
          // A real pad's button, or z3d pressing it (`z3d press gamepad:South`).
          const index = BUTTONS[binding.slice(8)];
          if ((index !== undefined && button(index)) || this.held.has(binding)) active = true;
        } else if (binding.startsWith("mouse:")) {
          if (this.mouse.has(MOUSE[binding.slice(6)] ?? -1)) active = true;
        } else {
          const held = this.heldValue(binding);
          if (key(keyCode(binding)) || held) active = true;
        }
      }
      const forced = this.heldValue(action);
      if (forced) {
        x = forced.x;
        y = forced.y;
        active = true;
      }
      const length = Math.hypot(x, y);
      if (length > 1) {
        x /= length;
        y /= length;
      }
      if (length > 0.01) active = true;
      this.state.set(action, { active, value: { x, y } });
    }
  }

  // Counts down z3d's timed presses. Called by the game after its systems.
  afterTick(): void {
    for (const [name, held] of this.held) {
      held.left -= 1;
      if (held.left <= 0) this.held.delete(name);
    }
  }
}
