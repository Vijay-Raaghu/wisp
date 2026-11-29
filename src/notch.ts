import { invoke } from "@tauri-apps/api/core";

/** Logical sizes of the visible shape. COLLAPSED must match PILL_W/PILL_H in notch.rs. */
export const COLLAPSED = { w: 200, h: 32 };
export const EXPANDED = { w: 440, h: 156 };

/** Limit the window's clickable/drawn area to the visible shape. */
export function setRegion(size: { w: number; h: number }) {
  return invoke("notch_set_region", size).catch(() => {});
}

export const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
