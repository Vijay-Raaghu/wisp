/** Synced lyrics from LRCLIB (lrclib.net, a free community database).
 *  Only asked while the lyrics panel is on; only the song's title, artist and
 *  length are sent. Kept in memory for the session, never saved. */

export interface Line {
  at: number; // ms
  text: string;
}
interface Hit {
  duration?: number;
  syncedLyrics?: string | null;
}

const API = "https://lrclib.net/api";
const KEEP = 40;
const cache = new Map<string, Promise<Line[] | null>>();

/** "Song (Official Video) ft. X" -> "Song" */
const clean = (s: string) =>
  s
    .replace(/\s*[([][^)\]]*\b(official|video|audio|lyrics?|remaster(ed)?|feat|ft|hd|4k|mv|visuali[sz]er|full song)\b[^)\]]*[)\]]/gi, "")
    .replace(/\s+(feat|ft)\.?\s.+$/i, "")
    .replace(/\s+-\s+topic$/i, "")
    .trim();

/** "[01:02.50] words" lines, sorted. */
export function parse(lrc: string): Line[] {
  const out: Line[] = [];
  for (const row of lrc.split(/\r?\n/)) {
    const text = row.replace(/\[[^\]]*\]/g, "").trim();
    for (const m of row.matchAll(/\[(\d+):(\d+(?:\.\d+)?)\]/g)) out.push({ at: (Number(m[1]) * 60 + Number(m[2])) * 1000, text });
  }
  return out.sort((a, b) => a.at - b.at);
}

async function get<T>(path: string, params: Record<string, string>): Promise<T | null> {
  const r = await fetch(`${API}/${path}?${new URLSearchParams(params)}`);
  if (r.status === 404) return null;
  if (!r.ok) throw new Error(`lyrics: ${r.status}`);
  return r.json();
}

async function find(title: string, artist: string, durationMs: number | null): Promise<Line[] | null> {
  const secs = durationMs ? Math.round(durationMs / 1000) : null;
  let [t, a] = [clean(title), clean(artist)];
  if (secs && a) {
    const exact = await get<Hit>("get", { track_name: t, artist_name: a, duration: String(secs) });
    if (exact?.syncedLyrics) return parse(exact.syncedLyrics);
  }
  // Browsers report "Artist - Song" as the title and the channel as the artist.
  const split = t.match(/^(.+?)\s+[-–—|]\s+(.+)$/);
  const tries = [a ? { track_name: t, artist_name: a } : null, split ? { track_name: clean(split[2]), artist_name: clean(split[1]) } : null];
  for (const q of tries) {
    if (!q) continue;
    const hits = ((await get<Hit[]>("search", q)) ?? []).filter((h) => h.syncedLyrics);
    const off = (h: Hit) => (secs && h.duration ? Math.abs(h.duration - secs) : 0);
    const best = hits.sort((x, y) => off(x) - off(y))[0];
    // Another version of the song would run out of step.
    if (best?.syncedLyrics && off(best) <= 4) return parse(best.syncedLyrics);
  }
  return null;
}

export function lyricsFor(title: string, artist: string, durationMs: number | null) {
  const key = `${title}\n${artist}`;
  let hit = cache.get(key);
  if (!hit) {
    hit = find(title, artist, durationMs);
    hit.catch(() => cache.delete(key)); // offline: try again next time
    cache.set(key, hit);
    if (cache.size > KEEP) cache.delete(cache.keys().next().value!);
  }
  return hit;
}
