import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { COLLAPSED, EXPANDED, reducedMotion, setRegion } from "./notch";
import { format, PRESETS, remainingOf, useTimer, type Timer } from "./timer";
import { Cup, Pause, Play, Reset } from "./icons";
import "./App.css";

const CLOSE_DELAY = 200; // ms grace before collapsing, so brushing the edge doesn't flicker

export default function App() {
  const [open, setOpen] = useState(false);
  const [visible, setVisible] = useState(true);
  const [coffee, setCoffee] = useState(false);
  const openRef = useRef(false);
  const closeTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const timer = useTimer(visible);

  useEffect(() => {
    const un = listen<boolean>("notch-visible", (e) => setVisible(e.payload));
    const noMenu = (e: MouseEvent) => e.preventDefault();
    window.addEventListener("contextmenu", noMenu);
    return () => {
      un.then((f) => f());
      window.removeEventListener("contextmenu", noMenu);
    };
  }, []);

  async function expand() {
    clearTimeout(closeTimer.current);
    if (openRef.current) return;
    openRef.current = true;
    await setRegion(EXPANDED); // grow the hit area first, then animate
    if (openRef.current) setOpen(true);
    timer.acknowledge();
  }

  function scheduleCollapse() {
    clearTimeout(closeTimer.current);
    closeTimer.current = setTimeout(() => {
      openRef.current = false;
      setOpen(false);
      if (reducedMotion()) setRegion(COLLAPSED); // no transition, so no transitionend
    }, CLOSE_DELAY);
  }

  function onTransitionEnd(e: React.TransitionEvent) {
    if (e.target === e.currentTarget && e.propertyName === "clip-path" && !openRef.current) {
      setRegion(COLLAPSED); // shrink the hit area once the shape has closed
    }
  }

  async function toggleCoffee() {
    const next = !coffee;
    await invoke("set_coffee", { on: next });
    setCoffee(next);
  }

  return (
    <div
      className={`notch${open ? " open" : ""}`}
      onMouseEnter={expand}
      onMouseLeave={scheduleCollapse}
      onTransitionEnd={onTransitionEnd}
    >
      <Strip timer={timer} coffee={coffee} />
      <div className="body" aria-hidden={!open} inert={!open}>
        <TimerCard timer={timer} />
        <CoffeeCard on={coffee} toggle={toggleCoffee} />
      </div>
    </div>
  );
}

/** The 32px top strip, visible collapsed and expanded. */
function Strip({ timer, coffee }: { timer: Timer; coffee: boolean }) {
  const { s } = timer;
  let right = "";
  if (s.status === "running" || s.status === "paused") right = format(remainingOf(s));
  if (s.status === "done") right = "Time's up";
  return (
    <div className="strip">
      <span className={`coffee-dot${coffee ? " on" : ""}`} aria-label={coffee ? "Coffee on" : undefined}>
        {coffee && <Cup size={14} />}
      </span>
      <span className={`strip-time${s.status === "paused" ? " paused" : ""}${s.status === "done" ? " done" : ""}`}>
        {s.pomodoro && s.status !== "idle" && s.status !== "done" && (
          <span className={`phase ${s.phase}`} aria-hidden />
        )}
        {right}
      </span>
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
      {!s.pomodoro && (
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
