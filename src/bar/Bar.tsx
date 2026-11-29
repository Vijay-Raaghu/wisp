import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useClock } from "../useClock";
import "./bar.css";

interface Win {
  hwnd: number;
  title: string;
  exe: string;
  minimized: boolean;
  aumid?: string | null;
}
interface QsState {
  wifi: boolean | null;
  bluetooth: boolean | null;
  network: string | null;
  brightness: number | null;
}
interface Status {
  hasBattery: boolean;
  battery: number;
  charging: boolean;
  volume: number | null;
  muted: boolean;
}
/** How to start an app: a launcher (AppsFolder) id, or a file/shortcut path. */
interface Launch {
  kind: "app" | "path";
  ref: string;
}
/** A pin on the bar. `match` ties running windows to it: an exe file name, or "aumid:<id>" for Store apps. */
interface BarPin {
  key: string;
  title: string;
  launch: Launch;
  match: string;
  iconKey: string;
}
/** One button on the bar: a pinned app and/or a group of its windows. */
interface Group {
  key: string;
  title: string;
  iconKey?: string;
  launch?: Launch; // to start it when nothing is running / "New window"
  match: string;
  pinned: boolean;
  windows: Win[];
}

const PINS_KEY = "wisp.bar.pins";
const PREVIEW_DELAY = 450; // hover this long before previews appear
const PREVIEW_LEAVE = 250;
const MAX_PREVIEWS = 4;
const SLOT_W = 216;
const fileName = (p: string) => p.split("\\").pop()?.toLowerCase() ?? "";
const matchOf = (w: Win) => (w.aumid ? `aumid:${w.aumid}` : fileName(w.exe));

/** null = never set up (first run: import the Windows taskbar pins). */
function loadPins(): BarPin[] | null {
  const raw = localStorage.getItem(PINS_KEY);
  if (raw === null) return null;
  try {
    return (JSON.parse(raw) as BarPin[]).map(fixMatch);
  } catch {
    return [];
  }
}
/** Windows' "File Explorer" shortcut points at a shell location, not explorer.exe. */
function fixMatch(p: BarPin): BarPin {
  return !p.match && /file explorer/i.test(p.title) ? { ...p, match: "explorer.exe" } : p;
}
function savePins(pins: BarPin[]) {
  localStorage.setItem(PINS_KEY, JSON.stringify(pins));
}
function launch(l: Launch) {
  return l.kind === "app" ? invoke("launcher_open_app", { id: l.ref, admin: false }) : invoke("shelf_open", { path: l.ref });
}

/** An app's notification-area icon (shown while Wisp replaces the taskbar). */
interface TrayIcon {
  key: string;
  tip: string;
  icon: string | null;
}

/** Menu key for right-clicking the bar itself (not an app). */
const BAR_MENU = "__bar";

/** The island taskbar. Everything updates from Rust events; only the clock ticks (once a minute). */
export default function Bar() {
  const [wins, setWins] = useState<Win[]>([]);
  const [active, setActive] = useState(0);
  const [status, setStatus] = useState<Status | null>(null);
  const [pins, setPins] = useState<BarPin[]>(() => loadPins() ?? []);
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [menu, setMenu] = useState<{ key: string; x: number } | null>(null);
  const [preview, setPreview] = useState<{ key: string; x: number } | null>(null);
  const [qs, setQs] = useState<{ right: number } | null>(null);
  const [qsState, setQsState] = useState<QsState | null>(null);
  const [qsError, setQsError] = useState<string | null>(null);
  const hoverTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const leaveTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const previewRef = useRef<HTMLDivElement>(null);
  const qsRef = useRef<HTMLDivElement>(null);
  const [tray, setTray] = useState<TrayIcon[]>([]); // apps' notification-area icons (replace mode)
  const [trayMore, setTrayMore] = useState<{ right: number } | null>(null);
  const trayRef = useRef<HTMLDivElement>(null);
  const sendTimers = useRef<Record<string, ReturnType<typeof setTimeout>>>({});
  const firstSeen = useRef(new Map<string, number>());
  const island = useRef<HTMLDivElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const now = useClock();
  const [replacing, setReplacing] = useState(false); // Windows taskbar hidden by Wisp

  useEffect(() => {
    const loadWins = () =>
      invoke<{ windows: Win[]; active: number }>("bar_windows").then((r) => {
        setWins(r.windows);
        setActive(r.active);
      });
    const loadStatus = () => invoke<Status>("bar_status").then(setStatus);
    loadWins();
    loadStatus();
    // First run: start with the same pins as the Windows taskbar.
    if (loadPins() === null) {
      invoke<{ name: string; lnk: string; target: string }[]>("bar_taskbar_pins").then((tp) => {
        const imported: BarPin[] = tp.map((t) =>
          fixMatch({
            key: `lnk:${t.lnk}`,
            title: t.name,
            launch: { kind: "path", ref: t.lnk },
            match: fileName(t.target),
            iconKey: `path:${t.lnk}`,
          }),
        );
        savePins(imported);
        setPins(imported);
      });
    }
    invoke<{ replace: boolean }>("bar_options").then((o) => setReplacing(o.replace));
    const un1 = listen("bar-windows", loadWins);
    const un2 = listen("bar-status", loadStatus);
    const loadTray = () => invoke<TrayIcon[]>("bar_tray").then(setTray);
    loadTray();
    const un3 = listen("bar-tray", loadTray);
    // Pins live in localStorage, shared with the launcher window.
    const onStorage = (e: StorageEvent) => e.key === PINS_KEY && setPins(loadPins() ?? []);
    window.addEventListener("storage", onStorage);
    const noMenu = (e: MouseEvent) => e.preventDefault();
    window.addEventListener("contextmenu", noMenu);
    // Clicking anywhere outside Wisp closes menus, previews and quick settings.
    const closeAll = () => {
      setMenu(null);
      setPreview(null);
      setQs(null);
      setTrayMore(null);
    };
    window.addEventListener("blur", closeAll);
    return () => {
      window.removeEventListener("blur", closeAll);
      un1.then((f) => f());
      un2.then((f) => f());
      un3.then((f) => f());
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("contextmenu", noMenu);
    };
  }, []);

  const groups = useMemo<Group[]>(() => {
    const out: Group[] = pins.map((p) => ({
      key: p.key,
      title: p.title,
      iconKey: p.iconKey,
      launch: p.launch,
      match: p.match,
      pinned: true,
      windows: [],
    }));
    for (const w of wins) {
      const m = matchOf(w);
      const pin = m && out.find((g) => g.pinned && g.match === m);
      if (pin) {
        pin.windows.push(w);
        continue;
      }
      // Store apps are grouped by their app id and use that app's icon.
      const key = w.aumid ? `app:${w.aumid}` : m && m !== "applicationframehost.exe" ? `exe:${m}` : `win:${w.hwnd}`;
      let g = out.find((x) => x.key === key);
      if (!g) {
        const iconKey = w.aumid ? `app:${w.aumid}` : w.exe ? `path:${w.exe}` : undefined;
        const l: Launch | undefined = w.aumid ? { kind: "app", ref: w.aumid } : w.exe ? { kind: "path", ref: w.exe } : undefined;
        g = { key, title: w.title, iconKey, launch: l, match: m, pinned: false, windows: [] };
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

  // Clickable area = the island + whatever popup is open.
  const reportRegion = () => {
    const rects: [number, number, number, number][] = [];
    for (const el of [island.current, popup.current, previewRef.current, qsRef.current, trayRef.current]) {
      if (!el) continue;
      const r = el.getBoundingClientRect();
      rects.push([r.left, r.top, r.width, r.height]);
    }
    invoke("bar_set_region", { rects });
  };
  useLayoutEffect(reportRegion);
  useEffect(() => {
    const el = island.current;
    if (!el) return;
    const ro = new ResizeObserver(reportRegion);
    ro.observe(el);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Live previews: DWM draws each window into its slot (Rust places them).
  useLayoutEffect(() => {
    if (!preview || !previewRef.current) {
      invoke("bar_preview_hide");
      return;
    }
    const slots = [...previewRef.current.querySelectorAll<HTMLElement>("[data-hwnd]")].map((el) => {
      const r = el.getBoundingClientRect();
      return { hwnd: Number(el.dataset.hwnd), rect: [r.left, r.top, r.width, r.height] };
    });
    invoke("bar_preview_show", { slots });
  }, [preview, groups]);

  function hoverIn(g: Group, e: React.MouseEvent) {
    clearTimeout(leaveTimer.current);
    clearTimeout(hoverTimer.current);
    if (!g.windows.length || menu || qs) return;
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const show = () => setPreview({ key: g.key, x: r.left + r.width / 2 });
    if (preview) show();
    else hoverTimer.current = setTimeout(show, PREVIEW_DELAY);
  }
  function hoverOut() {
    clearTimeout(hoverTimer.current);
    clearTimeout(leaveTimer.current);
    leaveTimer.current = setTimeout(() => setPreview(null), PREVIEW_LEAVE);
  }

  /** Send slider values at most every 80 ms (and the last one always). */
  function throttled(name: string, fn: () => void) {
    clearTimeout(sendTimers.current[name]);
    sendTimers.current[name] = setTimeout(fn, 80);
  }

  function openQs() {
    if (qs) return setQs(null);
    const r = island.current!.getBoundingClientRect();
    setMenu(null);
    setPreview(null);
    setQsError(null);
    setQs({ right: window.innerWidth - r.right });
    invoke<QsState>("qs_state").then(setQsState);
  }

  async function toggleRadio(kind: "wifi" | "bluetooth") {
    if (!qsState) return;
    const on = !qsState[kind];
    setQsState({ ...qsState, [kind]: on });
    setQsError(null);
    try {
      await invoke("qs_set_radio", { kind, on });
    } catch (e) {
      setQsError(String(e));
    }
    invoke<QsState>("qs_state").then(setQsState);
  }

  function click(g: Group) {
    setMenu(null);
    setPreview(null);
    clearTimeout(hoverTimer.current);
    if (!g.windows.length) {
      if (g.launch) launch(g.launch);
      return;
    }
    // Cycle through a group's windows when it's already in front.
    const i = g.windows.findIndex((w) => w.hwnd === active);
    const target = g.windows.length > 1 && i >= 0 ? g.windows[(i + 1) % g.windows.length] : g.windows[i >= 0 ? i : 0];
    invoke("bar_activate", { hwnd: target.hwnd });
  }

  function togglePin(g: Group) {
    let next: BarPin[];
    if (g.pinned) {
      next = pins.filter((p) => p.key !== g.key);
    } else {
      if (!g.launch || !g.iconKey) return;
      const title = g.windows[0]?.title.split(" - ").pop()?.trim() || g.title;
      next = [...pins, { key: `pin:${g.match}`, title, launch: g.launch, match: g.match, iconKey: g.iconKey }];
    }
    savePins(next);
    setPins(next);
    setMenu(null);
  }

  /** One tray icon: clicks go to the app like the Windows tray would send them. */
  function trayButton(t: TrayIcon) {
    const click = (e: React.MouseEvent, button: "left" | "right" | "double") => {
      e.preventDefault();
      e.stopPropagation(); // not the bar's own right-click menu
      setMenu(null);
      setQs(null);
      setTrayMore(null); // like Windows, the icons popup closes after a click
      const dpr = window.devicePixelRatio || 1;
      invoke("bar_tray_click", { key: t.key, button, x: Math.round(e.screenX * dpr), y: Math.round(e.screenY * dpr) });
    };
    return (
      <button
        key={t.key}
        className="bar-tray-ico"
        title={t.tip || undefined}
        aria-label={t.tip || "Tray icon"}
        onClick={(e) => click(e, "left")}
        onDoubleClick={(e) => click(e, "double")}
        onContextMenu={(e) => click(e, "right")}
      >
        {t.icon ? <img src={t.icon} width={16} height={16} alt="" draggable={false} /> : <span className="bar-tray-dot" />}
      </button>
    );
  }

  const time = now.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const date = now.toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" });
  const menuGroup = menu && groups.find((g) => g.key === menu.key);
  const previewGroup = preview && groups.find((g) => g.key === preview.key);
  const previewWins = previewGroup ? previewGroup.windows.slice(0, MAX_PREVIEWS) : [];
  const previewW = previewWins.length * (SLOT_W + 8) + 8;
  const previewLeft = preview ? Math.min(Math.max(preview.x - previewW / 2, 8), window.innerWidth - previewW - 8) : 0;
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
          {menuGroup.launch && (
            <button
              className="bar-menu-item"
              role="menuitem"
              onClick={() => {
                setMenu(null);
                launch(menuGroup.launch!);
              }}
            >
              {menuGroup.windows.length ? "New window" : "Open"}
            </button>
          )}
          {(menuGroup.pinned || menuGroup.launch) && (
            <button className="bar-menu-item" role="menuitem" onClick={() => togglePin(menuGroup)}>
              {menuGroup.pinned ? "Unpin from bar" : "Pin to bar"}
            </button>
          )}
        </div>
      )}

      {menu?.key === BAR_MENU && (
        <div className="bar-menu" ref={popup} style={{ left: menu.x }} role="menu">
          <button
            className="bar-menu-item"
            role="menuitem"
            onClick={() => {
              setMenu(null);
              invoke<{ replace: boolean }>("bar_set_replace", { on: !replacing }).then((o) => setReplacing(o.replace));
            }}
          >
            {replacing ? "Show Windows taskbar" : "Hide Windows taskbar"}
          </button>
          <button
            className="bar-menu-item"
            role="menuitem"
            onClick={() => {
              setMenu(null);
              invoke("open_settings");
            }}
          >
            Wisp settings…
          </button>
        </div>
      )}

      {previewGroup && previewWins.length > 0 && (
        <div
          className="pv"
          ref={previewRef}
          style={{ left: previewLeft, width: previewW }}
          onMouseEnter={() => clearTimeout(leaveTimer.current)}
          onMouseLeave={hoverOut}
        >
          {previewWins.map((w) => (
            <div
              key={w.hwnd}
              className={`pv-slot${w.hwnd === active ? " on" : ""}`}
              onClick={() => {
                setPreview(null);
                invoke("bar_activate", { hwnd: w.hwnd });
              }}
            >
              <div className="pv-head">
                <span className="pv-title">{w.title}</span>
                <button
                  className="pv-x"
                  aria-label={`Close ${w.title}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    invoke("bar_close", { hwnd: w.hwnd });
                  }}
                >
                  ×
                </button>
              </div>
              <div className="pv-thumb" data-hwnd={w.hwnd}>
                {w.minimized && <span>Minimized</span>}
              </div>
            </div>
          ))}
        </div>
      )}

      {trayMore && tray.length > 0 && (
        <div className="bar-tray-pop" ref={trayRef} style={{ right: trayMore.right }} role="group" aria-label="Tray icons">
          {tray.map((t) => trayButton(t))}
        </div>
      )}

      {qs && (
        <div className="qs" ref={qsRef} style={{ right: qs.right }} role="dialog" aria-label="Quick settings">
          <div className="qs-tiles">
            {(["wifi", "bluetooth"] as const).map((k) => {
              const on = qsState?.[k];
              const sub = on == null ? (qsState ? "Not available" : "…") : on ? (k === "wifi" ? qsState?.network ?? "On" : "On") : "Off";
              return (
                <button
                  key={k}
                  className={`qs-tile${on ? " on" : ""}`}
                  aria-pressed={!!on}
                  disabled={on == null}
                  onClick={() => toggleRadio(k)}
                >
                  <span className="qs-tile-name">{k === "wifi" ? "Wi-Fi" : "Bluetooth"}</span>
                  <span className="qs-tile-sub">{sub}</span>
                </button>
              );
            })}
          </div>
          {qsState?.brightness != null && (
            <label className="qs-slider">
              <span className="qs-ico" aria-hidden>
                ☀
              </span>
              <input
                type="range"
                min={0}
                max={100}
                value={qsState.brightness}
                aria-label="Brightness"
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setQsState({ ...qsState, brightness: v });
                  throttled("bright", () => invoke("qs_set_brightness", { level: v }).catch((err) => setQsError(String(err))));
                }}
              />
              <span className="qs-val">{qsState.brightness}</span>
            </label>
          )}
          {vol !== null && (
            <div className="qs-slider">
              <button
                className="qs-ico btn"
                aria-label={status!.muted ? "Unmute" : "Mute"}
                onClick={() => invoke("bar_volume", { action: "mute" })}
              >
                {status!.muted ? "🔇" : "🔊"}
              </button>
              <input
                type="range"
                min={0}
                max={100}
                value={Math.round(vol * 100)}
                aria-label="Volume"
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setStatus({ ...status!, volume: v / 100 });
                  throttled("vol", () => invoke("bar_set_volume", { level: v / 100 }));
                }}
              />
              <span className="qs-val">{Math.round(vol * 100)}</span>
            </div>
          )}
          {qsError && <p className="qs-error">{qsError}</p>}
          <div className="qs-foot">
            <button className="qs-link" onClick={() => invoke("bar_quick_settings")}>
              More in Windows quick settings
            </button>
            <button className="qs-link" onClick={() => invoke("launcher_open_uri", { uri: "ms-settings:" })}>
              Settings
            </button>
          </div>
        </div>
      )}

      <div
        className="island"
        ref={island}
        role="toolbar"
        aria-label="Wisp taskbar"
        onContextMenu={(e) => {
          // Anywhere but an app (apps have their own menu): bar options.
          if ((e.target as HTMLElement).closest(".bar-app")) return;
          setPreview(null);
          setQs(null);
          setMenu(menu?.key === BAR_MENU ? null : { key: BAR_MENU, x: e.clientX });
        }}
      >
        <button
          className="bar-start"
          aria-label="Windows Start"
          title="Windows Start: your apps, All apps, search"
          onClick={() => invoke("bar_windows_start")}
        >
          <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden>
            <defs>
              <linearGradient id="wisp-flame" x1="0" y1="1" x2="0" y2="0">
                <stop offset="0" stopColor="#b46a1c" />
                <stop offset="0.6" stopColor="#f5b25a" />
                <stop offset="1" stopColor="#fff3d6" />
              </linearGradient>
            </defs>
            <path
              d="M12 2.5c1.2 3.2 5.5 5.6 5.5 10.2a5.5 5.5 0 0 1-11 0c0-2.4 1.3-3.9 2.6-5.2.2 1.6.9 2.6 1.9 3.1-.3-3 .3-5.6 1-8.1z"
              fill="url(#wisp-flame)"
            />
            <circle cx="12" cy="13.4" r="2.1" fill="#fff" opacity="0.85" />
          </svg>
        </button>
        <button className="bar-start" aria-label="Wisp Start" title="Wisp Start: pins, groups, power" onClick={() => invoke("bar_start")}>
          <span className="start-dot" />
        </button>
        <span className="bar-sep" />
        <div className="bar-apps">
          {groups.map((g) => {
            const isActive = g.windows.some((w) => w.hwnd === active);
            const icon = g.iconKey ? icons[g.iconKey] : undefined;
            return (
              <button
                key={g.key}
                className={`bar-app${isActive ? " active" : ""}${g.windows.length ? " running" : ""}`}
                title={g.windows.length === 1 ? g.windows[0].title : g.title}
                aria-label={g.title}
                onClick={() => click(g)}
                onMouseEnter={(e) => hoverIn(g, e)}
                onMouseLeave={hoverOut}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setPreview(null);
                  setQs(null);
                  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
                  setMenu(menu?.key === g.key ? null : { key: g.key, x: r.left + r.width / 2 });
                }}
              >
                {icon ? <img src={icon} alt="" draggable={false} /> : <span className="bar-app-fallback">{g.title.slice(0, 1)}</span>}
                <span className="run-dot" aria-hidden />
              </button>
            );
          })}
        </div>
        <span className="bar-sep" />
        <div className="bar-status">
          {tray.length > 0 && (
            // Tray icons stay out of the bar: one ^ opens them, like Windows' hidden icons.
            <button
              className={`bar-tray-ico more${trayMore ? " on" : ""}`}
              aria-label="Tray icons"
              aria-expanded={!!trayMore}
              title="Tray icons"
              onClick={(e) => {
                const r = e.currentTarget.getBoundingClientRect();
                setMenu(null);
                setQs(null);
                setTrayMore(trayMore ? null : { right: Math.max(8, window.innerWidth - r.right - 60) });
              }}
            >
              <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden>
                <path d="M4 10l4-4 4 4" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </button>
          )}
          {vol !== null && (
            <button
              className="bar-stat"
              title={status!.muted ? "Muted (click to unmute, scroll to change)" : `Volume ${Math.round(vol * 100)}% (click to mute, scroll to change)`}
              onClick={openQs}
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
            <button className="bar-stat" title={status.charging ? "Charging" : "On battery"} onClick={openQs}>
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
          <button className="bar-clock" title={date} onClick={openQs}>
            {time}
          </button>
        </div>
      </div>
    </div>
  );
}
