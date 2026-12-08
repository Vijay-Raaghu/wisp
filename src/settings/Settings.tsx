import { useEffect, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Folder, Plus } from "../icons";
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
interface DockOptions {
  enabled: boolean;
  zoom: boolean;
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
  const [dockBusy, setDockBusy] = useState(false);
  const [dockMsg, setDockMsg] = useState<string | null>(null);
  const [restartAsk, setRestartAsk] = useState(false);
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
    const next = { enabled: dock.enabled, zoom: dock.zoom, ...patch };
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

      {dock && (
        <section className="st-card" aria-labelledby="dock-h">
          <div className="st-row">
            <div>
              <h2 id="dock-h">Taskbar style</h2>
              <p className="st-muted">
                {dock.enabled
                  ? "Dock: the Windows taskbar's apps float in a rounded pill. Tray, clock and widgets are hidden."
                  : "Off. The Windows taskbar looks normal."}
              </p>
            </div>
            <button
              className={`switch${dock.enabled ? " on" : ""}`}
              role="switch"
              aria-checked={dock.enabled}
              aria-label="Dock style for the Windows taskbar"
              disabled={dockBusy}
              onClick={() => updateDock({ enabled: !dock.enabled })}
            >
              <span />
            </button>
          </div>
          <label className="st-check">
            <input type="checkbox" checked={dock.zoom} disabled={dockBusy || !dock.enabled} onChange={(e) => updateDock({ zoom: e.target.checked })} />
            Icons grow when the mouse moves over them
          </label>
          <p className="st-muted small">
            This changes the real taskbar from inside Explorer, so pins, previews, jump lists and Start all work as usual. Win+A opens quick
            settings and Win+N notifications. Turning it off or quitting Wisp puts the normal taskbar back right away.
          </p>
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
          Add your own launcher commands: one folder each in Documents\Wisp Plugins, with a plugin.json that opens a link or
          runs a program. The folder starts with a README and three examples.
        </p>
        <div className="st-row tight">
          <button className="st-btn" onClick={() => invoke("plugins_open_folder")}>
            Open plugins folder
          </button>
        </div>
      </section>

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
    </main>
  );
}
