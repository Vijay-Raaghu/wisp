import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";

/** The current time, re-rendered once a minute on the minute (no polling loop). */
export function useClock() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    let t: ReturnType<typeof setTimeout>;
    const tick = () => {
      setNow(new Date());
      t = setTimeout(tick, 60_000 - (Date.now() % 60_000) + 50); // next minute
    };
    t = setTimeout(tick, 60_000 - (Date.now() % 60_000) + 50);
    // Timers stand still while the PC sleeps: catch up when it wakes.
    const un = listen("power-status", () => {
      clearTimeout(t);
      tick();
    });
    return () => {
      clearTimeout(t);
      un.then((f) => f());
    };
  }, []);
  return now;
}
