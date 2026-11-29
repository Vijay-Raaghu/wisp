import { useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { ShelfItem } from "./useLive";
import { Close, FileIcon, Folder, Plus, Tray } from "./icons";

const DRAG_THRESHOLD = 6; // px the pointer moves before a drag starts

function ext(name: string) {
  const i = name.lastIndexOf(".");
  return i > 0 ? name.slice(i + 1, i + 5).toUpperCase() : "";
}

function sizeLabel(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${Math.round(bytes / 1024)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

/**
 * Drag files onto the notch to park them; drag them out to drop anywhere.
 * Dragging out uses a native drag (copy or link only, never move).
 */
export default function ShelfTab({ items, dragOut }: { items: ShelfItem[]; dragOut: (paths: string[]) => void }) {
  const start = useRef<{ x: number; y: number; paths: string[] } | null>(null);

  const onDown = (paths: string[]) => (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    start.current = { x: e.clientX, y: e.clientY, paths };
  };
  const onMove = (e: React.PointerEvent) => {
    const s = start.current;
    if (!s || !(e.buttons & 1)) return;
    if (Math.hypot(e.clientX - s.x, e.clientY - s.y) < DRAG_THRESHOLD) return;
    start.current = null;
    dragOut(s.paths);
  };
  const onUp = () => (start.current = null);

  return (
    <section className="tab shelf" aria-label="File shelf" onPointerMove={onMove} onPointerUp={onUp}>
      <div className="tab-head">
        <span className="card-title">
          Shelf <span className="count">{items.length || ""}</span>
        </span>
        <div className="shelf-head-actions">
          <button className="chip add" onClick={() => invoke("shelf_pick")} title="Choose files to add">
            <Plus size={12} /> Add
          </button>
          {items.length > 0 && (
            <>
            {items.length > 1 && (
              <button className="chip drag-all" onPointerDown={onDown(items.map((i) => i.path))} title="Drag all files out">
                Drag all
              </button>
            )}
              <button className="chip" onClick={() => invoke("shelf_clear")}>
                Clear
              </button>
            </>
          )}
        </div>
      </div>
      {items.length === 0 ? (
        <div className="empty shelf-empty">
          <Tray size={22} />
          <p>Drop files here, or choose them, to hold them for a bit. Drag them out to drop them anywhere.</p>
          <button className="chip on" onClick={() => invoke("shelf_pick")}>
            Choose files…
          </button>
        </div>
      ) : (
        <ul className="shelf-grid">
          {items.map((it) => (
            <li key={it.path} className="shelf-tile" title={it.path}>
              <button
                className="shelf-main"
                onPointerDown={onDown([it.path])}
                onDoubleClick={() => invoke("shelf_open", { path: it.path })}
                aria-label={`${it.name}. Drag out, or double-click to open`}
              >
                <span className="shelf-icon">
                  {it.isDir ? <Folder size={26} /> : <FileIcon size={26} />}
                  {!it.isDir && ext(it.name) && <span className="ext">{ext(it.name)}</span>}
                </span>
                <span className="shelf-name">{it.name}</span>
                <span className="shelf-size">{it.isDir ? "Folder" : sizeLabel(it.size)}</span>
              </button>
              <div className="shelf-actions">
                <button className="mini" aria-label="Show in folder" onClick={() => invoke("shelf_reveal", { path: it.path })}>
                  <Folder size={12} />
                </button>
                <button className="mini" aria-label="Remove from shelf" onClick={() => invoke("shelf_remove", { path: it.path })}>
                  <Close size={12} />
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
