import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./bar.css";

interface Win {
  hwnd: number;
  title: string;
  exe: string;
  minimized: boolean;
  aumid?: string | null;
}
interface Status {
  hasBattery: boolean;
  battery: number;
  charging: boolean;
  volume: number | null;
  muted: boolean;
}
interface PinRef {
  key: string;
  title: string;
  kind: "app" | "setting" | "file";
  ref: string;
}
/** One button on the bar: a pinned app and/or a group of its windows. */
interface Group {
  key: string;
  title: string;
  iconKey?: string;
  appId?: string; // to launch when nothing is running
  pinned: boolean;
  windows: Win[];
}

const fileName = (p: string) => p.split("\\").pop()?.toLowerCase() ?? "";
const loadPins = (): PinRef[] => {
  try {
    return (JSON.parse(localStorage.getItem("wisp.pins") ?? "[]") as PinRef[]).filter((p) => p.kind === "app");
  } catch {
    return [];
  }
};

function useClock() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    let t: ReturnType<typeof setTimeout>;
    const tick = () => {
      setNow(new Date());
      t = setTimeout(tick, 60_000 - (Date.now() % 60_000) + 50); // next minute
    };
    t = setTimeout(tick, 60_000 - (Date.now() % 60_000) + 50);
    return () => clearTimeout(t);
  }, []);
  return now;
}

/** The island taskbar. Everything updates from Rust events; only the clock ticks (once a minute). */
export default function Bar() {
  const [wins, setWins] = useState<Win[]>([]);
  const [active, setActive] = useState(0);
  const [status, setStatus] = useState<Status | null>(null);
  const [pins, setPins] = useState<PinRef[]>(loadPins);
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [menu, setMenu] = useState<{ key: string; x: number } | null>(null);
  const firstSeen = useRef(new Map<string, number>());
  const island = useRef<HTMLDivElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const now = useClock();

  useEffect(() => {
    const loadWins = () =>
      invoke<{ windows: Win[]; active: number }>("bar_windows").then((r) => {
        setWins(r.windows);
        setActive(r.active);
      });
    const loadStatus = () => invoke<Status>("bar_status").then(setStatus);
    loadWins();
    loadStatus();
    const un1 = listen("bar-windows", loadWins);
    const un2 = listen("bar-status", loadStatus);
    // Pins live in localStorage, shared with the launcher window.
    const onStorage = (e: StorageEvent) => e.key === "wisp.pins" && setPins(loadPins());
    window.addEventListener("storage", onStorage);
    const noMenu = (e: MouseEvent) => e.preventDefault();
    window.addEventListener("contextmenu", noMenu);
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("contextmenu", noMenu);
    };
  }, []);

  const groups = useMemo<Group[]>(() => {
    const out: Group[] = pins.map((p) => ({
      key: p.key,
      title: p.title,
      iconKey: p.key,
      appId: p.ref,
      pinned: true,
      windows: [],
    }));
    for (const w of wins) {
      const exe = fileName(w.exe);
      const pin = out.find(
        (g) => g.pinned && (w.aumid ? g.appId === w.aumid : !!exe && !!g.appId?.toLowerCase().endsWith(exe)),
      );
      if (pin) {
        pin.windows.push(w);
        continue;
      }
      // Store apps are grouped by their app id and use that app's icon.
      const key = w.aumid ? `app:${w.aumid}` : exe && exe !== "applicationframehost.exe" ? `exe:${exe}` : `win:${w.hwnd}`;
      let g = out.find((x) => x.key === key);
      if (!g) {
        const iconKey = w.aumid ? `app:${w.aumid}` : w.exe ? `path:${w.exe}` : undefined;
        g = { key, title: w.title, iconKey, appId: w.aumid ?? undefined, pinned: false, windows: [] };
        out.push(g);
      }
      g.windows.push(w);
    }
    // Keep running buttons in a stable order (first seen), after the pins.
    const t = Date.now();
    for (const g of out) if (!firstSeen.current.has(g.key)) firstSeen.current.set(g.key, t + out.indexOf(g));
    return out.sort((a, b) =>
      a.pinned !== b.pinned ? (a.pinned ? -1 : 1) : a.pinned ? 0 : firstSeen.current.get(a.key)! - firstSeen.current.get(b.key)!,
    );
  }, [pins, wins]);

  // Icons for what's on the bar (cached in Rust).
  useEffect(() => {
    const keys = groups.map((g) => g.iconKey).filter((k): k is string => !!k && !(k in icons));
    if (!keys.length) return;
    invoke<Record<string, string>>("launcher_icons", { keys }).then((found) =>
      setIcons((old) => {
        const next = { ...old };
        for (const k of keys) next[k] = found[k] ?? "";
        return next;
      }),
    );
  }, [groups, icons]);

  // Clickable area = the island (+ the open menu).
  useLayoutEffect(() => {
    const rects: [number, number, number, number][] = [];
    for (const el of [island.current, popup.current]) {
      if (!el) continue;
      const r = el.getBoundingClientRect();
      rects.push([r.left, r.top, r.width, r.height]);
    }
    invoke("bar_set_region", { rects });
  });
  useEffect(() => {
    const el = island.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      const r = el.getBoundingClientRect();
      const rects: [number, number, number, number][] = [[r.left, r.top, r.width, r.height]];
      if (popup.current) {
        const p = popup.current.getBoundingClientRect();
        rects.push([p.left, p.top, p.width, p.height]);
      }
      invoke("bar_set_region", { rects });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  function click(g: Group) {
    setMenu(null);
    if (!g.windows.length) {
      if (g.appId) invoke("launcher_open_app", { id: g.appId, admin: false });
      return;
    }
    // Cycle through a group's windows when it's already in front.
    const i = g.windows.findIndex((w) => w.hwnd === active);
    const target = g.windows.length > 1 && i >= 0 ? g.windows[(i + 1) % g.windows.length] : g.windows[i >= 0 ? i : 0];
    invoke("bar_activate", { hwnd: target.hwnd });
  }

  function togglePin(g: Group) {
    const all: PinRef[] = JSON.parse(localStorage.getItem("wisp.pins") ?? "[]");
    let next: PinRef[];
    if (g.pinned) next = all.filter((p) => p.key !== g.key);
    else return; // pinning needs the app's launcher id: pin from the launcher (Ctrl+P)
    localStorage.setItem("wisp.pins", JSON.stringify(next));
    setPins(loadPins());
    setMenu(null);
  }

  const time = now.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const date = now.toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" });
  const menuGroup = menu && groups.find((g) => g.key === menu.key);
  const vol = status?.volume ?? null;

  return (
    <div className="bar-root" onMouseDown={(e) => e.target === e.currentTarget && setMenu(null)}>
      {menuGroup && (
        <div className="bar-menu" ref={popup} style={{ left: menu!.x }} role="menu">
          <div className="bar-menu-title">{menuGroup.title}</div>
          {menuGroup.windows.map((w) => (
            <div key={w.hwnd} className="bar-menu-row">
              <button
                className="bar-menu-item"
                role="menuitem"
                onClick={() => {
                  setMenu(null);
                  invoke("bar_activate", { hwnd: w.hwnd });
                }}
              >
                {w.title}
              </button>
              <button className="bar-menu-x" aria-label={`Close ${w.title}`} title="Close window" onClick={() => invoke("bar_close", { hwnd: w.hwnd })}>
                ×
              </button>
            </div>
          ))}
          {menuGroup.appId && (
            <button
              className="bar-menu-item"
              role="menuitem"
              onClick={() => {
                setMenu(null);
                invoke("launcher_open_app", { id: menuGroup.appId, admin: false });
              }}
            >
              New window
            </button>
          )}
          {menuGroup.pinned ? (
            <button className="bar-menu-item" role="menuitem" onClick={() => togglePin(menuGroup)}>
              Unpin from bar
            </button>
          ) : (
            <div className="bar-menu-hint">Pin it from the launcher with Ctrl+P</div>
          )}
        </div>
      )}

      <div className="island" ref={island} role="toolbar" aria-label="Wisp taskbar">
        <button className="start" aria-label="Start" title="Start" onClick={() => invoke("bar_start")}>
          <span className="start-dot" />
        </button>
        <span className="sep" />
        <div className="apps">
          {groups.map((g) => {
            const isActive = g.windows.some((w) => w.hwnd === active);
            const icon = g.iconKey ? icons[g.iconKey] : undefined;
            return (
              <button
                key={g.key}
                className={`app${isActive ? " active" : ""}${g.windows.length ? " running" : ""}`}
                title={g.windows.length === 1 ? g.windows[0].title : g.title}
                aria-label={g.title}
                onClick={() => click(g)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
                  setMenu(menu?.key === g.key ? null : { key: g.key, x: r.left + r.width / 2 });
                }}
              >
                {icon ? <img src={icon} alt="" draggable={false} /> : <span className="app-fallback">{g.title.slice(0, 1)}</span>}
                <span className="run-dot" aria-hidden />
              </button>
            );
          })}
        </div>
        <span className="sep" />
        <div className="status">
          {vol !== null && (
            <button
              className="stat"
              title={status!.muted ? "Muted (click to unmute, scroll to change)" : `Volume ${Math.round(vol * 100)}% (click to mute, scroll to change)`}
              onClick={() => invoke("bar_volume", { action: "mute" })}
              onWheel={(e) => invoke("bar_volume", { action: e.deltaY < 0 ? "up" : "down" })}
            >
              <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden>
                <path d="M3 6h2.5L9 3v10L5.5 10H3z" fill="currentColor" />
                {status!.muted ? (
                  <path d="M11 6l3 4M14 6l-3 4" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
                ) : (
                  <path d="M11 5.5a3.5 3.5 0 0 1 0 5" stroke="currentColor" strokeWidth="1.4" fill="none" strokeLinecap="round" />
                )}
              </svg>
              <span>{status!.muted ? "Muted" : `${Math.round(vol * 100)}%`}</span>
            </button>
          )}
          {status?.hasBattery && (
            <button className="stat" title={status.charging ? "Charging" : "On battery"} onClick={() => invoke("bar_quick_settings")}>
              <svg viewBox="0 0 20 12" width="20" height="12" aria-hidden>
                <rect x="0.75" y="0.75" width="16" height="10.5" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.3" />
                <rect x="2.5" y="2.5" width={Math.max(1, (status.battery / 100) * 12.5)} height="7" rx="1.2" fill="currentColor" />
                <rect x="17.6" y="4" width="1.6" height="4" rx="0.8" fill="currentColor" />
              </svg>
              <span>
                {status.battery}%{status.charging ? " ⚡" : ""}
              </span>
            </button>
          )}
          <button className="clock" title={date} onClick={() => invoke("bar_quick_settings")}>
            {time}
          </button>
        </div>
      </div>
    </div>
  );
}
