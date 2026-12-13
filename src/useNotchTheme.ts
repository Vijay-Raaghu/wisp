import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface NotchTheme {
  preset: string;
  glass: boolean;
  tint: string;
  alpha: number;
}
interface ThemeState {
  theme: NotchTheme;
  look: NotchTheme;
  light: boolean;
}

/** The notch's theme (Settings -> Notch). With glass, the colour sits on the
 *  native glass window behind the notch, so the page itself stays clear. */
export function useNotchTheme() {
  const [s, setS] = useState<ThemeState | null>(null);
  useEffect(() => {
    const load = () => invoke<ThemeState>("notch_theme").then(setS).catch(() => {});
    load();
    const un = listen("notch-theme", load);
    return () => {
      un.then((f) => f());
    };
  }, []);
  const look = s?.look;
  const n = parseInt((look?.tint ?? "#000000").replace("#", ""), 16) || 0;
  const bg = !look ? "#000" : look.glass ? "transparent" : `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${look.alpha})`;
  return { bg, light: !!s?.light, glass: !!look?.glass };
}
