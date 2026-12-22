import { useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Folder, Plus } from "../icons";
import AboutCard from "./About";
import SnippetsCard from "./Snippets";
import "./settings.css";

interface Options {
  enabled: boolean;
  file: string | null;
  fps: number;
  pauseOnBattery: boolean;
  pauseOnMaximized: boolean;
}
interface LibFile {
  name: string;
  path: string;
  gif: boolean;
  size: number;
}
interface WallState {
  options: Options;
  files: LibFile[];
  folder: string;
  running: boolean;
  pausedBecause: string | null;
}

const FPS: [number, string][] = [
  [15, "15 fps"],
  [20, "20 fps (default)"],
  [24, "24 fps"],
  [30, "30 fps"],
  [0, "Video's own rate (uses more GPU)"],
];

const mb = (n: number) => `${(n / 1024 / 1024).toFixed(n > 100 * 1024 * 1024 ? 0 : 1)} MB`;

/** Wisp settings: its own window, created when opened and gone when closed. */
interface DockTheme {
  preset: string;
  glass: boolean;
  tint: string;
  alpha: number;
  radius: number;
  icon: number;
  dots: boolean;
  search: boolean;
  tray: boolean;
  trayDock: boolean;
  sections: boolean;
  bounce: boolean;
  /** Extra blur on the Wisp dock's glass, 0..1. */
  blur: number;
}
interface DockOptions {
  /** Restyled Windows taskbar. */
  enabled: boolean;
  /** Wisp's own dock (the Windows taskbar is hidden). */
  own: boolean;
  /** Hide automatically (all three modes). */
  autohide: boolean;
  /** Wisp dock: genie minimize. */
  genie: boolean;
  /** Wisp dock: live window previews. */
  previews: boolean;
  zoom: boolean;
  theme: DockTheme;
}

/** Looks only: colour, glass and strength. Size, corners and toggles stay as set. */
const DOCK_PRESETS: { id: string; name: string; look: Pick<DockTheme, "glass" | "tint" | "alpha"> }[] = [
  { id: "dark", name: "Dark glass", look: { glass: true, tint: "#1c1c1e", alpha: 0.45 } },
  { id: "light", name: "Light glass", look: { glass: true, tint: "#f5f5f7", alpha: 0.35 } },
  { id: "clear", name: "Clear glass", look: { glass: true, tint: "#ffffff", alpha: 0.08 } },
  { id: "violet", name: "Violet glass", look: { glass: true, tint: "#5b3fd6", alpha: 0.4 } },
  { id: "midnight", name: "Midnight", look: { glass: false, tint: "#0b0b0f", alpha: 0.92 } },
];
const DOCK_SAVE_MS = 200;

/** "#rrggbb" + alpha -> rgba() for the little previews. */
function rgba(hex: string, a: number) {
  const n = parseInt(hex.replace("#", ""), 16) || 0;
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
}

/** A tiny dock over a wallpaper-like gradient, in the given look. */
function DockSwatch({ look }: { look: Pick<DockTheme, "glass" | "tint" | "alpha"> }) {
  const n = parseInt(look.tint.replace("#", ""), 16) || 0;
  const light = 0.2126 * ((n >> 16) & 255) + 0.7152 * ((n >> 8) & 255) + 0.0722 * (n & 255) > 150 && look.alpha >= 0.25;
  return (
    <span className="st-swatch" aria-hidden="true">
      <span
        className={`st-swatch-pill${light ? " light" : ""}`}
        style={{
          // Acrylic adds its own frost, so glass previews a bit stronger than the raw tint.
          background: rgba(look.tint, look.glass ? Math.min(1, look.alpha * 0.8 + 0.15) : look.alpha),
          backdropFilter: look.glass ? "blur(8px) saturate(1.5)" : "none",
        }}
      >
        <i />
        <i />
        <i />
        <i />
      </span>
    </span>
  );
}
interface DockState extends DockOptions {
  /** The add-on is loaded in Explorer right now. */
  loaded: boolean;
}

interface StartupState {
  enabled: boolean;
  current: boolean;
  devBuild: boolean;
  path: string;
}

interface VoiceOptions {
  enabled: boolean;
  hotkey: string;
  language: string; // "" = Windows speech language
}
interface VoiceState extends VoiceOptions {
  ok: boolean;
  systemLanguage: string;
  languages: [string, string][];
}

export default function Settings() {
  const [wall, setWall] = useState<WallState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [hotkey, setHotkey] = useState("");
  const [hotkeyInput, setHotkeyInput] = useState("");
  const [hotkeyMsg, setHotkeyMsg] = useState<string | null>(null);
  const [dock, setDock] = useState<DockState | null>(null);
  const [wallLook, setWallLook] = useState<{ glass: boolean; tint: string; alpha: number } | null>(null);
  const [dockBusy, setDockBusy] = useState(false);
  const [dockMsg, setDockMsg] = useState<string | null>(null);
  const [restartAsk, setRestartAsk] = useState(false);
  const dockSave = useRef<ReturnType<typeof setTimeout>>(undefined);
  const [startup, setStartup] = useState<StartupState | null>(null);
  const [startupMsg, setStartupMsg] = useState<string | null>(null);
  const [voice, setVoice] = useState<VoiceState | null>(null);
  const [voiceKey, setVoiceKey] = useState("");
  const [voiceMsg, setVoiceMsg] = useState<string | null>(null);

  const refresh = () => invoke<WallState>("wall_state").then(setWall).catch(() => {});

  useEffect(() => {
    refresh();
    invoke<{ label: string; ok: boolean }>("launcher_hotkey").then((h) => {
      setHotkey(h.label);
      if (!h.ok) setHotkeyMsg(`${h.label} is used by another app. Pick another one.`);
    });
    invoke<DockState>("dock_options").then(setDock);
    invoke<{ tint: number; alpha: number }>("theme_wallpaper_look").then((l) =>
      setWallLook({ glass: true, tint: `#${l.tint.toString(16).padStart(6, "0")}`, alpha: l.alpha }),
    );
    invoke<StartupState>("startup_state").then(setStartup);
    invoke<VoiceState>("voice_options").then((v) => {
      setVoice(v);
      if (!v.ok) setVoiceMsg(`${v.hotkey} is used by another app. Pick another one.`);
    });
    const un = listen("wall-status", refresh);
    return () => {
      un.then((f) => f());
    };
  }, []);

  async function update(patch: Partial<Options>) {
    if (!wall) return;
    const next = { ...wall.options, ...patch };
    setError(null);
    setBusy(true);
    try {
      await invoke("wall_set_options", { options: next });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      refresh();
    }
  }

  async function updateDock(patch: Partial<DockOptions>) {
    if (!dock) return;
    clearTimeout(dockSave.current);
    const next = { enabled: dock.enabled, own: dock.own, autohide: dock.autohide, genie: dock.genie, previews: dock.previews, zoom: dock.zoom, theme: dock.theme, ...patch };
    setDockBusy(true);
    setDockMsg(null);
    try {
      await invoke("dock_set_options", { options: next });
    } catch (e) {
      setDockMsg(String(e));
    } finally {
      setDockBusy(false);
      invoke<DockState>("dock_options").then(setDock);
    }
  }

  /** Theme edits show on the taskbar right away; saving waits for a short pause (sliders). */
  function setTheme(patch: Partial<DockTheme>, preset = "custom") {
    if (!dock) return;
    // Strength and blur sliders keep "Match wallpaper"; only a colour leaves it.
    if (preset === "custom" && dock.theme.preset === "wallpaper" && !("tint" in patch)) {
      if (patch.glass === false) patch = { ...patch, tint: wallLook?.tint ?? dock.theme.tint }; // it's always glass
      else preset = "wallpaper";
    }
    const next = { ...dock, theme: { ...dock.theme, ...patch, preset } };
    setDock(next);
    clearTimeout(dockSave.current);
    dockSave.current = setTimeout(() => {
      invoke("dock_set_options", { options: { enabled: next.enabled, own: next.own, autohide: next.autohide, genie: next.genie, previews: next.previews, zoom: next.zoom, theme: next.theme } }).catch((e) =>
        setDockMsg(String(e)),
      );
    }, DOCK_SAVE_MS);
  }

  async function restartExplorer() {
    if (!restartAsk) return setRestartAsk(true);
    setRestartAsk(false);
    setDockMsg(null);
    try {
      await invoke("dock_restart_explorer");
      setDockMsg("Explorer restarted.");
    } catch (e) {
      setDockMsg(String(e));
    }
  }

  async function toggleStartup() {
    if (!startup) return;
    setStartupMsg(null);
    try {
      setStartup(await invoke<StartupState>("startup_set", { on: !(startup.enabled && startup.current) }));
    } catch (e) {
      setStartupMsg(String(e));
    }
  }

  async function updateVoice(patch: Partial<VoiceOptions>) {
    if (!voice) return;
    setVoiceMsg(null);
    try {
      const next = await invoke<VoiceOptions>("voice_set_options", {
        options: { enabled: voice.enabled, hotkey: voice.hotkey, language: voice.language, ...patch },
      });
      setVoice({ ...voice, ...next, ok: true });
      if (patch.hotkey) {
        setVoiceKey("");
        setVoiceMsg(`Saved. Hold ${next.hotkey} to talk.`);
      }
    } catch (e) {
      setVoiceMsg(String(e));
    }
  }

  async function setKey() {
    setHotkeyMsg(null);
    try {
      const label = await invoke<string>("launcher_set_hotkey", { combo: hotkeyInput });
      setHotkey(label);
      setHotkeyInput("");
      setHotkeyMsg(`Saved. ${label} opens the launcher.`);
    } catch (e) {
      setHotkeyMsg(String(e));
    }
  }

  if (!wall) return <main className="st" />;
  const o = wall.options;
  const status = !o.enabled
    ? "Off: your normal wallpaper is showing."
    : wall.pausedBecause
      ? `Paused: ${wall.pausedBecause}.`
      : "Playing behind your desktop icons.";

  return (
    <main className="st">
      <h1>Wisp settings</h1>

      {startup && (
        <section className="st-card" aria-labelledby="startup-h">
          <div className="st-row">
            <div>
              <h2 id="startup-h">Start with Windows</h2>
              <p className="st-muted">
                {startup.enabled && startup.current
                  ? "On: Wisp starts when you sign in."
                  : startup.enabled
                    ? "On, but for another copy of Wisp. Turn it on here to use this one."
                    : "Off. Start Wisp from the Start menu when you want it."}
              </p>
            </div>
            <button
              className={`switch${startup.enabled && startup.current ? " on" : ""}`}
              role="switch"
              aria-checked={startup.enabled && startup.current}
              aria-label="Start with Windows"
              onClick={toggleStartup}
            >
              <span />
            </button>
          </div>
          {startup.devBuild && (
            <p className="st-hint">This is a development build. Install Wisp first so startup points at the installed copy.</p>
          )}
          {startup.enabled && !startup.current && <p className="st-muted small">Now starts: {startup.path}</p>}
          {startupMsg && <p className="st-error">{startupMsg}</p>}
          <p className="st-muted small">You can also switch it off in Task Manager → Startup apps. Uninstalling Wisp removes it.</p>
        </section>
      )}

      <section className="st-card" aria-labelledby="wall-h">
        <div className="st-row">
          <div>
            <h2 id="wall-h">Live wallpaper</h2>
            <p className="st-muted">{status}</p>
          </div>
          <button
            className={`switch${o.enabled ? " on" : ""}`}
            role="switch"
            aria-checked={o.enabled}
            aria-label="Live wallpaper"
            disabled={busy || (!o.enabled && !o.file)}
            onClick={() => update({ enabled: !o.enabled })}
          >
            <span />
          </button>
        </div>
        {!o.file && <p className="st-hint">Pick a video or GIF below, then turn it on.</p>}
        {error && <p className="st-error">{error}</p>}

        <div className="st-lib-head">
          <span className="st-label">Library</span>
          <div className="st-actions">
            <button className="st-btn" onClick={() => invoke("wall_add").then(refresh)}>
              <Plus size={14} /> Add video or GIF…
            </button>
            <button className="st-btn ghost" onClick={() => invoke("wall_open_folder")} title={wall.folder}>
              <Folder size={14} /> Open folder
            </button>
          </div>
        </div>
        {wall.files.length === 0 ? (
          <p className="st-empty">
            No wallpapers yet. Add an MP4, WebM or GIF. Short loops at 1080p or lower are lightest on the laptop.
          </p>
        ) : (
          <ul className="st-grid">
            {wall.files.map((f) => {
              const on = o.file === f.name;
              return (
                <li key={f.name}>
                  <button className={`st-tile${on ? " on" : ""}`} aria-pressed={on} onClick={() => update({ file: f.name })}>
                    {f.gif ? (
                      <img src={convertFileSrc(f.path)} alt="" loading="lazy" />
                    ) : (
                      <video src={`${convertFileSrc(f.path)}#t=0.5`} muted preload="metadata" />
                    )}
                    <span className="st-tile-name">{f.name}</span>
                    <span className="st-tile-size">{mb(f.size)}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}

        <label className="st-field">
          <span>Frame rate</span>
          <select value={o.fps} onChange={(e) => update({ fps: Number(e.target.value) })}>
            {FPS.map(([v, l]) => (
              <option key={v} value={v}>
                {l}
              </option>
            ))}
          </select>
        </label>
        <label className="st-check">
          <input type="checkbox" checked={o.pauseOnMaximized} onChange={(e) => update({ pauseOnMaximized: e.target.checked })} />
          Pause when a window is maximized or fullscreen (games too)
        </label>
        <label className="st-check">
          <input type="checkbox" checked={o.pauseOnBattery} onChange={(e) => update({ pauseOnBattery: e.target.checked })} />
          Pause on battery
        </label>
        <p className="st-muted small">Always pauses when the PC is locked or the display is off.</p>
      </section>

      <NotchThemeCard wallLook={wallLook} />

      {dock && (
        <section className="st-card" aria-labelledby="dock-h">
          <h2 id="dock-h">Taskbar</h2>
          <div className="st-modes" role="radiogroup" aria-label="Taskbar">
            {(
              [
                ["windows", "Windows", "The normal taskbar."],
                ["restyled", "Restyled taskbar", "The real taskbar's apps in a glass pill."],
                ["wisp", "Wisp dock", "Wisp's own Mac-style dock. The taskbar is hidden."],
              ] as const
            ).map(([id, name, hint]) => {
              const mode = dock.own ? "wisp" : dock.enabled ? "restyled" : "windows";
              const on = mode === id;
              return (
                <button
                  key={id}
                  role="radio"
                  aria-checked={on}
                  className={`st-mode${on ? " on" : ""}`}
                  disabled={dockBusy}
                  onClick={() => !on && updateDock({ enabled: id === "restyled", own: id === "wisp" })}
                >
                  <b>{name}</b>
                  <span>{hint}</span>
                </button>
              );
            })}
          </div>
          <label className="st-check">
            <input type="checkbox" checked={dock.autohide} disabled={dockBusy} onChange={(e) => updateDock({ autohide: e.target.checked })} />
            Hide automatically: {dock.own ? "the dock slides away and comes back when the mouse touches the bottom edge" : "Windows' own auto-hide (your setting comes back when this is off or Wisp quits)"}
          </label>
          {dock.own && (
            <label className="st-check">
              <input type="checkbox" checked={dock.genie} disabled={dockBusy} onChange={(e) => updateDock({ genie: e.target.checked })} />
              Genie: minimized windows flow into their dock icon (Windows' own minimize animation is off for them while this is on)
            </label>
          )}
          {dock.own && (
            <label className="st-check">
              <input type="checkbox" checked={dock.previews} disabled={dockBusy} onChange={(e) => updateDock({ previews: e.target.checked })} />
              Window previews: rest on an icon to see its windows live
            </label>
          )}
          {dock.own && (
            <p className="st-muted small">
              Tray icons, Wi-Fi, sound and the rest are in the notch (System tab). Click the Windows logo in the dock for Start, right-click an
              icon to pin or close. Picking another option, quitting Wisp or uninstalling brings the taskbar back.
            </p>
          )}
          <fieldset className="st-dock" disabled={!dock.enabled && !dock.own}>
            <legend className="st-label">Theme</legend>
            <div className="st-presets" role="radiogroup" aria-label="Dock theme">
              {DOCK_PRESETS.map((p) => {
                const on = dock.theme.preset === p.id;
                return (
                  <button key={p.id} role="radio" aria-checked={on} className={`st-preset${on ? " on" : ""}`} onClick={() => setTheme(p.look, p.id)}>
                    <DockSwatch look={p.look} />
                    <span>{p.name}</span>
                  </button>
                );
              })}
              <button
                role="radio"
                aria-checked={dock.theme.preset === "wallpaper"}
                className={`st-preset${dock.theme.preset === "wallpaper" ? " on" : ""}`}
                onClick={() => setTheme({ glass: true, alpha: Math.min(dock.theme.alpha, 0.6) }, "wallpaper")}
              >
                <DockSwatch look={wallLook ?? dock.theme} />
                <span>Match wallpaper</span>
              </button>
              <button
                role="radio"
                aria-checked={dock.theme.preset === "custom"}
                className={`st-preset${dock.theme.preset === "custom" ? " on" : ""}`}
                onClick={() => setTheme(dock.theme.preset === "wallpaper" ? { tint: wallLook?.tint ?? dock.theme.tint } : {})}
              >
                <DockSwatch look={dock.theme} />
                <span>Custom</span>
              </button>
            </div>

            <div className="st-field">
              <label htmlFor="dock-tint">Colour</label>
              <input id="dock-tint" type="color" className="st-color" value={dock.theme.tint} onChange={(e) => setTheme({ tint: e.target.value })} />
            </div>
            <div className="st-field">
              <label htmlFor="dock-alpha">{dock.theme.glass ? "Tint strength" : "Opacity"}</label>
              <span className="st-range">
                <input id="dock-alpha" type="range" min={0} max={100} value={Math.round(dock.theme.alpha * 100)} onChange={(e) => setTheme({ alpha: Number(e.target.value) / 100 })} />
                <output htmlFor="dock-alpha">{Math.round(dock.theme.alpha * 100)}%</output>
              </span>
            </div>
            <div className="st-field">
              <label htmlFor="dock-radius">Corners</label>
              <span className="st-range">
                <input id="dock-radius" type="range" min={0} max={22} value={dock.theme.radius} onChange={(e) => setTheme({ radius: Number(e.target.value) })} />
                <output htmlFor="dock-radius">{dock.theme.radius} px</output>
              </span>
            </div>
            <div className="st-field">
              <label htmlFor="dock-blur">Blur</label>
              <span className="st-range">
                <input id="dock-blur" type="range" min={0} max={100} value={Math.round((dock.theme.blur ?? 0) * 100)} disabled={!dock.own || !dock.theme.glass} onChange={(e) => setTheme({ blur: Number(e.target.value) / 100 })} />
                <output htmlFor="dock-blur">{dock.own && dock.theme.glass ? `${Math.round((dock.theme.blur ?? 0) * 100)}%` : "Wisp dock + glass"}</output>
              </span>
            </div>
            <div className="st-field">
              <label htmlFor="dock-icon">Icon size</label>
              <span className="st-range">
                <input id="dock-icon" type="range" min={24} max={32} step={2} value={dock.theme.icon} onChange={(e) => setTheme({ icon: Number(e.target.value) })} />
                <output htmlFor="dock-icon">{dock.theme.icon} px</output>
              </span>
            </div>

            <label className="st-check">
              <input type="checkbox" checked={dock.theme.glass} onChange={(e) => setTheme({ glass: e.target.checked })} />
              Glass: blur the wallpaper behind the dock
            </label>
            <label className="st-check">
              <input type="checkbox" checked={dock.zoom} disabled={dockBusy} onChange={(e) => updateDock({ zoom: e.target.checked })} />
              Icons grow when the mouse moves over them
            </label>
            <label className="st-check">
              <input type="checkbox" checked={dock.theme.bounce} onChange={(e) => setTheme({ bounce: e.target.checked })} />
              Bounce when an app opens
            </label>
            <label className="st-check">
              <input type="checkbox" checked={dock.theme.dots} onChange={(e) => setTheme({ dots: e.target.checked })} />
              Dots under open apps
            </label>
            {!dock.own && (<>
            <label className="st-check">
              <input type="checkbox" checked={dock.theme.search} onChange={(e) => setTheme({ search: e.target.checked })} />
              Search box as an icon (Windows' own "Search icon only" setting while the dock is on; yours comes back when it's off)
            </label>
            <div className="st-field">
              <label htmlFor="dock-tray">Tray and clock</label>
              <select
                id="dock-tray"
                value={!dock.theme.tray ? "hidden" : dock.theme.trayDock ? "dock" : dock.theme.sections ? "sections" : "corner"}
                onChange={(e) => setTheme({ tray: e.target.value !== "hidden", trayDock: e.target.value === "dock", sections: e.target.value === "sections" })}
              >
                <option value="sections">In their own glass sections</option>
                <option value="corner">Slide in at the bottom-right corner</option>
                <option value="dock">Inside the dock (one long bar)</option>
                <option value="hidden">Only in the notch (System tab)</option>
              </select>
            </div>
            </>)}
          </fieldset>
          {dock.enabled && !dock.own && <p className="st-muted small">
            This changes the real taskbar from inside Explorer, so pins, previews, jump lists and Start all work as usual. Win+A opens quick
            settings and Win+N notifications. Turning it off or quitting Wisp puts the normal taskbar back right away.
          </p>}
          <div className="st-row tight">
            <button className={`st-btn ghost${restartAsk ? " danger" : ""}`} onClick={restartExplorer} onBlur={() => setRestartAsk(false)}>
              {restartAsk ? "Restart Explorer? Open folders close. Click again" : "Restart Explorer"}
            </button>
          </div>
          <p className="st-muted small">Only if the taskbar ever looks wrong: a fresh Explorer starts clean.</p>
          {dockMsg && <p className="st-muted small" role="status">{dockMsg}</p>}
        </section>
      )}

      <section className="st-card" aria-labelledby="key-h">
        <h2 id="key-h">Launcher hotkey</h2>
        <p className="st-muted">
          Now: <kbd>{hotkey}</kbd>
        </p>
        <form
          className="st-row tight"
          onSubmit={(e) => {
            e.preventDefault();
            setKey();
          }}
        >
          <input
            className="st-input"
            value={hotkeyInput}
            onChange={(e) => setHotkeyInput(e.target.value)}
            placeholder="e.g. Ctrl+Space or Alt+K"
            aria-label="New hotkey"
          />
          <button className="st-btn" disabled={!hotkeyInput.trim()}>
            Set
          </button>
        </form>
        {hotkeyMsg && <p className="st-muted small">{hotkeyMsg}</p>}
      </section>

      <section className="st-card" aria-labelledby="plugins-h">
        <h2 id="plugins-h">Launcher plugins</h2>
        <p className="st-muted">
          Extra commands for the launcher (<kbd>Alt+Space</kbd>): type the keyword, a space and your text. Each is a folder in
          Documents\Wisp Plugins with a plugin.json; add your own or delete any you don't want.
        </p>
        <PluginList />
        <div className="st-row tight">
          <button className="st-btn" onClick={() => invoke("plugins_open_folder")}>
            Open plugins folder
          </button>
        </div>
      </section>

      <SnippetsCard />

      {voice && (
        <section className="st-card" aria-labelledby="voice-h">
          <div className="st-row">
            <div>
              <h2 id="voice-h">Voice commands</h2>
              <p className="st-muted">
                {voice.enabled ? (
                  <>
                    Hold <kbd>{voice.hotkey}</kbd>, say a command, let go.
                  </>
                ) : (
                  "Off. The mic is never used."
                )}
              </p>
            </div>
            <button
              className={`switch${voice.enabled ? " on" : ""}`}
              role="switch"
              aria-checked={voice.enabled}
              aria-label="Voice commands"
              onClick={() => updateVoice({ enabled: !voice.enabled })}
            >
              <span />
            </button>
          </div>
          <p className="st-muted small">
            Try “open Chrome”, “close Chrome”, “close this window”, “set a timer for ten minutes”, “pause”, “next song” or
            “coffee on”. Runs offline with Windows speech; the mic is only on while you hold the key.
          </p>
          <label className="st-field">
            <span>Speech language</span>
            <select value={voice.language} onChange={(e) => updateVoice({ language: e.target.value })}>
              <option value="">Windows default ({voice.systemLanguage || "system"})</option>
              {voice.languages.map(([tag, name]) => (
                <option key={tag} value={tag}>
                  {name}
                </option>
              ))}
            </select>
          </label>
          <form
            className="st-row tight"
            onSubmit={(e) => {
              e.preventDefault();
              updateVoice({ hotkey: voiceKey });
            }}
          >
            <input
              className="st-input"
              value={voiceKey}
              onChange={(e) => setVoiceKey(e.target.value)}
              placeholder="Talk key, e.g. Alt+` or Ctrl+Shift+Space"
              aria-label="New talk key"
            />
            <button className="st-btn" disabled={!voiceKey.trim()}>
              Set
            </button>
          </form>
          {voiceMsg && <p className="st-muted small">{voiceMsg}</p>}
        </section>
      )}
      <AboutCard />
    </main>
  );
}

interface NotchThemeOpts {
  blur: number;
  preset: string;
  glass: boolean;
  tint: string;
  alpha: number;
}

/** Settings -> Notch: its own theme, separate from the taskbar's. */
function NotchThemeCard({ wallLook }: { wallLook: Pick<DockTheme, "glass" | "tint" | "alpha"> | null }) {
  const [t, setT] = useState<NotchThemeOpts | null>(null);
  const [lively, setLively] = useState(false);
  const [hideMax, setHideMax] = useState(true);
  const [dots, setDots] = useState(true);
  const save = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => {
    invoke<{ theme: NotchThemeOpts }>("notch_theme").then((s) => setT(s.theme));
    invoke<boolean>("lively_get").then(setLively);
    invoke<boolean>("notch_hide_maximized").then(setHideMax);
    invoke<boolean>("privacy_enabled").then(setDots);
  }, []);
  if (!t) return null;
  const set = (patch: Partial<NotchThemeOpts>, preset = "custom") => {
    // Strength and blur sliders keep "Match wallpaper"; only a colour leaves it.
    if (preset === "custom" && t.preset === "wallpaper" && !("tint" in patch)) {
      if (patch.glass === false) patch = { ...patch, tint: wallLook?.tint ?? t.tint }; // it's always glass
      else preset = "wallpaper";
    }
    const next = { ...t, ...patch, preset };
    setT(next);
    clearTimeout(save.current);
    save.current = setTimeout(() => invoke("notch_set_theme", { theme: next }), DOCK_SAVE_MS);
  };
  const presets = [{ id: "black", name: "Black", look: { glass: false, tint: "#000000", alpha: 1 } }, ...DOCK_PRESETS];
  return (
    <section className="st-card" aria-labelledby="notch-h">
      <div className="st-row">
        <div>
          <h2 id="notch-h">Notch</h2>
          <p className="st-muted">The floating island at the top. Its own theme, separate from the taskbar.</p>
        </div>
      </div>
      <label className="st-check">
        <input
          type="checkbox"
          checked={hideMax}
          onChange={(e) => {
            setHideMax(e.target.checked);
            invoke("notch_set_hide_maximized", { on: e.target.checked });
          }}
        />
        Step aside for maximized windows, and ones whose close button it would cover. Rest the mouse on the top edge to slide it back in
      </label>
      <label className="st-check">
        <input
          type="checkbox"
          checked={dots}
          onChange={(e) => {
            setDots(e.target.checked);
            invoke("privacy_set", { on: e.target.checked });
          }}
        />
        Show a dot while an app uses the camera (green) or microphone (orange)
      </label>
      <label className="st-check">
        <input
          type="checkbox"
          checked={lively}
          onChange={(e) => {
            setLively(e.target.checked);
            invoke("lively_set", { on: e.target.checked });
          }}
        />
        Lively notch: volume and brightness bar, "Charging 78%" with a green sweep, headphones connected, a glow in the album's colour while
        music plays, a springier opening, and a greeting when you unlock
      </label>
      <div className="st-presets" role="radiogroup" aria-label="Notch theme">
        {presets.map((p) => {
          const on = t.preset === p.id;
          return (
            <button key={p.id} role="radio" aria-checked={on} className={`st-preset${on ? " on" : ""}`} onClick={() => set(p.look, p.id)}>
              <DockSwatch look={p.look} />
              <span>{p.name}</span>
            </button>
          );
        })}
        <button role="radio" aria-checked={t.preset === "wallpaper"} className={`st-preset${t.preset === "wallpaper" ? " on" : ""}`} onClick={() => set({ glass: true, alpha: Math.min(t.alpha, 0.65) }, "wallpaper")}>
          <DockSwatch look={wallLook ?? t} />
          <span>Match wallpaper</span>
        </button>
        <button role="radio" aria-checked={t.preset === "custom"} className={`st-preset${t.preset === "custom" ? " on" : ""}`} onClick={() => set(t.preset === "wallpaper" ? { tint: wallLook?.tint ?? t.tint } : {})}>
          <DockSwatch look={t} />
          <span>Custom</span>
        </button>
      </div>
      <fieldset className="st-dock">
        <div className="st-field">
          <label htmlFor="notch-tint">Colour</label>
          {t.preset === "wallpaper" ? (
            <span className="st-muted small">From your wallpaper</span>
          ) : (
            <input id="notch-tint" type="color" className="st-color" value={t.tint} onChange={(e) => set({ tint: e.target.value })} />
          )}
        </div>
        <div className="st-field">
          <label htmlFor="notch-alpha">{t.glass ? "Tint strength" : "Opacity"}</label>
          <span className="st-range">
            <input id="notch-alpha" type="range" min={0} max={100} value={Math.round(t.alpha * 100)} onChange={(e) => set({ alpha: Number(e.target.value) / 100 })} />
            <output htmlFor="notch-alpha">{Math.round(t.alpha * 100)}%</output>
          </span>
        </div>
        <div className="st-field">
          <label htmlFor="notch-blur">Blur</label>
          <span className="st-range">
            <input id="notch-blur" type="range" min={0} max={100} value={Math.round((t.blur ?? 0) * 100)} disabled={!t.glass} onChange={(e) => set({ blur: Number(e.target.value) / 100 })} />
            <output htmlFor="notch-blur">{t.glass ? `${Math.round((t.blur ?? 0) * 100)}%` : "Glass off"}</output>
          </span>
        </div>
        <label className="st-check">
          <input type="checkbox" checked={t.glass} onChange={(e) => set({ glass: e.target.checked })} />
          Glass: blur the wallpaper behind the notch
        </label>
      </fieldset>
    </section>
  );
}

interface PluginInfo {
  id: string;
  name: string;
  keyword: string | null;
  description: string | null;
  confirm: boolean;
  error: string | null;
}

/** What each launcher plugin does, read from its plugin.json. */
function PluginList() {
  const [list, setList] = useState<PluginInfo[] | null>(null);
  useEffect(() => {
    invoke<PluginInfo[]>("plugins_list").then(setList).catch(() => setList([]));
  }, []);
  if (!list?.length) return null;
  const sorted = [...list].sort((a, b) => (a.keyword ?? "~").localeCompare(b.keyword ?? "~"));
  return (
    <ul className="st-plugins">
      {sorted.map((p) => (
        <li key={p.id}>
          <kbd>{p.keyword ?? "—"}</kbd>
          <span>
            <b>{p.name}</b>
            <span className="st-muted small">{p.error ? `Broken: ${p.error}` : p.description ?? ""}</span>
          </span>
        </li>
      ))}
    </ul>
  );
}
