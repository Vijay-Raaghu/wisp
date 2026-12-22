import { invoke } from "@tauri-apps/api/core";

/** Logical sizes of the visible shape. COLLAPSED must match PILL_W/PILL_H in notch.rs. */
export const COLLAPSED = { w: 210, h: 38 }; // 210 x 32 island + the 6 px gap above it
export const EXPANDED = { w: 500, h: 286 };

/** Limit the window's clickable/drawn area to the visible shape. */
export function setRegion(size: { w: number; h: number }) {
  return invoke("notch_set_region", size).catch(() => {});
}

/** Let the notch take keyboard focus (typing a note) or give it up. */
export function takeFocus(take: boolean) {
  return invoke("notch_focus", { take }).catch(() => {});
}

/** Where the mouse is in this window (logical px), and whether the window has focus. */
export async function cursorAt() {
  const c = await invoke<[number, number, boolean] | null>("cursor_at").catch(() => null);
  return c && { x: c[0], y: c[1], focused: c[2] };
}

export const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
