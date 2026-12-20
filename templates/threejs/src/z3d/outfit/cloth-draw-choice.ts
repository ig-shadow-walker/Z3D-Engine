/*
 * HOW THE CLOTH IS DRAWN (Aryan, 2026-12-17: "the smoother drawing of the mesh"): `smooth` puts each
 * point of the garment on the triangle of handles under it (`cloth-draw.ts`, Unreal's way); `handles`
 * skins it to its nearest handles as before. Kept in this browser, to compare — the Outfit tab's switch
 * also changes how a saved outfit is drawn in Inspect and 3D Animation, until switched back.
 *
 * (Which ENGINE moved the cloth was a choice here too, until Aryan kept the game engines' method on
 * 2026-12-17: `cloth-xpbd.ts` is the only one now.)
 */
export type ClothDraw = 'smooth' | 'handles'

// z3d: no browser storage and no React here — `smooth` (the platform's default) unless a game sets it.
let drawn: ClothDraw = 'smooth'

export function clothDraw(): ClothDraw {
  return drawn
}

/** Takes effect for outfits worn after it is called (the cloth reads it as it starts). */
export function setClothDraw(next: ClothDraw): void {
  drawn = next
}
