import { invoke } from "@tauri-apps/api/core";
import { Crop, Folder, Pipette, Tray } from "./icons";

export interface Picked {
  hex: string;
  r: number;
  g: number;
  b: number;
}
export interface Snip {
  path: string;
  width: number;
  height: number;
}

function hsl({ r, g, b }: Picked) {
  const [R, G, B] = [r / 255, g / 255, b / 255];
  const max = Math.max(R, G, B);
  const min = Math.min(R, G, B);
  const l = (max + min) / 2;
  const d = max - min;
  let h = 0;
  const s = d === 0 ? 0 : d / (1 - Math.abs(2 * l - 1));
  if (d) {
    if (max === R) h = ((G - B) / d) % 6;
    else if (max === G) h = (B - R) / d + 2;
    else h = (R - G) / d + 4;
  }
  h = Math.round(h * 60 + 360) % 360;
  return `hsl(${h}, ${Math.round(s * 100)}%, ${Math.round(l * 100)}%)`;
}

const copy = (text: string) => invoke("tool_copy_text", { text }).catch(() => {});

export default function ToolsTab({
  colors,
  snip,
  start,
}: {
  colors: Picked[];
  snip: Snip | null;
  start: (mode: "pick" | "snip") => void;
}) {
  const last = colors[0];
  return (
    <section className="tab tools" aria-label="Tools">
      <div className="tool-btns">
        <button className="tool-btn" onClick={() => start("pick")}>
          <Pipette size={20} />
          <span>Pick color</span>
        </button>
        <button className="tool-btn" onClick={() => start("snip")}>
          <Crop size={20} />
          <span>Snip screen</span>
        </button>
      </div>

      <div className="card tool-card">
        {last ? (
          <>
            <div className="color-row">
              <span className="swatch big" style={{ background: last.hex }} />
              <div className="color-values">
                {[last.hex, `rgb(${last.r}, ${last.g}, ${last.b})`, hsl(last)].map((v) => (
                  <button key={v} className="chip value" onClick={() => copy(v)} title="Copy">
                    {v}
                  </button>
                ))}
              </div>
            </div>
            {colors.length > 1 && (
              <div className="swatches" aria-label="Recent colors">
                {colors.slice(1).map((c, i) => (
                  <button
                    key={c.hex + i}
                    className="swatch"
                    style={{ background: c.hex }}
                    aria-label={`Copy ${c.hex}`}
                    title={c.hex}
                    onClick={() => copy(c.hex)}
                  />
                ))}
              </div>
            )}
          </>
        ) : (
          <p className="hint">Picked colors show up here. The hex is copied right away.</p>
        )}
      </div>

      <div className="card tool-card snip-row">
        {snip ? (
          <>
            <span className="snip-name" title={snip.path}>
              {snip.path.split("\\").pop()}
              <span className="clip-meta">
                {" "}
                · {snip.width}×{snip.height} · copied
              </span>
            </span>
            <div className="notes-foot-actions">
              <button className="mini" title="Open" onClick={() => invoke("shelf_open", { path: snip.path })}>
                Open
              </button>
              <button
                className="mini"
                aria-label="Show in folder"
                title="Show in folder"
                onClick={() => invoke("shelf_reveal", { path: snip.path })}
              >
                <Folder size={14} />
              </button>
              <button
                className="mini"
                aria-label="Add to shelf"
                title="Add to shelf"
                onClick={() => invoke("shelf_add", { paths: [snip.path] })}
              >
                <Tray size={14} />
              </button>
            </div>
          </>
        ) : (
          <p className="hint">Snips are saved to Pictures\Wisp Screenshots and copied.</p>
        )}
      </div>
    </section>
  );
}
