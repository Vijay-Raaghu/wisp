import { useEffect, useState } from "react";

const cache = new Map<string, string | null>();

/** A rich colour taken from album art (average of its saturated pixels), or null. */
export function useArtColor(art: string | null | undefined) {
  const [color, setColor] = useState<string | null>(() => (art ? cache.get(art) ?? null : null));
  useEffect(() => {
    if (!art) return setColor(null);
    if (cache.has(art)) return setColor(cache.get(art) ?? null);
    let live = true;
    const img = new Image();
    img.onload = () => {
      const c = document.createElement("canvas");
      c.width = c.height = 24; // tiny: once per song
      const ctx = c.getContext("2d", { willReadFrequently: true });
      if (!ctx) return;
      ctx.drawImage(img, 0, 0, 24, 24);
      const d = ctx.getImageData(0, 0, 24, 24).data;
      let r = 0, g = 0, b = 0, n = 0;
      for (let i = 0; i < d.length; i += 4) {
        const max = Math.max(d[i], d[i + 1], d[i + 2]);
        const min = Math.min(d[i], d[i + 1], d[i + 2]);
        if (max < 40 || max - min < 30) continue; // skip near-black and greys
        r += d[i];
        g += d[i + 1];
        b += d[i + 2];
        n++;
      }
      const result = n > 20 ? `rgb(${Math.round(r / n)}, ${Math.round(g / n)}, ${Math.round(b / n)})` : null;
      cache.set(art, result);
      if (live) setColor(result);
    };
    img.src = art;
    return () => {
      live = false;
    };
  }, [art]);
  return color;
}
