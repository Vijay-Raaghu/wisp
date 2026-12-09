import { invoke } from "@tauri-apps/api/core";

/** Logical sizes of the visible shape. COLLAPSED must match PILL_W/PILL_H in notch.rs. */
export const COLLAPSED = { w: 256, h: 32 }; // 240 px pill + the 8 px shoulders
export const EXPANDED = { w: 500, h: 280 };

/** Limit the window's clickable/drawn area to the visible shape. */
export function setRegion(size: { w: number; h: number }) {
  return invoke("notch_set_region", size).catch(() => {});
}

/** Let the notch take keyboard focus (typing a note) or give it up. */
export function takeFocus(take: boolean) {
  return invoke("notch_focus", { take }).catch(() => {});
}

export const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
