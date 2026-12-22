import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Media } from "./useLive";
import { lyricsFor, type Line } from "./lrclib";

const LEAD = 200; // ms: a line lights up just before it's sung

/** The words of the playing song, moving with it. Click a line to jump there. */
export default function Lyrics({ media, pos }: { media: Media; pos: number | null }) {
  const [lines, setLines] = useState<Line[] | null | "loading" | "offline">("loading");

  useEffect(() => {
    let live = true;
    setLines("loading");
    lyricsFor(media.title, media.artist, media.durationMs)
      .then((l) => live && setLines(l))
      .catch(() => live && setLines("offline"));
    return () => {
      live = false;
    };
    // The length can arrive a moment after the title.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [media.title, media.artist, media.durationMs != null]);

  if (!Array.isArray(lines) || !lines.length || pos == null) {
    const text =
      lines === "loading" ? "Looking for the lyrics…" : lines === "offline" ? "Couldn't reach lrclib.net" : pos == null ? "This player doesn't share its position" : "No synced lyrics for this song";
    return (
      <section className="card lyrics empty" aria-label="Lyrics">
        <span>{text}</span>
        <small>Only the title, artist and length are sent to lrclib.net</small>
      </section>
    );
  }
  let on = -1;
  while (on + 1 < lines.length && lines[on + 1].at <= pos + LEAD) on++;
  return (
    <section className="card lyrics" aria-label="Lyrics">
      <ol style={{ translate: `0 ${-Math.max(on, 0) * 30}px` }}>
        {lines.map((l, i) => (
          <li key={i} className={i === on ? "on" : i < on ? "past" : undefined}>
            <button disabled={!media.canSeek} tabIndex={-1} onClick={() => invoke("media_seek", { positionMs: Math.round(l.at) })}>
              {l.text || "♪"}
            </button>
          </li>
        ))}
      </ol>
    </section>
  );
}
