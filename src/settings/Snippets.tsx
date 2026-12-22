import { useState } from "react";
import { loadSnippets, saveSnippets, type Snippet } from "../snippets";

/** Settings -> Snippets: text pasted from the launcher by typing its name. */
export default function SnippetsCard() {
  const [list, setList] = useState<Snippet[]>(loadSnippets);
  const [name, setName] = useState("");
  const [text, setText] = useState("");
  const save = (next: Snippet[]) => {
    saveSnippets(next);
    setList(next);
  };
  const replaces = list.some((s) => s.name === name.trim());
  return (
    <section className="st-card" aria-labelledby="snip-h">
      <h2 id="snip-h">Snippets</h2>
      <p className="st-muted">
        Text you type often: your email, an address, a reply. Open the launcher, type its name and press Enter to paste it into the app you
        were in. <code>{"{date}"}</code> and <code>{"{time}"}</code> are filled in. Saved on this PC as plain text, so no passwords.
      </p>
      {list.length > 0 && (
        <ul className="st-plugins">
          {list.map((s) => (
            <li key={s.name} className="st-snip">
              <span>
                <b>{s.name}</b>
                <span className="st-muted small st-clip">{s.text}</span>
              </span>
              <button
                className="st-btn ghost"
                onClick={() => {
                  setName(s.name);
                  setText(s.text);
                }}
              >
                Edit
              </button>
              <button className="st-btn ghost" aria-label={`Delete ${s.name}`} onClick={() => save(list.filter((x) => x.name !== s.name))}>
                Delete
              </button>
            </li>
          ))}
        </ul>
      )}
      <form
        className="st-snip-form"
        onSubmit={(e) => {
          e.preventDefault();
          const n = name.trim();
          if (!n || !text) return;
          save([...list.filter((s) => s.name !== n), { name: n, text }].sort((a, b) => a.name.localeCompare(b.name)));
          setName("");
          setText("");
        }}
      >
        <input className="st-input" value={name} maxLength={40} onChange={(e) => setName(e.target.value)} placeholder="Name, e.g. my email" aria-label="Snippet name" />
        <textarea className="st-input" value={text} rows={3} onChange={(e) => setText(e.target.value)} placeholder="Text to paste" aria-label="Snippet text" />
        <button className="st-btn" disabled={!name.trim() || !text}>
          {replaces ? "Save changes" : "Add snippet"}
        </button>
      </form>
    </section>
  );
}
