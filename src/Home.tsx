import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { format, PRESETS, remainingOf, type Timer } from "./timer";
import type { Media } from "./useLive";
import { useArtColor } from "./useArtColor";
import Lyrics from "./Lyrics";
import { Cup, LyricsIcon, Next, Pause, Play, Prev, Reset } from "./icons";

export default function Home({
  timer,
  coffee,
  toggleCoffee,
  media,
  active,
}: {
  timer: Timer;
  coffee: boolean;
  toggleCoffee: () => void;
  media: Media | null;
  active: boolean;
}) {
  const [lyrics, setLyrics] = useState(() => localStorage.getItem(LYRICS_KEY) === "1");
  const showLyrics = lyrics && !!media;
  const progress = useProgress(media, active, showLyrics ? LYRICS_TICK_MS : TICK_MS);
  const toggleLyrics = () => {
    localStorage.setItem(LYRICS_KEY, lyrics ? "0" : "1");
    setLyrics(!lyrics);
  };
  return (
    <div className="home">
      <MediaCard media={media} progress={progress} lyrics={lyrics} toggleLyrics={toggleLyrics} />
      {showLyrics && active ? (
        <Lyrics media={media} pos={progress?.pos ?? null} />
      ) : (
        <>
          <TimerCard timer={timer} />
          <CoffeeCard on={coffee} toggle={toggleCoffee} />
        </>
      )}
    </div>
  );
}

const LYRICS_KEY = "wisp.lyrics"; // off until asked for: it needs the internet
const LYRICS_TICK_MS = 200;

const control = (action: "toggle" | "next" | "prev") => () => invoke("media_control", { action });

const TICK_MS = 500; // the progress bar moves on only while Home is showing

/** Where the track is now: the app's last report, moved on while playing. */
function useProgress(media: Media | null, active: boolean, tick: number) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active || !media?.playing || media.durationMs == null) return;
    const id = setInterval(() => setNow(Date.now()), tick);
    return () => clearInterval(id);
  }, [active, media?.playing, media?.durationMs, tick]);
  if (!media || media.durationMs == null || media.positionMs == null) return null;
  const moved = media.playing ? Math.max(0, now - media.atMs) : 0;
  return { pos: Math.min(media.durationMs, media.positionMs + moved), dur: media.durationMs };
}

const clock = (ms: number) => {
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
};

function MediaCard({
  media,
  progress,
  lyrics,
  toggleLyrics,
}: {
  media: Media | null;
  progress: { pos: number; dur: number } | null;
  lyrics: boolean;
  toggleLyrics: () => void;
}) {
  const tint = useArtColor(media?.art);
  const [drag, setDrag] = useState<number | null>(null); // position while the thumb is held
  if (!media) {
    return (
      <section className="card media idle" aria-label="Now playing">
        <span className="card-title">Nothing playing</span>
      </section>
    );
  }
  const pos = drag ?? progress?.pos ?? 0;
  return (
    <section
      className={`card media${tint ? " tinted" : ""}`}
      aria-label="Now playing"
      style={tint ? { ["--art" as string]: tint } : undefined}
    >
      {media.art ? <img className="art" src={media.art} alt="" draggable={false} onError={(e) => (e.currentTarget.style.visibility = "hidden")} /> : <span className="art" />}
      <div className="media-main">
        <div className="media-text">
          <span className="media-title">{media.title}</span>
          <span className="media-artist">{media.artist || " "}</span>
        </div>
        {progress && (
          <div className="media-progress">
            <span>{clock(pos)}</span>
            <input
              type="range"
              min={0}
              max={progress.dur}
              step={1000}
              value={pos}
              disabled={!media.canSeek}
              aria-label="Position in the track"
              aria-valuetext={`${clock(pos)} of ${clock(progress.dur)}`}
              style={{ ["--p" as string]: `${(pos / progress.dur) * 100}%` }}
              onChange={(e) => setDrag(Number(e.target.value))}
              onPointerUp={() => {
                if (drag != null) invoke("media_seek", { positionMs: Math.round(drag) });
                setDrag(null);
              }}
              onKeyUp={() => {
                if (drag != null) invoke("media_seek", { positionMs: Math.round(drag) });
                setDrag(null);
              }}
            />
            <span>-{clock(Math.max(0, progress.dur - pos))}</span>
          </div>
        )}
      </div>
      <div className="media-ctrls">
        <button className="icon-btn ghost" aria-label="Previous" onClick={control("prev")} disabled={!media.canPrev}>
          <Prev size={14} />
        </button>
        <button className="icon-btn primary big" aria-label={media.playing ? "Pause" : "Play"} onClick={control("toggle")}>
          {media.playing ? <Pause /> : <Play />}
        </button>
        <button className="icon-btn ghost" aria-label="Next" onClick={control("next")} disabled={!media.canNext}>
          <Next size={14} />
        </button>
        <button className={`icon-btn ghost${lyrics ? " on" : ""}`} aria-label="Lyrics" aria-pressed={lyrics} title="Lyrics (from lrclib.net)" onClick={toggleLyrics}>
          <LyricsIcon size={14} />
        </button>
      </div>
    </section>
  );
}

function TimerCard({ timer }: { timer: Timer }) {
  const { s, start, pause, resume, reset, pick, togglePomodoro } = timer;
  const active = s.status === "running" || s.status === "paused";
  const label = s.pomodoro ? (s.phase === "focus" ? `Focus · round ${s.round}` : "Break") : "Timer";

  return (
    <section className="card timer" aria-label="Timer">
      <div className="card-head">
        <span className="card-title">{label}</span>
        <button className={`chip${s.pomodoro ? " on" : ""}`} aria-pressed={s.pomodoro} onClick={togglePomodoro}>
          Pomodoro
        </button>
      </div>
      <div className="timer-row">
        <span className="timer-big" role="timer">
          {format(remainingOf(s))}
        </span>
        <div className="timer-ctrls">
          {s.status === "running" ? (
            <button className="icon-btn primary" aria-label="Pause" onClick={pause}>
              <Pause />
            </button>
          ) : (
            <button
              className="icon-btn primary"
              aria-label={s.status === "paused" ? "Resume" : "Start"}
              onClick={() => (s.status === "paused" ? resume() : start())}
            >
              <Play />
            </button>
          )}
          <button className="icon-btn" aria-label="Reset" onClick={reset} disabled={!active && s.status !== "done"}>
            <Reset />
          </button>
        </div>
      </div>
      {s.pomodoro ? (
        <p className="hint">25 min focus, 5 min break, a 15 min break every 4th round.</p>
      ) : (
        <div className="presets">
          {PRESETS.map((m) => (
            <button
              key={m}
              className={`chip${!active && s.total === m * 60_000 ? " on" : ""}`}
              onClick={() => pick(m)}
              disabled={active}
            >
              {m}m
            </button>
          ))}
        </div>
      )}
    </section>
  );
}

function CoffeeCard({ on, toggle }: { on: boolean; toggle: () => void }) {
  return (
    <section className="card coffee" aria-label="Coffee">
      <button className={`coffee-btn${on ? " on" : ""}`} aria-pressed={on} onClick={toggle}>
        <Cup size={22} />
        <span className="coffee-label">{on ? "Awake" : "Coffee"}</span>
        <span className="coffee-sub">{on ? "PC stays on" : "Off"}</span>
      </button>
    </section>
  );
}
