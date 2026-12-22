import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { COLLAPSED, cursorAt, EXPANDED, reducedMotion, setRegion, takeFocus } from "./notch";
import { format, remainingOf, useTimer, type Timer } from "./timer";
import { BatteryIcon, Clip, Cup, Grid, Home as HomeIcon, Note, Picture, Pipette, Sliders, Speaker, SpeakerOff, Sun, Tray } from "./icons";
import { useNotchTheme } from "./useNotchTheme";
import WallsTab from "./WallsTab";
import { useArtColor } from "./useArtColor";
import { autoCheck, checkUpdate } from "./updates";
import { useClock } from "./useClock";
import Home from "./Home";
import ControlsTab from "./ControlsTab";
import WidgetsTab from "./WidgetsTab";
import ClipboardTab from "./ClipboardTab";
import NotesTab from "./NotesTab";
import ShelfTab from "./ShelfTab";
import ToolsTab, { type Picked, type Snip } from "./ToolsTab";
import { useMedia, useShelf, type Media } from "./useLive";
import "./App.css";

const CLOSE_DELAY = 200; // ms grace before collapsing, so brushing the edge doesn't flicker
const DRAG_LEAVE_DELAY = 500; // a file drag that leaves gets longer to come back
const TOAST_MS = 2500;
const HUD_MS = 1600;
const HOT_CLOSE_DELAY = 1200; // opened from the top edge but never entered
interface InUse {
  mic: string[];
  camera: string[];
}
interface Hud {
  kind: "volume" | "brightness";
  value: number;
  muted: boolean;
}

interface Power {
  hasBattery: boolean;
  battery: number;
  charging: boolean;
}

/** Battery level and charger state. Rust sends "power-status" on every change;
 *  it's also read again with the clock (each minute), so it can never stay
 *  wrong if Windows skips an event. */
function usePower(now: Date) {
  const [power, setPower] = useState<Power | null>(null);
  const load = () => invoke<Power>("power_status").then(setPower).catch(() => {});
  useEffect(() => {
    const un = listen("power-status", load);
    return () => {
      un.then((f) => f());
    };
  }, []);
  useEffect(() => {
    load();
  }, [now]);
  return power;
}

type Tab = "home" | "controls" | "widgets" | "walls" | "clipboard" | "notes" | "shelf" | "tools";
const TABS: { id: Tab; name: string; label: string; Icon: typeof HomeIcon }[] = [
  { id: "home", name: "Home", label: "Home: music, timer, coffee", Icon: HomeIcon },
  { id: "controls", name: "System", label: "System: tray, Wi-Fi, Bluetooth, sound", Icon: Sliders },
  { id: "widgets", name: "Widgets", label: "Widgets: date, weather, system monitor", Icon: Grid },
  { id: "walls", name: "Walls", label: "Wallpapers", Icon: Picture },
  { id: "clipboard", name: "Clips", label: "Clipboard history", Icon: Clip },
  { id: "notes", name: "Notes", label: "Notes", Icon: Note },
  { id: "shelf", name: "Shelf", label: "Shelf: files to drag elsewhere", Icon: Tray },
  { id: "tools", name: "Tools", label: "Color picker and snip", Icon: Pipette },
];

const MAX_COLORS = 12;
const loadColors = (): Picked[] => {
  try {
    return JSON.parse(localStorage.getItem("wisp.colors") ?? "[]");
  } catch {
    return [];
  }
};

/** True while the user is typing in the notch: don't collapse under them. */
const typing = () => document.hasFocus() && !!document.activeElement?.matches("input, textarea");

export default function App() {
  const [open, setOpen] = useState(false);
  const [visible, setVisible] = useState(true);
  const [coffee, setCoffee] = useState(false);
  const [tab, setTab] = useState<Tab>("home");
  const openRef = useRef(false);
  const hovering = useRef(false);
  const draggingOut = useRef(false); // a shelf file is being dragged out
  const draggingIn = useRef(false); // files are being dragged over the notch
  const [colors, setColors] = useState<Picked[]>(loadColors);
  const [snip, setSnip] = useState<Snip | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [voice, setVoice] = useState<string | null>(null); // "Listening…" while the voice key is held
  const toastTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const closeTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const timer = useTimer(visible);
  const media = useMedia();
  const shelf = useShelf();
  const now = useClock();
  const power = usePower(now);
  const [inUse, setInUse] = useState<InUse>({ mic: [], camera: [] }); // apps using the mic / camera now
  const [away, setAway] = useState(false); // stepped aside for a maximized / fullscreen window
  const look = useNotchTheme();
  // Lively notch (Settings -> Notch): HUD, activities, glow, greeting.
  const [lively, setLively] = useState(false);
  const [hud, setHud] = useState<Hud | null>(null);
  const [sweep, setSweep] = useState(false);
  const hudTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const wasCharging = useRef<boolean | null>(null);
  const glow = useArtColor(lively && media?.playing ? media.art : null);
  useEffect(() => {
    invoke<boolean>("lively_get").then(setLively).catch(() => {});
    const un = listen<boolean>("lively-changed", (e) => setLively(e.payload));
    return () => {
      un.then((f) => f());
    };
  }, []);
  useEffect(() => {
    invoke<InUse>("privacy_get").then(setInUse).catch(() => {});
    const un = listen<InUse>("privacy", (e) => setInUse(e.payload));
    return () => {
      un.then((f) => f());
    };
  }, []);
  // Only if turned on in Settings: look for a new version once a day.
  useEffect(() => {
    const look = () =>
      autoCheck() &&
      checkUpdate()
        .then((u) => u && setToast(`Wisp ${u.version} is out`))
        .catch(() => {});
    const first = setTimeout(look, 60_000);
    const daily = setInterval(look, 86_400_000);
    return () => {
      clearTimeout(first);
      clearInterval(daily);
    };
  }, []);
  // Charger plugged in: "Charging 78%" and a green sweep across the island.
  useEffect(() => {
    if (!power?.hasBattery) return;
    const was = wasCharging.current;
    wasCharging.current = power.charging;
    if (lively && was === false && power.charging) {
      setToast(`Charging ${power.battery}%`);
      clearTimeout(toastTimer.current);
      toastTimer.current = setTimeout(() => setToast(null), TOAST_MS);
      setSweep(true);
      setTimeout(() => setSweep(false), 1300);
    }
  }, [power?.charging, power?.hasBattery, power?.battery, lively]);

  // Glass themes: the native glass behind the notch morphs with it.
  useEffect(() => {
    if (look.glass) invoke("notch_glass", { open }).catch(() => {});
  }, [open, look.glass]);

  useEffect(() => {
    const un = listen<boolean>("notch-visible", (e) => setVisible(e.payload));
    invoke<boolean>("notch_away").then(setAway).catch(() => {});
    const unAway = listen<boolean>("notch-away", (e) => setAway(e.payload));
    // The collapsed island lets clicks through; touching the top edge opens it.
    // If the mouse never comes down into the panel, it closes again.
    const unHot = listen("notch-hot", () => {
      expand().then(() => {
        hovering.current = false;
        collapse(HOT_CLOSE_DELAY);
      });
    });
    const noMenu = (e: MouseEvent) => e.preventDefault();
    const onBlur = () => {
      if (!hovering.current) collapse(0);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") collapse(0);
    };
    // Files dragged over the pill: open the shelf; dropped: park them.
    const unDrop = getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload;
      if (p.type === "enter" || p.type === "over") {
        // Stay open for the whole drag, even when the pointer leaves the pill.
        draggingIn.current = true;
        clearTimeout(closeTimer.current);
        if (p.type === "enter") {
          setTab("shelf");
          expand();
        }
      } else if (p.type === "drop") {
        draggingIn.current = false;
        hovering.current = true;
        invoke("shelf_add", { paths: p.paths }).catch(() => {});
      } else if (p.type === "leave") {
        draggingIn.current = false;
        hovering.current = false;
        collapse(DRAG_LEAVE_DELAY);
      }
    });
    const flash = (text: string) => {
      clearTimeout(toastTimer.current);
      setToast(text);
      toastTimer.current = setTimeout(() => setToast(null), TOAST_MS);
    };
    const unPick = listen<Picked>("color-picked", (e) => {
      setColors((cs) => {
        const next = [e.payload, ...cs.filter((c) => c.hex !== e.payload.hex)].slice(0, MAX_COLORS);
        localStorage.setItem("wisp.colors", JSON.stringify(next));
        return next;
      });
      flash(`Copied ${e.payload.hex}`);
    });
    // Commands from the launcher ("timer 10m", "coffee on").
    const unCmd = listen<{ type: string; minutes?: number; on?: boolean; text?: string; kind?: string; value?: number; muted?: boolean }>("notch-command", (e) => {
      const c = e.payload;
      if (c.type === "timer" && c.minutes) {
        timer.pick(c.minutes);
        timer.start(c.minutes);
        flash(`Timer ${c.minutes >= 1 ? Math.round(c.minutes) + " min" : Math.round(c.minutes * 60) + " s"}`);
      } else if (c.type === "coffee" && typeof c.on === "boolean") {
        const on = c.on;
        invoke("set_coffee", { on }).then(() => setCoffee(on));
        flash(on ? "Coffee on" : "Coffee off");
      } else if (c.type === "toast" && c.text) {
        flash(c.text); // launcher plugin output
      } else if (c.type === "hud" && (c.kind === "volume" || c.kind === "brightness") && typeof c.value === "number") {
        // Lively notch: volume / brightness keys show a bar in the island.
        clearTimeout(hudTimer.current);
        setHud({ kind: c.kind, value: c.value, muted: !!c.muted });
        hudTimer.current = setTimeout(() => setHud(null), HUD_MS);
      } else if (c.type === "greet") {
        const h = new Date().getHours();
        flash(h < 5 ? "Up late?" : h < 12 ? "Good morning" : h < 17 ? "Good afternoon" : h < 22 ? "Good evening" : "Good night");
      } else if (c.type === "activity" && c.text) {
        flash(c.text); // e.g. headphones connected: their name
      }
    });
    // Push-to-talk (Rust): listening states, then what it did.
    const unVoice = listen<{ state: string; text: string | null }>("voice", (e) => {
      const { state, text } = e.payload;
      if (state === "loading") setVoice("Getting ready…");
      else if (state === "listening") setVoice(text || "Listening…");
      else {
        setVoice(null);
        if (text) flash(text);
      }
    });
    const unSnip = listen<Snip>("snip-saved", (e) => {
      setSnip(e.payload);
      flash("Snip copied");
    });
    window.addEventListener("contextmenu", noMenu);
    window.addEventListener("blur", onBlur);
    window.addEventListener("keydown", onKey);
    return () => {
      unHot.then((f) => f());
      unAway.then((f) => f());
      un.then((f) => f());
      unDrop.then((f) => f());
      unPick.then((f) => f());
      unSnip.then((f) => f());
      unCmd.then((f) => f());
      unVoice.then((f) => f());
      window.removeEventListener("contextmenu", noMenu);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("keydown", onKey);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // While open, check where the mouse really is: the page can miss it leaving,
  // which left the notch stuck open. Runs only while it's open.
  useEffect(() => {
    if (!open) return;
    let gone = 0;
    const id = setInterval(async () => {
      const c = await cursorAt();
      if (!c) return;
      const over = c.x >= 0 && c.x <= EXPANDED.w && c.y >= -1 && c.y <= EXPANDED.h;
      gone = over || typing() || draggingIn.current || draggingOut.current ? 0 : gone + 1;
      if (gone >= 3) {
        hovering.current = false;
        collapse(0);
      }
    }, 300);
    return () => clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  async function expand() {
    hovering.current = true;
    clearTimeout(closeTimer.current);
    if (openRef.current) return;
    openRef.current = true;
    await setRegion(EXPANDED); // grow the hit area first, then animate
    if (openRef.current) setOpen(true);
    timer.acknowledge();
  }

  function collapse(delay: number) {
    clearTimeout(closeTimer.current);
    closeTimer.current = setTimeout(() => {
      if (!openRef.current || draggingOut.current || draggingIn.current) return;
      openRef.current = false;
      setOpen(false);
      (document.activeElement as HTMLElement | null)?.blur();
      takeFocus(false);
      if (reducedMotion()) setRegion(COLLAPSED); // no transition, so no transitionend
    }, delay);
  }

  function onLeave() {
    hovering.current = false;
    if (!typing()) collapse(CLOSE_DELAY);
  }

  function onTransitionEnd(e: React.TransitionEvent) {
    if (e.target === e.currentTarget && e.propertyName === "clip-path" && !openRef.current) {
      setRegion(COLLAPSED); // shrink the hit area once the shape has closed
    }
  }

  /** Native drag of shelf files; the notch holds still until it ends. */
  function dragOut(paths: string[]) {
    draggingOut.current = true;
    invoke("shelf_drag", { paths })
      .catch(() => {})
      .finally(() => {
        draggingOut.current = false;
        if (!hovering.current) collapse(CLOSE_DELAY);
      });
  }

  /** Close the notch, then let Rust freeze the screen for the picker / snip. */
  function startTool(mode: "pick" | "snip") {
    hovering.current = false;
    collapse(0);
    invoke("tool_start", { mode }).catch(() => {});
  }

  async function toggleCoffee() {
    const next = !coffee;
    await invoke("set_coffee", { on: next });
    setCoffee(next);
  }

  return (
    <div
      className={`notch${open ? " open" : away ? " away" : ""}${look.light ? " light" : ""}${look.glass ? " glass" : ""}${lively ? " lively" : ""}`}
      style={{ background: look.bg }}
      onMouseEnter={expand}
      onMouseLeave={onLeave}
      onMouseMove={() => {
        // Recovers a missed mouseenter (e.g. after the picker/snip overlay
        // covered the notch, the page never saw the pointer leave).
        if (!hovering.current) expand();
      }}
      onTransitionEnd={onTransitionEnd}
    >
      <div className="strip">
        <nav className="tabs" aria-label="Notch sections" inert={!open}>
          {TABS.map(({ id, name, label, Icon }) => (
            <button
              key={id}
              className={`tab-btn${tab === id ? " on" : ""}`}
              aria-label={label}
              aria-current={tab === id ? "page" : undefined}
              title={label}
              onClick={() => setTab(id)}
            >
              <Icon size={14} />
              <span>{name}</span>
            </button>
          ))}
        </nav>
        <Status
          timer={timer}
          coffee={coffee}
          media={media}
          shelfCount={shelf.length}
          toast={toast}
          voice={voice}
          power={power}
          now={now}
          hud={hud}
          glow={glow}
          sweep={sweep}
          inUse={inUse}
        />
        <span />
      </div>
      <div className="body" aria-hidden={!open} inert={!open}>
        {tab === "home" && <Home timer={timer} coffee={coffee} toggleCoffee={toggleCoffee} media={media} active={open} />}
        {tab === "controls" && <ControlsTab active={open} />}
        {tab === "widgets" && <WidgetsTab active={open} />}
        {tab === "walls" && <WallsTab active={open} />}
        {tab === "clipboard" && <ClipboardTab active={open} />}
        {tab === "notes" && <NotesTab active={open} />}
        {tab === "shelf" && <ShelfTab items={shelf} dragOut={dragOut} />}
        {tab === "tools" && <ToolsTab colors={colors} snip={snip} start={startTool} />}
      </div>
    </div>
  );
}

/** Center of the strip: the part that stays visible in the collapsed pill. */
function Status({
  timer,
  coffee,
  media,
  shelfCount,
  toast,
  voice,
  power,
  now,
  hud,
  glow,
  sweep,
  inUse,
}: {
  inUse: InUse;
  hud: Hud | null;
  glow: string | null;
  sweep: boolean;
  timer: Timer;
  coffee: boolean;
  media: Media | null;
  shelfCount: number;
  toast: string | null;
  voice: string | null;
  power: Power | null;
  now: Date;
}) {
  const { s } = timer;
  let right = "";
  if (s.status === "running" || s.status === "paused") right = format(remainingOf(s));
  if (s.status === "done") right = "Time's up";
  if (toast) right = toast;
  if (voice) right = voice;
  const time = now.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit", hour12: true }); // "11:17 PM"
  // Music playing and nothing else to say: the pill shows the track instead of the battery.
  const music = !!media?.playing && !right;
  const showBattery = power?.hasBattery && !toast && !voice && !music; // a toast borrows the battery's spot for a moment
  if (hud) {
    const v = hud.kind === "volume" && hud.muted ? 0 : hud.value;
    return (
      <div className={`status hud${glow ? " glow" : ""}`} style={glow ? ({ "--glow": glow } as React.CSSProperties) : undefined}>
        <span className="hud-icon" aria-hidden>
          {hud.kind === "brightness" ? <Sun size={14} /> : v === 0 ? <SpeakerOff size={14} /> : <Speaker size={14} />}
        </span>
        <span className="hud-bar" role="meter" aria-valuenow={v} aria-label={hud.kind === "volume" ? "Volume" : "Brightness"}>
          <i style={{ width: `${v}%` }} />
        </span>
        <span className="hud-value">{v}</span>
      </div>
    );
  }
  return (
    <div className={`status${glow ? " glow" : ""}${sweep ? " sweep" : ""}`} style={glow ? ({ "--glow": glow } as React.CSSProperties) : undefined}>
      <span className="pill-clock">{time}</span>
      {(inUse.camera.length > 0 || inUse.mic.length > 0) && (
        <span className="in-use">
          {inUse.camera.length > 0 && <i className="cam" role="img" aria-label={`Camera in use by ${inUse.camera.join(", ")}`} />}
          {inUse.mic.length > 0 && <i className="mic" role="img" aria-label={`Microphone in use by ${inUse.mic.join(", ")}`} />}
        </span>
      )}
      <span className="status-left">
        {media?.playing && media.art && <img className="pill-art" src={media.art} alt="" draggable={false} onError={(e) => (e.currentTarget.style.display = "none")} />}
        {music && <span className="pill-track">{media!.title}</span>}
        {coffee && (
          <span className="coffee-dot" aria-label="Coffee on">
            <Cup size={14} />
          </span>
        )}
        {shelfCount > 0 && (
          <span className="pill-shelf" aria-label={`${shelfCount} files on shelf`}>
            <Tray size={13} />
            {shelfCount}
          </span>
        )}
      </span>
      <span className="pill-right">
        <span className={`strip-time${s.status === "paused" ? " paused" : ""}${s.status === "done" ? " done" : ""}`}>
          {voice ? (
            <span className="mic-dot" aria-hidden />
          ) : (
            s.pomodoro && s.status !== "idle" && s.status !== "done" && <span className={`phase ${s.phase}`} aria-hidden />
          )}
          {right && <span className="strip-text">{right}</span>}
        </span>
        {media?.playing && (
          <span className="pill-eq" aria-label={`Playing ${media.title}`}>
            <i />
            <i />
            <i />
          </span>
        )}
        {showBattery && (
          <span
            className={`pill-battery${power.charging ? " charging" : power.battery <= 20 ? " low" : ""}`}
            aria-label={`Battery ${power.battery}%${power.charging ? ", charging" : ""}`}
          >
            <BatteryIcon level={power.battery} charging={power.charging} />
            {power.battery}%
          </span>
        )}
      </span>
    </div>
  );
}
