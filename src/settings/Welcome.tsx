import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./settings.css";

type Mode = "windows" | "restyled" | "wisp";
const MODES: [Mode, string, string][] = [
  ["windows", "Keep Windows' taskbar", "Nothing changes."],
  ["restyled", "Restyle it", "Your real taskbar in a glass pill."],
  ["wisp", "Wisp dock", "A Mac-style dock with zoom, previews and the genie."],
];
const LOOKS = [
  { id: "black", name: "Black", hint: "Solid, like a phone's island.", theme: { glass: false, tint: "#000000", alpha: 1 } },
  { id: "dark", name: "Dark glass", hint: "Blurs what's behind it.", theme: { glass: true, tint: "#1c1c1e", alpha: 0.45 } },
  { id: "wallpaper", name: "Match wallpaper", hint: "Glass in your wallpaper's colour.", theme: { glass: true, tint: "#1c1c1e", alpha: 0.5 } },
];

/** Shown once on a new PC. Every choice applies as it's clicked and can be
 *  changed later; closing it right away changes nothing. */
export default function Welcome() {
  const [mode, setMode] = useState<Mode>("windows");
  const [look, setLook] = useState("black");
  const [startup, setStartup] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    invoke<{ own: boolean; enabled: boolean }>("dock_options").then((o) => setMode(o.own ? "wisp" : o.enabled ? "restyled" : "windows"));
    invoke<{ theme: { preset: string } }>("notch_theme").then((s) => setLook(s.theme.preset));
    invoke<{ enabled: boolean }>("startup_state").then((s) => setStartup(s.enabled));
  }, []);

  const pickMode = async (m: Mode) => {
    setMode(m);
    setError(null);
    try {
      const { loaded: _, ...options } = await invoke<Record<string, unknown>>("dock_options");
      await invoke("dock_set_options", { options: { ...options, enabled: m === "restyled", own: m === "wisp" } });
    } catch (e) {
      setError(String(e));
    }
  };
  const pickLook = (l: (typeof LOOKS)[number]) => {
    setLook(l.id);
    invoke("notch_set_theme", { theme: { preset: l.id, blur: 0, ...l.theme } });
  };

  return (
    <main className="st wl">
      <h1>Welcome to Wisp</h1>
      <p className="st-muted">Pick how it should look. You can change all of this later in Settings.</p>

      <h2 id="wl-bar">Your taskbar</h2>
      <div className="st-modes" role="radiogroup" aria-labelledby="wl-bar">
        {MODES.map(([id, name, hint]) => (
          <button key={id} role="radio" aria-checked={mode === id} className={`st-mode${mode === id ? " on" : ""}`} onClick={() => mode !== id && pickMode(id)}>
            <b>{name}</b>
            <span>{hint}</span>
          </button>
        ))}
      </div>
      {mode !== "windows" && <p className="st-muted small">Quitting Wisp or uninstalling it puts the normal taskbar straight back.</p>}
      {error && <p className="st-error" role="alert">{error}</p>}

      <h2 id="wl-look">The island at the top</h2>
      <div className="st-modes" role="radiogroup" aria-labelledby="wl-look">
        {LOOKS.map((l) => (
          <button key={l.id} role="radio" aria-checked={look === l.id} className={`st-mode${look === l.id ? " on" : ""}`} onClick={() => pickLook(l)}>
            <b>{l.name}</b>
            <span>{l.hint}</span>
          </button>
        ))}
      </div>

      <h2>Two things to try</h2>
      <ul className="wl-tips">
        <li>
          <kbd>Top edge</kbd>
          <span>Rest the mouse at the very top of the screen, in the middle: music, Wi-Fi, clipboard, notes and more.</span>
        </li>
        <li>
          <kbd>Alt+Space</kbd>
          <span>Open apps and files, do maths, convert units, move windows, paste snippets.</span>
        </li>
      </ul>

      <label className="st-check">
        <input
          type="checkbox"
          checked={startup}
          onChange={(e) => {
            const on = e.target.checked;
            setStartup(on);
            invoke("startup_set", { on }).catch((err) => {
              setStartup(!on);
              setError(String(err));
            });
          }}
        />
        Start Wisp when I sign in to Windows
      </label>
      <div className="st-row tight">
        <button className="st-btn" onClick={() => invoke("close_welcome")}>
          Start using Wisp
        </button>
        <button className="st-btn ghost" onClick={() => invoke("open_settings")}>
          All settings
        </button>
      </div>
    </main>
  );
}
