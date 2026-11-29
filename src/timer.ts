import { useCallback, useEffect, useReducer, useState } from "react";

const MIN = 60_000;
export const PRESETS = [5, 15, 25, 45];
const POMO = { focus: 25, short: 5, long: 15, longEvery: 4 };

export type Phase = "focus" | "break";
export interface TimerState {
  status: "idle" | "running" | "paused" | "done";
  total: number; // ms
  remaining: number; // ms, valid when not running
  endsAt: number; // epoch ms, valid when running
  pomodoro: boolean;
  phase: Phase;
  round: number;
}

const initial: TimerState = {
  status: "idle",
  total: 25 * MIN,
  remaining: 25 * MIN,
  endsAt: 0,
  pomodoro: false,
  phase: "focus",
  round: 1,
};

export function remainingOf(s: TimerState) {
  return s.status === "running" ? Math.max(0, s.endsAt - Date.now()) : s.remaining;
}

export function format(ms: number) {
  const t = Math.ceil(ms / 1000);
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const s = t % 60;
  const ss = String(s).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** Short two-note chime made with WebAudio (no sound files). */
function chime() {
  const ctx = new AudioContext();
  const t0 = ctx.currentTime;
  [660, 880].forEach((freq, i) => {
    const o = ctx.createOscillator();
    const g = ctx.createGain();
    const at = t0 + i * 0.18;
    o.type = "sine";
    o.frequency.value = freq;
    g.gain.setValueAtTime(0.0001, at);
    g.gain.exponentialRampToValueAtTime(0.18, at + 0.02);
    g.gain.exponentialRampToValueAtTime(0.0001, at + 0.4);
    o.connect(g).connect(ctx.destination);
    o.start(at);
    o.stop(at + 0.45);
  });
  setTimeout(() => ctx.close(), 1000);
}

function running(s: TimerState, minutes: number, patch: Partial<TimerState>): TimerState {
  const total = minutes * MIN;
  return { ...s, ...patch, status: "running", total, remaining: total, endsAt: Date.now() + total };
}

/**
 * Timer + Pomodoro. No interval runs unless the timer is running, and the
 * once-a-second display tick only runs while the notch is on screen.
 */
export function useTimer(visible: boolean) {
  const [s, setS] = useState(initial);
  const [, redraw] = useReducer((x: number) => x + 1, 0);

  // Completion: one timeout to the end, independent of the display.
  useEffect(() => {
    if (s.status !== "running") return;
    const t = setTimeout(() => {
      chime();
      setS((p) => {
        if (!p.pomodoro) return { ...p, status: "done", remaining: 0 };
        if (p.phase === "focus") {
          const long = p.round % POMO.longEvery === 0;
          return running(p, long ? POMO.long : POMO.short, { phase: "break" });
        }
        return running(p, POMO.focus, { phase: "focus", round: p.round + 1 });
      });
    }, Math.max(0, s.endsAt - Date.now()));
    return () => clearTimeout(t);
  }, [s.status, s.endsAt]);

  // Display tick, aligned to whole seconds.
  useEffect(() => {
    if (s.status !== "running" || !visible) return;
    let t: ReturnType<typeof setTimeout>;
    const tick = () => {
      redraw();
      const left = s.endsAt - Date.now();
      t = setTimeout(tick, (left % 1000 || 1000) + 5);
    };
    tick();
    return () => clearTimeout(t);
  }, [s.status, s.endsAt, visible]);

  const start = useCallback(
    (minutes?: number) =>
      setS((p) =>
        p.pomodoro
          ? running(p, POMO.focus, { phase: "focus", round: 1 })
          : running(p, minutes ?? p.total / MIN, {}),
      ),
    [],
  );
  const pause = useCallback(
    () => setS((p) => (p.status === "running" ? { ...p, status: "paused", remaining: remainingOf(p) } : p)),
    [],
  );
  const resume = useCallback(
    () => setS((p) => (p.status === "paused" ? { ...p, status: "running", endsAt: Date.now() + p.remaining } : p)),
    [],
  );
  const reset = useCallback(
    () => setS((p) => ({ ...initial, pomodoro: p.pomodoro, total: p.pomodoro ? POMO.focus * MIN : p.total, remaining: p.pomodoro ? POMO.focus * MIN : p.total })),
    [],
  );
  const pick = useCallback(
    (minutes: number) => setS(() => ({ ...initial, pomodoro: false, total: minutes * MIN, remaining: minutes * MIN })),
    [],
  );
  const togglePomodoro = useCallback(
    () => setS((p) => ({ ...initial, pomodoro: !p.pomodoro, total: !p.pomodoro ? POMO.focus * MIN : p.total, remaining: !p.pomodoro ? POMO.focus * MIN : p.total })),
    [],
  );
  const acknowledge = useCallback(() => setS((p) => (p.status === "done" ? { ...p, status: "idle", remaining: p.total } : p)), []);

  return { s, start, pause, resume, reset, pick, togglePomodoro, acknowledge };
}

export type Timer = ReturnType<typeof useTimer>;
