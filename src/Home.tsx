import { format, PRESETS, remainingOf, type Timer } from "./timer";
import { Cup, Pause, Play, Reset } from "./icons";

export default function Home({ timer, coffee, toggleCoffee }: { timer: Timer; coffee: boolean; toggleCoffee: () => void }) {
  return (
    <div className="home">
      <TimerCard timer={timer} />
      <CoffeeCard on={coffee} toggle={toggleCoffee} />
    </div>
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
