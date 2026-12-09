import { invoke } from "@tauri-apps/api/core";
import { format, PRESETS, remainingOf, type Timer } from "./timer";
import type { Media } from "./useLive";
import { useArtColor } from "./useArtColor";
import { Cup, Next, Pause, Play, Prev, Reset } from "./icons";

export default function Home({
  timer,
  coffee,
  toggleCoffee,
  media,
}: {
  timer: Timer;
  coffee: boolean;
  toggleCoffee: () => void;
  media: Media | null;
}) {
  return (
    <div className="home">
      <MediaCard media={media} />
      <TimerCard timer={timer} />
      <CoffeeCard on={coffee} toggle={toggleCoffee} />
    </div>
  );
}

const control = (action: "toggle" | "next" | "prev") => () => invoke("media_control", { action });

function MediaCard({ media }: { media: Media | null }) {
  const tint = useArtColor(media?.art);
  if (!media) {
    return (
      <section className="card media idle" aria-label="Now playing">
        <span className="card-title">Nothing playing</span>
      </section>
    );
  }
  return (
    <section
      className={`card media${tint ? " tinted" : ""}`}
      aria-label="Now playing"
      style={tint ? { ["--art" as string]: tint } : undefined}
    >
      {media.art ? <img className="art" src={media.art} alt="" draggable={false} /> : <span className="art" />}
      <div className="media-text">
        <span className="media-title">{media.title}</span>
        <span className="media-artist">{media.artist || " "}</span>
      </div>
      <div className="media-ctrls">
        <button className="icon-btn ghost" aria-label="Previous" onClick={control("prev")} disabled={!media.canPrev}>
          <Prev size={14} />
        </button>
        <button className="icon-btn primary" aria-label={media.playing ? "Pause" : "Play"} onClick={control("toggle")}>
          {media.playing ? <Pause /> : <Play />}
        </button>
        <button className="icon-btn ghost" aria-label="Next" onClick={control("next")} disabled={!media.canNext}>
          <Next size={14} />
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
