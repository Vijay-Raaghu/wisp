import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { cursorAt } from "../notch";
import "./dock.css";

/** Wisp dock: Wisp's own Mac-style dock in place of the Windows taskbar
 *  (Settings -> Taskbar -> Wisp dock). Everything updates from Rust events;
 *  the only animation loop runs while the mouse is over the dock or the icons
 *  are still settling, then stops. Ideas from Muelle (MIT, see NOTICE.md). */

interface Win {
  hwnd: number;
  title: string;
  exe: string;
  minimized: boolean;
  aumid?: string | null;
}
interface Theme {
  glass: boolean;
  tint: string;
  alpha: number;
  radius: number;
  icon: number;
  dots: boolean;
  bounce: boolean;
}
interface Options {
  enabled: boolean;
  own: boolean;
  autohide: boolean;
  genie: boolean;
  previews: boolean;
  zoom: boolean;
  theme: Theme & Record<string, unknown>;
}
/** How to start an app: a launcher (AppsFolder) id, or a file/shortcut path. */
interface Launch {
  kind: "app" | "path";
  ref: string;
}
/** A pin. `match` ties running windows to it: an exe file name, or "aumid:<id>" for Store apps. */
interface Pin {
  key: string;
  title: string;
  launch: Launch;
  match: string;
  iconKey: string;
}
/** One icon: a pinned app and/or a group of its windows. */
interface Group {
  key: string;
  title: string;
  iconKey?: string;
  launch?: Launch;
  match: string;
  pinned: boolean;
  windows: Win[];
}

const PINS_KEY = "wisp.dock.pins";
const MAGNIFY = 1.9; // biggest icon, times the normal size
const REACH = 2.3; // icons this many sizes away from the mouse still grow a little
const EASE = 0.3; // share of the way to the target size covered each frame
const PAD = 6; // pill padding around the icons
const BOTTOM = 8; // gap between the pill and the screen edge
const BOUNCE_MS = 2400;
const HIDE_DELAY = 600; // auto-hide: wait this long after the mouse leaves
const PREVIEW_DELAY = 450; // rest on an icon this long to see its windows
const PREVIEW_NEXT = 120; // moving on to the next icon while one is showing
const PREVIEW_AWAY = 400;
const MAX_PREVIEWS = 5;
const WATCH_MS = 200; // while it's out, how often to check where the mouse is
const MENU_AWAY = 1600; // an open menu closes when the mouse stays away this long
const SLIDE_MS = 320; // auto-hide slide, plus a little: the glass follows for this long

const fileName = (p: string) => p.split("\\").pop()?.toLowerCase() ?? "";
const matchOf = (w: Win) => (w.aumid ? `aumid:${w.aumid}` : fileName(w.exe));
const appName = (g: Group) => (g.pinned ? g.title : g.windows[0]?.title.split(" - ").pop()?.trim() || g.title);

/** null = never set up (first run: import the Windows taskbar pins). */
function loadPins(): Pin[] | null {
  const raw = localStorage.getItem(PINS_KEY);
  if (raw === null) return null;
  try {
    return (JSON.parse(raw) as Pin[]).map(fixMatch);
  } catch {
    return [];
  }
}
/** Windows' "File Explorer" shortcut points at a shell location, not explorer.exe. */
function fixMatch(p: Pin): Pin {
  return !p.match && /file explorer/i.test(p.title) ? { ...p, match: "explorer.exe" } : p;
}
function savePins(pins: Pin[]) {
  localStorage.setItem(PINS_KEY, JSON.stringify(pins));
}
function launch(l: Launch, match: string) {
  if (match === "wisp.exe") return invoke("open_settings"); // Wisp is running already
  return l.kind === "app" ? invoke("launcher_open_app", { id: l.ref, admin: false }) : invoke("shelf_open", { path: l.ref });
}
function rgba(hex: string, a: number) {
  const n = parseInt(hex.replace("#", ""), 16) || 0;
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
}
function isLight(hex: string) {
  const n = parseInt(hex.replace("#", ""), 16) || 0;
  return 0.2126 * ((n >> 16) & 255) + 0.7152 * ((n >> 8) & 255) + 0.0722 * (n & 255) > 150;
}
const sameRects = (a: number[][], b: number[][]) =>
  a.length === b.length && a.every((r, i) => r.every((v, j) => Math.abs(v - b[i][j]) < 0.5));

const PV_W = 188; // one preview, with its gap
/** Centered over the icon, kept on screen. */
const previewLeft = (x: number, n: number) => {
  const half = (n * PV_W + 8) / 2;
  return Math.min(Math.max(x, half + 8), window.innerWidth - half - 8);
};

type Menu = { kind: "app"; key: string; x: number } | { kind: "dock"; x: number };

export default function Dock() {
  const [opts, setOpts] = useState<Options | null>(null);
  const [wins, setWins] = useState<Win[]>([]);
  const [active, setActive] = useState(0);
  const [pins, setPins] = useState<Pin[]>(() => loadPins() ?? []);
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [menu, setMenu] = useState<Menu | null>(null);
  const [hover, setHover] = useState<string | null>(null);
  const [launching, setLaunching] = useState<Set<string>>(new Set());
  const firstSeen = useRef(new Map<string, number>());

  const rootRef = useRef<HTMLDivElement>(null);
  const pillRef = useRef<HTMLDivElement>(null);
  const bgRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const labelRef = useRef<HTMLDivElement>(null);
  const edgeRef = useRef<HTMLDivElement>(null);
  const previewRef = useRef<HTMLDivElement>(null);
  const [preview, setPreview] = useState<{ key: string; x: number } | null>(null); // whose windows are showing
  const [shown, setShown] = useState(false); // auto-hide: revealed by the mouse
  const items = useRef<(HTMLElement | null)[]>([]);
  const sizes = useRef<number[]>([]);
  const mouseX = useRef<number | null>(null);
  const raf = useRef(0);
  const sent = useRef<{ region: number[][]; glass: number[] }>({ region: [], glass: [] });

  const theme = opts?.theme;
  const base = (theme?.icon ?? 28) + 16; // 28 (Settings default) -> 44 px icons
  const zoom = opts?.zoom ?? true;
  const radius = Math.min((theme?.radius ?? 15) * 1.2 + 2, (base + PAD * 2) / 2);
  // The animation loop and Rust events read the latest values from here.
  const cfg = useRef({ base, zoom, radius, glass: false });
  cfg.current = { base, zoom, radius, glass: !!theme?.glass };

  useEffect(() => {
    const loadOpts = () => invoke<Options>("dock_options").then(setOpts);
    const loadWins = () =>
      invoke<{ windows: Win[]; active: number }>("wdock_windows").then((r) => {
        setWins(r.windows);
        setActive(r.active);
      });
    loadOpts();
    loadWins();
    // First run: start with the same pins as the Windows taskbar.
    if (loadPins() === null) {
      invoke<{ name: string; lnk: string; target: string }[]>("wdock_taskbar_pins").then((tp) => {
        const imported = tp.map((t) =>
          fixMatch({ key: `lnk:${t.lnk}`, title: t.name, launch: { kind: "path", ref: t.lnk }, match: fileName(t.target), iconKey: `path:${t.lnk}` }),
        );
        savePins(imported);
        setPins(imported);
      });
    }
    const un = [listen("wdock-windows", loadWins), listen("wdock-theme", loadOpts), listen("wdock-placed", () => report(true))];
    const onStorage = (e: StorageEvent) => e.key === PINS_KEY && setPins(loadPins() ?? []);
    window.addEventListener("storage", onStorage);
    const noMenu = (e: MouseEvent) => e.preventDefault();
    window.addEventListener("contextmenu", noMenu);
    const close = () => setMenu(null);
    window.addEventListener("blur", close);
    return () => {
      un.forEach((p) => p.then((f) => f()));
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("contextmenu", noMenu);
      window.removeEventListener("blur", close);
      cancelAnimationFrame(raf.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const groupsRef = useRef<Group[]>([]);
  const groups = useMemo<Group[]>(() => {
    const out: Group[] = pins.map((p) => ({ ...p, pinned: true, windows: [] }));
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
    // Running apps that aren't pinned keep the order they opened in.
    const t = Date.now();
    out.forEach((g, i) => firstSeen.current.has(g.key) || firstSeen.current.set(g.key, t + i));
    return out.sort((a, b) =>
      a.pinned !== b.pinned ? (a.pinned ? -1 : 1) : a.pinned ? 0 : firstSeen.current.get(a.key)! - firstSeen.current.get(b.key)!,
    );
  }, [pins, wins]);
  groupsRef.current = groups;

  // A launch bounce ends when the app's window shows up.
  useEffect(() => {
    if (!launching.size) return;
    const done = groups.filter((g) => launching.has(g.key) && g.windows.length);
    if (done.length) setLaunching((s) => new Set([...s].filter((k) => !done.some((g) => g.key === k))));
  }, [groups, launching]);

  // Sharp icons (cached in Rust); the dock magnifies them.
  useEffect(() => {
    const keys = groups.map((g) => g.iconKey && `big:${g.iconKey}`).filter((k): k is string => !!k && !(k in icons));
    if (!keys.length) return;
    invoke<Record<string, string>>("launcher_icons", { keys }).then((found) =>
      setIcons((old) => {
        const next = { ...old };
        for (const k of keys) next[k] = found[k] ?? "";
        return next;
      }),
    );
  }, [groups, icons]);

  /** Tell Rust what is clickable (window region) and where the glass goes. */
  function report(force = false) {
    const rects: number[][] = [];
    for (const el of [pillRef.current, bgRef.current, labelRef.current, menuRef.current, edgeRef.current, previewRef.current]) {
      if (!el) continue;
      const r = el.getBoundingClientRect();
      if (r.width && r.height) rects.push([r.left, r.top, r.width, r.height]);
    }
    if (force || !sameRects(rects, sent.current.region)) {
      sent.current.region = rects;
      invoke("wdock_set_region", { rects });
    }
    const { glass: on, radius } = cfg.current;
    const bg = bgRef.current?.getBoundingClientRect();
    // Fully tucked away: no glass at all, or its top edge shows as a thin line.
    const glass = bg && on && bg.top < window.innerHeight - 1 ? [bg.left, bg.top, bg.width, bg.height] : [0, 0, 0, 0];
    if (force || !sameRects([glass], [sent.current.glass])) {
      sent.current.glass = glass;
      invoke("wdock_set_glass", { rect: glass, radius });
    }
  }

  /** One animation frame: ease every icon toward its size for the mouse position. */
  function frame() {
    raf.current = 0;
    const { base, zoom } = cfg.current;
    const els = items.current;
    const centers = els.map((el) => {
      if (!el) return 0;
      const r = el.getBoundingClientRect();
      return r.left + r.width / 2;
    });
    const mx = mouseX.current;
    let moving = false;
    let nearest: string | null = null;
    let best = Infinity;
    els.forEach((el, i) => {
      if (!el) return;
      let target = base;
      if (mx !== null && zoom) {
        const d = Math.min(Math.abs(mx - centers[i]) / (base * REACH), 1);
        target = base * (1 + (MAGNIFY - 1) * Math.cos((d * Math.PI) / 2) ** 2);
      }
      if (mx !== null) {
        const d = Math.abs(mx - centers[i]);
        if (d < best) {
          best = d;
          nearest = el.dataset.key ?? null;
        }
      }
      const cur = sizes.current[i] ?? base;
      const next = Math.abs(target - cur) < 0.25 ? target : cur + (target - cur) * EASE;
      // Growing icons push each other along, so go on until none of them changes.
      if (next !== target || Math.abs(next - cur) > 0.05) moving = true;
      sizes.current[i] = next;
      el.style.setProperty("--s", `${next}px`);
    });
    setHover(best < base ? nearest : null);
    placeLabel();
    report();
    // With the mouse resting on the dock this stops too; the next move starts it again.
    if (moving) raf.current = requestAnimationFrame(frame);
    else if (mx === null) reportSlots();
  }

  /** Genie: where each window's icon is, once the dock is at rest. */
  function reportSlots() {
    const slots: [number, number[]][] = [];
    groupsRef.current.forEach((g, i) => {
      const el = items.current[i + 1];
      if (!el || !g.windows.length) return;
      const r = el.getBoundingClientRect();
      for (const w of g.windows) slots.push([w.hwnd, [r.left, r.top, r.width, r.height]]);
    });
    invoke("wdock_slots", { slots });
  }
  /** The name above the icon under the mouse follows the icon as it grows. */
  function placeLabel() {
    const label = labelRef.current;
    const el = label && items.current.find((x) => x?.dataset.key === label.dataset.for);
    if (!label || !el) return;
    const r = el.getBoundingClientRect();
    label.style.left = `${r.left + r.width / 2}px`;
    label.style.top = `${r.top - 8}px`;
  }
  const kick = () => {
    if (!raf.current) raf.current = requestAnimationFrame(frame);
  };

  // New icons, theme or size changes: settle sizes and re-report.
  useEffect(() => {
    items.current.length = groups.length + 1;
    sizes.current.length = groups.length + 1;
    kick();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [groups.length, base, zoom, theme?.glass, menu]);
  useEffect(() => report(true), [radius, theme?.glass]); // eslint-disable-line react-hooks/exhaustive-deps
  // New windows (even in an existing group): tell the genie where they'd land.
  useEffect(() => {
    if (mouseX.current !== null) kick();
    else if (!raf.current) reportSlots();
  }, [groups]); // eslint-disable-line react-hooks/exhaustive-deps
  // The label just mounted: put it over its icon before it paints.
  useLayoutEffect(() => {
    placeLabel();
    report();
  });

  function click(g: Group) {
    setMenu(null);
    setPreview(null);
    if (!g.windows.length) {
      if (!g.launch) return;
      if (theme?.bounce !== false) {
        setLaunching((s) => new Set(s).add(g.key));
        setTimeout(() => setLaunching((s) => new Set([...s].filter((k) => k !== g.key))), BOUNCE_MS);
      }
      launch(g.launch, g.match);
      return;
    }
    // Cycle through a group's windows when it's already in front.
    const i = g.windows.findIndex((w) => w.hwnd === active);
    const target = g.windows.length > 1 && i >= 0 ? g.windows[(i + 1) % g.windows.length] : g.windows[i >= 0 ? i : 0];
    invoke("wdock_activate", { hwnd: target.hwnd });
  }

  function togglePin(g: Group) {
    let next: Pin[];
    if (g.pinned) {
      next = pins.filter((p) => p.key !== g.key);
    } else {
      if (!g.launch || !g.iconKey) return;
      next = [...pins, { key: `pin:${g.match}`, title: appName(g), launch: g.launch, match: g.match, iconKey: g.iconKey }];
    }
    savePins(next);
    setPins(next);
    setMenu(null);
  }

  /** Back to the normal Windows taskbar (the one-click way out). */
  function backToWindows() {
    setMenu(null);
    if (opts) invoke("dock_set_options", { options: { ...opts, own: false, enabled: false } });
  }

  // Auto-hide: while sliding, keep the glass and the clickable area on the pill.
  const tucked = !!opts?.autohide && !shown && !menu;
  useEffect(() => {
    const end = performance.now() + SLIDE_MS;
    let id = 0;
    const step = () => {
      report();
      if (performance.now() < end) id = requestAnimationFrame(step);
    };
    id = requestAnimationFrame(step);
    return () => cancelAnimationFrame(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tucked]);
  // While it's out (or a menu is open), check where the mouse really is and
  // tuck it away once the mouse has left. Waiting for the page's own
  // mouse-leave left it stuck whenever the mouse touched the bottom edge
  // beside the dock and never went over it. Stops as soon as it's tucked.
  const watching = (!!opts?.autohide && shown) || !!menu || !!preview;
  useEffect(() => {
    if (!watching) return;
    let gone = 0;
    let left = 0; // how long the mouse has been off both the icons and the previews
    const inside = (el: HTMLElement | null, x: number, y: number, down = 6) => {
      if (!el) return false;
      const r = el.getBoundingClientRect();
      return x >= r.left - 6 && x <= r.right + 6 && y >= r.top - 6 && y <= r.bottom + down;
    };
    const id = setInterval(async () => {
      const c = await cursorAt();
      if (!c) return;
      const bottom = window.innerHeight;
      const onDock = inside(pillRef.current, c.x, c.y, bottom) || inside(previewRef.current, c.x, c.y, 60);
      left = onDock ? 0 : left + WATCH_MS;
      if (left >= PREVIEW_AWAY) setPreview(null);
      const over =
        onDock ||
        inside(menuRef.current, c.x, c.y, 16) ||
        (c.y >= bottom - 3 && c.y <= bottom + 1 && c.x >= 0 && c.x <= window.innerWidth); // still on the edge
      gone = over ? 0 : gone + WATCH_MS;
      if (over) return;
      mouseX.current = null; // the zoom settles even if the leave event was lost
      kick();
      if (menu) {
        if (gone >= MENU_AWAY) setMenu(null);
      } else if (gone >= HIDE_DELAY) setShown(false);
    }, WATCH_MS);
    return () => clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [watching, !!menu]);

  // Resting on an app's icon shows its windows, live.
  useEffect(() => {
    if (opts?.previews === false || menu || tucked) return setPreview(null);
    if (!hover) return;
    if (!groupsRef.current.find((g) => g.key === hover)?.windows.length) return setPreview(null);
    const t = setTimeout(
      () => {
        const r = items.current.find((el) => el?.dataset.key === hover)?.getBoundingClientRect();
        if (r) setPreview({ key: hover, x: r.left + r.width / 2 });
      },
      preview ? PREVIEW_NEXT : PREVIEW_DELAY,
    );
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hover, !!menu, tucked, opts?.previews]);
  const previewWins = (preview && groups.find((g) => g.key === preview.key)?.windows.slice(0, MAX_PREVIEWS)) || [];
  const previewIds = previewWins.map((w) => w.hwnd).join();
  // Windows draws each live picture straight into its slot.
  useLayoutEffect(() => {
    const slots = [...(previewRef.current?.querySelectorAll<HTMLElement>("[data-hwnd]") ?? [])].map((el) => {
      const r = el.getBoundingClientRect();
      return [Number(el.dataset.hwnd), [r.left, r.top, r.width, r.height]];
    });
    if (slots.length) invoke("wdock_preview_show", { slots });
    else invoke("wdock_preview_hide");
  }, [previewIds, preview?.x]);

  if (!opts) return null;
  const light = isLight(theme!.tint) && theme!.alpha >= 0.25;
  const style = {
    "--base": `${base}px`,
    "--pad": `${PAD}px`,
    "--bottom": `${BOTTOM}px`,
    "--radius": `${radius}px`,
    "--tint": theme!.glass ? "transparent" : rgba(theme!.tint, theme!.alpha), // the native glass carries the tint
  } as React.CSSProperties;
  const menuGroup = menu?.kind === "app" ? groups.find((g) => g.key === menu.key) : undefined;
  const hoverGroup = hover ? groups.find((g) => g.key === hover) : undefined;
  const labelText =
    menu || !hover || previewWins.length ? null : hover === "__start" ? "Start" : hoverGroup ? (hoverGroup.windows.length === 1 ? hoverGroup.windows[0].title : appName(hoverGroup)) : null;
  const firstRunning = groups.findIndex((g) => !g.pinned);
  const menuLeft = (x: number) => Math.min(Math.max(x, 130), window.innerWidth - 130);

  return (
    <div ref={rootRef} className={`dk-root${light ? " light" : ""}${theme!.dots ? "" : " no-dots"}${tucked ? " tucked" : ""}`} style={style}>
      {labelText && (
        <div ref={labelRef} className="dk-label" data-for={hover!}>
          {labelText}
        </div>
      )}

      {previewWins.length > 0 && (
        <div ref={previewRef} className="dk-previews" style={{ left: previewLeft(preview!.x, previewWins.length) }}>
          {previewWins.map((w) => (
            <div key={w.hwnd} className={`dk-pv${w.hwnd === active ? " on" : ""}`}>
              <button
                className="dk-pv-open"
                aria-label={w.title}
                onClick={() => {
                  setPreview(null);
                  invoke("wdock_activate", { hwnd: w.hwnd });
                }}
              >
                <span className="dk-pv-title">{w.title}</span>
                <span className="dk-pv-pic" data-hwnd={w.hwnd}>
                  {w.minimized ? "Minimized" : ""}
                </span>
              </button>
              <button className="dk-menu-x" aria-label={`Close ${w.title}`} title="Close window" onClick={() => invoke("wdock_close", { hwnd: w.hwnd })}>
                <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden>
                  <path d="M3 3l6 6M9 3l-6 6" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
                </svg>
              </button>
            </div>
          ))}
        </div>
      )}

      {menuGroup && menu?.kind === "app" && (
        <div ref={menuRef} className="dk-menu" role="menu" style={{ left: menuLeft(menu.x) }}>
          <div className="dk-menu-title">{appName(menuGroup)}</div>
          {menuGroup.windows.map((w) => (
            <div key={w.hwnd} className="dk-menu-row">
              <button
                className="dk-menu-item"
                role="menuitem"
                onClick={() => {
                  setMenu(null);
                  invoke("wdock_activate", { hwnd: w.hwnd });
                }}
              >
                {w.title}
              </button>
              <button className="dk-menu-x" aria-label={`Close ${w.title}`} title="Close window" onClick={() => invoke("wdock_close", { hwnd: w.hwnd })}>
                <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden>
                  <path d="M3 3l6 6M9 3l-6 6" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
                </svg>
              </button>
            </div>
          ))}
          {menuGroup.windows.length > 0 && <div className="dk-menu-sep" />}
          {menuGroup.launch && (
            <button
              className="dk-menu-item"
              role="menuitem"
              onClick={() => {
                setMenu(null);
                launch(menuGroup.launch!, menuGroup.match);
              }}
            >
              {menuGroup.windows.length && menuGroup.match !== "wisp.exe" ? "New window" : "Open"}
            </button>
          )}
          {(menuGroup.pinned || menuGroup.launch) && (
            <button className="dk-menu-item" role="menuitem" onClick={() => togglePin(menuGroup)}>
              {menuGroup.pinned ? "Remove from dock" : "Keep in dock"}
            </button>
          )}
          {menuGroup.windows.length > 0 && (
            <button
              className="dk-menu-item"
              role="menuitem"
              onClick={() => {
                setMenu(null);
                menuGroup.windows.forEach((w) => invoke("wdock_close", { hwnd: w.hwnd }));
              }}
            >
              {menuGroup.windows.length > 1 ? "Close all windows" : "Close window"}
            </button>
          )}
        </div>
      )}

      {menu?.kind === "dock" && (
        <div ref={menuRef} className="dk-menu" role="menu" style={{ left: menuLeft(menu.x) }}>
          <button className="dk-menu-item" role="menuitem" onClick={backToWindows}>
            Use the Windows taskbar
          </button>
          <button
            className="dk-menu-item"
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

      {tucked && <div ref={edgeRef} className="dk-edge" onPointerEnter={() => setShown(true)} aria-hidden />}
      <div
        ref={pillRef}
        className="dk-pill"
        role="toolbar"
        aria-label="Wisp dock"
        onPointerMove={(e) => {
          if (tucked) return;
          mouseX.current = e.clientX;
          kick();
        }}
        onPointerLeave={() => {
          mouseX.current = null;
          kick();
        }}
        onTransitionEnd={(e) => e.target === e.currentTarget && report(true)}
        onContextMenu={(e) => {
          if ((e.target as HTMLElement).closest(".dk-item")) return;
          setMenu(menu?.kind === "dock" ? null : { kind: "dock", x: e.clientX });
        }}
      >
        <div ref={bgRef} className="dk-bg" />
        <button
          ref={(el) => {
            items.current[0] = el;
          }}
          data-key="__start"
          className="dk-item dk-start"
          aria-label="Start"
          onClick={() => {
            setMenu(null);
            invoke("wdock_start");
          }}
        >
          <span className="dk-tile">
            <svg viewBox="0 0 24 24" aria-hidden>
              <rect x="4" y="4" width="7.4" height="7.4" rx="1.6" />
              <rect x="12.6" y="4" width="7.4" height="7.4" rx="1.6" />
              <rect x="4" y="12.6" width="7.4" height="7.4" rx="1.6" />
              <rect x="12.6" y="12.6" width="7.4" height="7.4" rx="1.6" />
            </svg>
          </span>
        </button>
        {groups.map((g, i) => {
          const isActive = g.windows.some((w) => w.hwnd === active);
          const icon = g.iconKey ? icons[`big:${g.iconKey}`] : undefined;
          return (
            <div key={g.key} className="dk-slot">
              {i === firstRunning && i > 0 && <span className="dk-sep" aria-hidden />}
              <button
                ref={(el) => {
                  items.current[i + 1] = el;
                }}
                data-key={g.key}
                className={`dk-item${g.windows.length ? " running" : ""}${isActive ? " active" : ""}${launching.has(g.key) ? " launching" : ""}`}
                aria-label={appName(g)}
                onClick={() => click(g)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  const r = e.currentTarget.getBoundingClientRect();
                  setMenu(menu?.kind === "app" && menu.key === g.key ? null : { kind: "app", key: g.key, x: r.left + r.width / 2 });
                }}
              >
                {icon ? <img src={icon} alt="" draggable={false} /> : <span className="dk-fallback">{appName(g).slice(0, 1)}</span>}
                <span className="dk-dot" aria-hidden />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}
