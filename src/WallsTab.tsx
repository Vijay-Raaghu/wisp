import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Folder, Play, Reset } from "./icons";

interface WallItem {
  name: string;
  kind: "picture" | "live";
  thumb: string | null;
  current: boolean;
}
interface WallLibrary {
  items: WallItem[];
  hasOriginal: boolean;
}

/** Wallpaper changer: everything in Videos\Wisp Wallpapers. Pictures become
 *  the normal wallpaper, videos and GIFs the live one. Read when the tab opens. */
export default function WallsTab({ active }: { active: boolean }) {
  const [lib, setLib] = useState<WallLibrary | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!active) return;
    const load = () => invoke<WallLibrary>("wall_library").then(setLib).catch((e) => setError(String(e)));
    load();
    const un = listen("wall-status", load);
    return () => {
      un.then((f) => f());
    };
  }, [active]);

  const apply = async (name: string) => {
    setBusy(name);
    setError(null);
    try {
      await invoke("wall_apply", { name });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  if (!lib) return <div className="ctl-empty">Loading…</div>;
  return (
    <div className="walls">
      <div className="walls-head">
        <span className="sys-muted">Wisp Wallpapers folder</span>
        <span className="walls-actions">
          {lib.hasOriginal && (
            <button className="chip" onClick={() => invoke("wall_restore_original").catch((e) => setError(String(e)))}>
              <Reset size={12} /> My wallpaper
            </button>
          )}
          <button className="chip" onClick={() => invoke("wall_open_folder")}>
            <Folder size={12} /> Open folder
          </button>
        </span>
      </div>
      {lib.items.length === 0 ? (
        <p className="walls-empty sys-muted">
          Put pictures (JPG, PNG) or videos and GIFs in the folder and they show up here.
        </p>
      ) : (
        <div className="walls-grid" role="radiogroup" aria-label="Wallpapers">
          {lib.items.map((w) => (
            <button
              key={w.name}
              role="radio"
              aria-checked={w.current}
              className={`walls-item${w.current ? " on" : ""}${busy === w.name ? " busy" : ""}`}
              title={w.name}
              onClick={() => apply(w.name)}
            >
              {w.thumb ? <img src={w.thumb} alt="" draggable={false} /> : <span className="walls-noimg">{w.name}</span>}
              {w.kind === "live" && (
                <span className="walls-live" aria-label="Live wallpaper">
                  <Play size={10} />
                </span>
              )}
            </button>
          ))}
        </div>
      )}
      {error && (
        <p className="sys-error" role="status">
          {error}
        </p>
      )}
    </div>
  );
}
