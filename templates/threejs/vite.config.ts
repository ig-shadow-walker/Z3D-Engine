import { defineConfig } from "vite";

// `z3d build --target web` runs `vite build` with this config; relative paths let the game
// be hosted in any folder (itch.io, a sub-path of your site).
export default defineConfig({
  base: "./",
  build: {
    target: "es2022",
    outDir: "dist/web",
    emptyOutDir: true,
    // three.js's WebGPU build is about 850 kB on its own (about 240 kB as servers send it).
    chunkSizeWarningLimit: 1500,
  },
});
