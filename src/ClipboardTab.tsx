import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Pin, Trash } from "./icons";

interface Item {
  id: number;
  kind: "text" | "image";
  preview: string | null;
  chars: number;
  thumb: string | null;
  width: number;
  height: number;
  pinned: boolean;
}

/** Only fetches while the tab is on screen; copies just raise a cheap event. */
export default function ClipboardTab({ active }: { active: boolean }) {
  const [items, setItems] = useState<Item[]>([]);
  const [copied, setCopied] = useState<number | null>(null);
  const copiedTimer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const refresh = useCallback(() => {
    invoke<Item[]>("clipboard_list").then(setItems).catch(() => {});
  }, []);

  useEffect(() => {
    if (!active) return;
    refresh();
    const un = listen("clipboard-changed", refresh);
    return () => {
      un.then((f) => f());
    };
  }, [active, refresh]);

  async function copy(id: number) {
    await invoke("clipboard_copy", { id }).catch(() => {});
    clearTimeout(copiedTimer.current);
    setCopied(id);
    copiedTimer.current = setTimeout(() => setCopied(null), 1200);
  }

  const pinned = items.filter((i) => i.pinned);
  const recent = items.filter((i) => !i.pinned);

  return (
    <section className="tab clip" aria-label="Clipboard history">
      <div className="tab-head">
        <span className="card-title">
          Clipboard <span className="count">{items.length || ""}</span>
        </span>
        {recent.length > 0 && (
          <button className="chip" onClick={() => invoke("clipboard_clear")}>
            Clear
          </button>
        )}
      </div>
      {items.length === 0 ? (
        <p className="empty">Copy some text or an image and it shows up here. Pin the ones you want to keep.</p>
      ) : (
        <ul className="clip-list">
          {[...pinned, ...recent].map((it) => (
            <li key={it.id} className={`clip-row${it.pinned ? " pinned" : ""}`}>
              <button className="clip-main" onClick={() => copy(it.id)} title="Copy">
                {it.kind === "image" ? (
                  <span className="clip-image">
                    {it.thumb && <img src={it.thumb} alt="" draggable={false} />}
                    <span className="clip-meta">
                      Image · {it.width}×{it.height}
                    </span>
                  </span>
                ) : (
                  <span className="clip-text">{it.preview}</span>
                )}
                {copied === it.id && <span className="copied">Copied</span>}
              </button>
              <div className="clip-actions">
                <button
                  className={`mini${it.pinned ? " on" : ""}`}
                  aria-label={it.pinned ? "Unpin" : "Pin"}
                  aria-pressed={it.pinned}
                  onClick={() => invoke("clipboard_pin", { id: it.id, pinned: !it.pinned })}
                >
                  <Pin size={14} />
                </button>
                <button className="mini" aria-label="Delete" onClick={() => invoke("clipboard_delete", { id: it.id })}>
                  <Trash size={14} />
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
