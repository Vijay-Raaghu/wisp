import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { calc, convert, quick, score, SETTINGS, type Quick } from "./search";
import { Clip, Cup, Note, Reset } from "../icons";
import "./launcher.css";

interface AppEntry {
  id: string;
  name: string;
}
interface WinEntry {
  hwnd: number;
  title: string;
  exe: string;
}
interface ClipEntry {
  id: number;
  kind: "text" | "image";
  preview: string | null;
  width: number;
  height: number;
  thumb: string | null;
}

interface Item {
  key: string;
  title: string;
  subtitle?: string;
  badge: string;
  iconKey?: string;
  image?: string;
  glyph?: ReactNode;
  rank: number;
  run: () => unknown;
  admin?: () => unknown;
  folder?: () => unknown;
  confirm?: boolean;
  hint?: string;
}

const MAX_RESULTS = 40;
const ICON_BATCH = 14;
const PREFIXES: Record<string, string> = { a: "Apps", w: "Windows", s: "Settings", c: "Clipboard", f: "Files" };

const hide = () => invoke("launcher_hide").catch(() => {});

function loadUsage(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem("wisp.usage") ?? "{}");
  } catch {
    return {};
  }
}

const exeName = (p: string) => {
  const n = p.split("\\").pop()?.replace(/\.exe$/i, "") ?? "";
  return n === "ApplicationFrameHost" ? "" : n; // Store apps' host process
};
/** Desktop apps have a path (maybe behind a known-folder GUID); Store apps don't. */
const hasFolder = (id: string) => /^[a-z]:\\/i.test(id) || id.startsWith("{");

/** Spotlight-style launcher. Lives in its own hidden window, opened by Alt+Space. */
export default function Launcher() {
  const [query, setQuery] = useState("");
  const [apps, setApps] = useState<AppEntry[]>([]);
  const [wins, setWins] = useState<WinEntry[]>([]);
  const [clips, setClips] = useState<ClipEntry[]>([]);
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [sel, setSel] = useState(0);
  const [confirmKey, setConfirmKey] = useState<string | null>(null);
  const [usage, setUsage] = useState(loadUsage);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);

  // Fresh data each time it opens; nothing runs while hidden.
  useEffect(() => {
    const refresh = () => {
      setQuery("");
      setSel(0);
      setConfirmKey(null);
      invoke<AppEntry[]>("launcher_apps").then(setApps).catch(() => {});
      invoke<WinEntry[]>("launcher_windows").then(setWins).catch(() => {});
      requestAnimationFrame(() => input.current?.focus());
    };
    const un = listen("launcher-show", refresh);
    return () => {
      un.then((f) => f());
    };
  }, []);

  const prefix = query.match(/^([awscf]):\s*/i) ?? query.match(/^(c)\s+/i);
  const mode = prefix ? prefix[1].toLowerCase() : null;
  const q = prefix ? query.slice(prefix[0].length) : query;
  const web = !prefix && query.match(/^g\s+(.+)$/i);

  useEffect(() => {
    if (mode === "c") invoke<ClipEntry[]>("clipboard_list").then(setClips).catch(() => {});
  }, [mode]);

  function used(key: string) {
    const next = { ...usage, [key]: (usage[key] ?? 0) + 1 };
    setUsage(next);
    localStorage.setItem("wisp.usage", JSON.stringify(next));
  }

  const items = useMemo<Item[]>(() => {
    const out: Item[] = [];
    const boost = (key: string) => Math.min((usage[key] ?? 0) * 15, 150);
    const empty = !q.trim();

    if (web) {
      const term = web[1];
      out.push({
        key: "web",
        title: `Search the web for “${term}”`,
        subtitle: "Google",
        badge: "Web",
        glyph: <span className="glyph">G</span>,
        rank: 5000,
        run: () => invoke("launcher_open_uri", { uri: `https://www.google.com/search?q=${encodeURIComponent(term)}` }).then(hide),
      });
      return out;
    }

    if (!mode) {
      const m = calc(q);
      if (m) {
        out.push({
          key: "calc",
          title: `= ${m.text}`,
          subtitle: "Enter copies the result",
          badge: "Math",
          glyph: <span className="glyph">=</span>,
          rank: 4000,
          run: () => invoke("tool_copy_text", { text: String(m.value) }).then(hide),
        });
      }
      const u = convert(q);
      if (u) {
        out.push({
          key: "conv",
          title: `= ${u.text}`,
          subtitle: "Enter copies the number",
          badge: "Convert",
          glyph: <span className="glyph">⇄</span>,
          rank: 4000,
          run: () => invoke("tool_copy_text", { text: u.copy }).then(hide),
        });
      }
      for (const a of quick(q)) out.push(quickItem(a));
    }

    if (!mode || mode === "a") {
      for (const a of apps) {
        const key = `app:${a.id}`;
        const s = empty ? (usage[key] ? 100 : null) : score(q, a.name);
        if (s === null) continue;
        out.push({
          key,
          title: a.name,
          badge: "App",
          iconKey: key,
          rank: s + boost(key),
          run: () => invoke("launcher_open_app", { id: a.id, admin: false }).then(hide),
          admin: () => invoke("launcher_open_app", { id: a.id, admin: true }).then(hide),
          folder: hasFolder(a.id) ? () => invoke("launcher_app_folder", { id: a.id }).then(hide) : undefined,
        });
      }
    }

    if (!mode || mode === "w") {
      wins.forEach((w, i) => {
        const key = `win:${w.hwnd}`;
        const s = empty ? (mode === "w" ? 300 - i : 60 - i) : Math.max(score(q, w.title) ?? -1, (score(q, exeName(w.exe)) ?? -1) - 50);
        if (s < 0) return;
        out.push({
          key,
          title: w.title,
          subtitle: exeName(w.exe) || undefined,
          badge: "Window",
          iconKey: w.exe ? `path:${w.exe}` : undefined,
          rank: s - 20,
          run: () => invoke("launcher_focus_window", { hwnd: w.hwnd }),
        });
      });
    }

    if ((!mode && !empty) || mode === "s") {
      for (const [name, uri, words] of SETTINGS) {
        const s = empty ? 100 : Math.max(score(q, name) ?? -1, (score(q, words) ?? -1) - 100);
        if (s < 0) continue;
        out.push({
          key: `set:${uri}`,
          title: name,
          subtitle: "Windows Settings",
          badge: "Setting",
          glyph: <span className="glyph">⚙</span>,
          rank: s - 40 + boost(`set:${uri}`),
          run: () => invoke("launcher_open_uri", { uri }).then(hide),
        });
      }
    }

    if (mode === "c") {
      clips.forEach((c, i) => {
        const text = c.preview ?? "";
        const s = empty ? 1000 - i : c.kind === "text" ? score(q, text) : null;
        if (s === null) return;
        out.push({
          key: `clip:${c.id}`,
          title: c.kind === "image" ? `Image · ${c.width}×${c.height}` : text.replace(/\s+/g, " ").slice(0, 120),
          badge: "Clipboard",
          image: c.thumb ?? undefined,
          glyph: <Clip size={16} />,
          rank: s,
          hint: "↵ Copy",
          run: () => invoke("clipboard_copy", { id: c.id }).then(hide),
        });
      });
    }

    if (mode === "c" && clips.length === 0) {
      out.push({
        key: "clip-empty",
        title: "Clipboard history is empty",
        subtitle: "Copy something and it shows up here (pinned items are kept across restarts)",
        badge: "Clipboard",
        glyph: <Clip size={16} />,
        rank: 0,
        run: () => {},
      });
    }

    if (mode === "f") {
      out.push({
        key: "files-soon",
        title: "File search is coming in the next update",
        subtitle: "For now: apps (a:), windows (w:), settings (s:), clipboard (c:)",
        badge: "Files",
        glyph: <span className="glyph">…</span>,
        rank: 0,
        run: () => {},
      });
    }

    return out.sort((x, y) => y.rank - x.rank).slice(0, MAX_RESULTS);
  }, [q, mode, web, apps, wins, clips, usage]);

  // Keep the selection in range and in view.
  useEffect(() => setSel(0), [query]);
  useEffect(() => {
    list.current?.children[sel]?.scrollIntoView({ block: "nearest" });
  }, [sel]);

  // Icons only for what's on screen, cached in Rust.
  useEffect(() => {
    const keys = items
      .slice(0, ICON_BATCH)
      .map((i) => i.iconKey)
      .filter((k): k is string => !!k && !(k in icons));
    if (!keys.length) return;
    invoke<Record<string, string>>("launcher_icons", { keys }).then((found) => {
      setIcons((old) => {
        const next = { ...old };
        for (const k of keys) next[k] = found[k] ?? "";
        return next;
      });
    });
  }, [items, icons]);

  function quickItem(a: Quick): Item {
    switch (a.kind) {
      case "timer":
        return {
          key: "q:timer",
          title: `Start a ${a.label} timer`,
          subtitle: "Shows in the notch",
          badge: "Action",
          glyph: <Reset size={16} />,
          rank: 3000,
          run: () => invoke("launcher_notch", { command: { type: "timer", minutes: a.minutes } }).then(hide),
        };
      case "note":
        return {
          key: "q:note",
          title: `Save note: ${a.text.slice(0, 80)}`,
          subtitle: "Documents\\Wisp Notes",
          badge: "Action",
          glyph: <Note size={16} />,
          rank: 3000,
          run: async () => {
            const id = await invoke<string>("notes_create");
            await invoke("notes_write", { id, content: a.text });
            hide();
          },
        };
      case "coffee":
        return {
          key: "q:coffee",
          title: a.on ? "Coffee on: keep the PC awake" : "Coffee off",
          badge: "Action",
          glyph: <Cup size={16} />,
          rank: 3000,
          run: () => invoke("launcher_notch", { command: { type: "coffee", on: a.on } }).then(hide),
        };
      case "system":
        return {
          key: `q:${a.action}`,
          title: a.label,
          subtitle: a.confirm ? "Asks you to press Enter twice" : undefined,
          badge: "System",
          glyph: <span className="glyph">⏻</span>,
          rank: 2500,
          confirm: a.confirm,
          run: () => {
            hide();
            invoke("launcher_system", { action: a.action }).catch(() => {});
          },
        };
    }
  }

  function activate(it: Item | undefined, how: "run" | "admin" | "folder" = "run") {
    if (!it) return;
    if (how === "run" && it.confirm && confirmKey !== it.key) {
      setConfirmKey(it.key);
      return;
    }
    const fn = how === "admin" ? it.admin : how === "folder" ? it.folder : it.run;
    if (!fn) return;
    used(it.key);
    fn();
  }

  function onKey(e: React.KeyboardEvent) {
    const n = items.length;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSel((s) => (n ? (s + 1) % n : 0));
      setConfirmKey(null);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSel((s) => (n ? (s - 1 + n) % n : 0));
      setConfirmKey(null);
    } else if (e.key === "Enter") {
      e.preventDefault();
      activate(items[sel], e.ctrlKey ? "admin" : "run");
    } else if (e.key.toLowerCase() === "o" && e.ctrlKey) {
      e.preventDefault();
      activate(items[sel], "folder");
    } else if (e.key === "Escape") {
      e.preventDefault();
      if (query) setQuery("");
      else hide();
    }
  }

  const cur = items[sel];
  const hints = cur
    ? [
        cur.hint ?? (cur.confirm && confirmKey === cur.key ? "↵ Confirm" : "↵ Open"),
        cur.admin && "Ctrl+↵ Run as admin",
        cur.folder && "Ctrl+O Open folder",
      ].filter(Boolean)
    : [];

  return (
    <div className="lx-wrap" onMouseDown={(e) => e.target === e.currentTarget && hide()}>
      <div className="lx-panel" role="dialog" aria-label="Wisp launcher">
        <div className="lx-input-row">
          {mode && <span className="lx-prefix">{PREFIXES[mode]}</span>}
          <input
            ref={input}
            className="lx-input"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setConfirmKey(null);
            }}
            onKeyDown={onKey}
            placeholder="Search apps, windows, settings… or type 15% of 80"
            spellCheck={false}
            autoComplete="off"
            aria-label="Search"
            aria-controls="lx-results"
            aria-activedescendant={cur ? `lx-${sel}` : undefined}
          />
        </div>
        {items.length > 0 && (
          <ul className="lx-list" id="lx-results" role="listbox" ref={list}>
            {items.map((it, i) => {
              const icon = it.image ?? (it.iconKey ? icons[it.iconKey] : undefined);
              const confirming = it.confirm && confirmKey === it.key;
              return (
                <li
                  key={it.key}
                  id={`lx-${i}`}
                  role="option"
                  aria-selected={i === sel}
                  className={`lx-item${i === sel ? " on" : ""}${confirming ? " confirm" : ""}`}
                  onMouseMove={() => i !== sel && setSel(i)}
                  onClick={() => activate(it)}
                >
                  <span className="lx-icon">{icon ? <img src={icon} alt="" draggable={false} /> : it.glyph ?? <span className="glyph">·</span>}</span>
                  <span className="lx-text">
                    <span className="lx-title">{it.title}</span>
                    {(confirming || it.subtitle) && (
                      <span className="lx-sub">{confirming ? "Press Enter again to confirm" : it.subtitle}</span>
                    )}
                  </span>
                  <span className="lx-badge">{it.badge}</span>
                </li>
              );
            })}
          </ul>
        )}
        <div className="lx-foot">
          <span className="lx-hints">
            {hints.map((h) => (
              <span key={h as string}>{h}</span>
            ))}
          </span>
          <span className="lx-prefix-help">a: apps · w: windows · s: settings · c: clipboard · g web</span>
        </div>
      </div>
    </div>
  );
}
