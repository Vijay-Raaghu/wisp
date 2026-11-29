import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Folder, Plus, Trash } from "./icons";
import { takeFocus } from "./notch";

interface Meta {
  id: string;
  title: string;
  modified: number;
}

const SAVE_DELAY = 400;

function titleOf(text: string) {
  const line = text.split("\n").map((l) => l.trim()).find(Boolean) ?? "";
  return line.replace(/^#+/, "").trim().slice(0, 60) || "Untitled";
}

/** Plain Markdown files in Documents\Wisp Notes, autosaved while typing. */
export default function NotesTab({ active }: { active: boolean }) {
  const [notes, setNotes] = useState<Meta[]>([]);
  const [current, setCurrent] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [saved, setSaved] = useState(true);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const pending = useRef<{ id: string; text: string } | null>(null);
  const saveTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const area = useRef<HTMLTextAreaElement>(null);

  function flush() {
    clearTimeout(saveTimer.current);
    const p = pending.current;
    pending.current = null;
    if (p) return invoke("notes_write", { id: p.id, content: p.text }).then(() => setSaved(true));
    return Promise.resolve();
  }

  async function load(select?: string) {
    const list = await invoke<Meta[]>("notes_list").catch(() => [] as Meta[]);
    setNotes(list);
    const id = select ?? current ?? list[0]?.id ?? null;
    if (id && list.some((n) => n.id === id)) await open(id);
    else {
      setCurrent(null);
      setText("");
    }
  }

  async function open(id: string) {
    await flush();
    const body = await invoke<string>("notes_read", { id }).catch(() => "");
    setCurrent(id);
    setText(body);
    setConfirmDelete(false);
  }

  // Load when the tab shows; save anything pending when it hides.
  useEffect(() => {
    if (active) load();
    else flush();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active]);

  function edit(value: string) {
    if (!current) return;
    setText(value);
    setSaved(false);
    pending.current = { id: current, text: value };
    clearTimeout(saveTimer.current);
    saveTimer.current = setTimeout(flush, SAVE_DELAY);
    const title = titleOf(value);
    setNotes((ns) => ns.map((n) => (n.id === current ? { ...n, title } : n)));
  }

  async function create() {
    await flush();
    const id = await invoke<string>("notes_create");
    await load(id);
    await takeFocus(true);
    // The textarea mounts on the render after `open` sets the note.
    requestAnimationFrame(() => area.current?.focus());
  }

  async function remove() {
    if (!current) return;
    if (!confirmDelete) return setConfirmDelete(true);
    pending.current = null;
    await invoke("notes_delete", { id: current }).catch(() => {});
    setCurrent(null);
    setConfirmDelete(false);
    load(undefined);
  }

  return (
    <section className="tab notes" aria-label="Notes">
      <div className="notes-side">
        <div className="tab-head">
          <span className="card-title">Notes</span>
          <button className="mini" aria-label="New note" onClick={create}>
            <Plus size={14} />
          </button>
        </div>
        <ul className="notes-list">
          {notes.map((n) => (
            <li key={n.id}>
              <button className={`note-item${n.id === current ? " on" : ""}`} onClick={() => open(n.id)}>
                {n.title}
              </button>
            </li>
          ))}
        </ul>
      </div>
      <div className="notes-main">
        {current ? (
          <textarea
            ref={area}
            className="note-area"
            value={text}
            placeholder="Start typing. The first line is the title."
            spellCheck
            onMouseDown={() => takeFocus(true)}
            onChange={(e) => edit(e.target.value)}
            onBlur={flush}
            aria-label="Note text"
          />
        ) : (
          <button className="empty-new" onClick={create}>
            <Plus /> New note
          </button>
        )}
        <div className="notes-foot">
          <span className="saved">{current ? (saved ? "Saved" : "Saving…") : ""}</span>
          <div className="notes-foot-actions">
            <button className="mini" aria-label="Open notes folder" title="Open folder" onClick={() => invoke("notes_open_folder")}>
              <Folder size={14} />
            </button>
            {current && (
              <button
                className={`mini${confirmDelete ? " danger" : ""}`}
                aria-label={confirmDelete ? "Click again to delete" : "Delete note"}
                onClick={remove}
                onBlur={() => setConfirmDelete(false)}
              >
                <Trash size={14} />
                {confirmDelete && <span>Delete?</span>}
              </button>
            )}
          </div>
        </div>
      </div>
    </section>
  );
}
