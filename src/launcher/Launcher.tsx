import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { calc, convert, quick, score, SETTINGS, type Quick } from "./search";
import { Clip, Cup, FileIcon, Folder, Note, Pin, Puzzle, Reset } from "../icons";
import StartGrid, { gridIconKeys, loadGroups, saveGroups, type StartGroup } from "./StartGrid";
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

interface FileHit {
  path: string;
  name: string;
  dir: boolean;
}
interface FilesResult {
  state: "building" | "ready";
  count: number;
  hits: FileHit[];
}
/** A folder in Documents\Wisp Plugins (plugins.rs). */
interface PluginEntry {
  id: string;
  name: string;
  keyword: string | null;
  description: string | null;
  icon: string | null;
  takesQuery: boolean;
  confirm: boolean;
  error: string | null;
}
/** What a pin remembers, enough to rebuild its action without the source list. */
interface PinRef {
  key: string;
  title: string;
  kind: "app" | "setting" | "file";
  ref: string;
  dir?: boolean;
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
  shelf?: () => unknown;
  pin?: PinRef;
  keepOpen?: boolean;
  confirm?: boolean;
  hint?: string;
}

const MAX_RESULTS = 40;
const ICON_BATCH = 14;
const PREFIXES: Record<string, string> = { a: "Apps", w: "Windows", s: "Settings", c: "Clipboard", f: "Files" };
const FILE_LIMIT = 30;
const FILES_IN_ALL = 3; // file hits mixed into normal search
const NOTICE_MS = 2500;
const OPEN_GUARD_MS = 300;

const hide = () => invoke("launcher_hide").catch(() => {});

function loadUsage(): Record<string, number> {
  try {
    const u: Record<string, number> = JSON.parse(localStorage.getItem("wisp.usage") ?? "{}");
    // One-time cleanup: these two were triggered during automated testing, not by you.
    if (!localStorage.getItem("wisp.usage.cleaned")) {
      delete u["app:Chrome"];
      delete u["app:steam://rungameid/1091500"];
      localStorage.setItem("wisp.usage", JSON.stringify(u));
      localStorage.setItem("wisp.usage.cleaned", "1");
    }
    return u;
  } catch {
    return {};
  }
}

function loadPins(): PinRef[] {
  try {
    return JSON.parse(localStorage.getItem("wisp.pins") ?? "[]");
  } catch {
    return [];
  }
}

/** "C:\\Users\\me\\Documents\\a.txt" -> "Documents" style parent label. */
function parentOf(path: string) {
  const parts = path.split("\\");
  parts.pop();
  const i = parts.findIndex((p) => p.toLowerCase() === "users");
  return (i >= 0 ? parts.slice(i + 2) : parts).join(" › ") || parts.join("\\");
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
  const [pins, setPins] = useState<PinRef[]>(loadPins);
  const [files, setFiles] = useState<FilesResult | null>(null);
  const [plugins, setPlugins] = useState<PluginEntry[]>([]);
  const [filesReady, setFilesReady] = useState(false);
  const [hotkey, setHotkey] = useState("Alt+Space");
  const [notice, setNotice] = useState<string | null>(null);
  // Keys or clicks that arrive right as the window appears are ignored, so a
  // stray Enter can never launch something by accident.
  const shownAt = useRef(0);
  // Opened from the island bar's Start button: show pins + all apps + power.
  const [startMode, setStartMode] = useState(false);
  const [powerConfirm, setPowerConfirm] = useState<string | null>(null);
  const [groups, setGroups] = useState<StartGroup[]>(loadGroups);
  const [addingTo, setAddingTo] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);
  const noticeTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);

  // Fresh data each time it opens; nothing runs while hidden.
  useEffect(() => {
    const refresh = () => {
      shownAt.current = performance.now();
      setQuery("");
      setSel(0);
      setConfirmKey(null);
      invoke<AppEntry[]>("launcher_apps").then(setApps).catch(() => {});
      invoke<WinEntry[]>("launcher_windows").then(setWins).catch(() => {});
      invoke<PluginEntry[]>("plugins_list").then(setPlugins).catch(() => {});
      invoke<{ label: string; ok: boolean }>("launcher_hotkey").then((h) => setHotkey(h.label)).catch(() => {});
      requestAnimationFrame(() => input.current?.focus());
    };
    const un = listen<boolean>("launcher-show", (e) => {
      setStartMode(e.payload === true);
      setPowerConfirm(null);
      setAddingTo(null);
      setShowAll(false);
      setGroups(loadGroups());
      refresh();
    });
    const unFiles = listen("files-ready", () => setFilesReady(true));
    return () => {
      un.then((f) => f());
      unFiles.then((f) => f());
    };
  }, []);

  const prefix = query.match(/^([awscf]):\s*/i) ?? query.match(/^(c)\s+/i);
  const mode = prefix ? prefix[1].toLowerCase() : null;
  const q = prefix ? query.slice(prefix[0].length) : query;
  const web = !prefix && query.match(/^g\s+(.+)$/i);

  useEffect(() => {
    if (mode === "c") invoke<ClipEntry[]>("clipboard_list").then(setClips).catch(() => {});
  }, [mode]);

  // File search: always for f:, and a few hits in normal search once indexed.
  useEffect(() => {
    const wantAll = !mode && !web && q.trim().length >= 3 && filesReady;
    if (mode !== "f" && !wantAll) {
      setFiles(null);
      return;
    }
    let live = true;
    const t = setTimeout(() => {
      invoke<FilesResult>("launcher_files", { query: q, limit: mode === "f" ? FILE_LIMIT : FILES_IN_ALL })
        .then((r) => {
          if (!live) return;
          setFiles(r);
          if (r.state === "ready") setFilesReady(true);
        })
        .catch(() => {});
    }, 70);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [mode, q, web, filesReady]);

  function flash(text: string) {
    clearTimeout(noticeTimer.current);
    setNotice(text);
    noticeTimer.current = setTimeout(() => setNotice(null), NOTICE_MS);
  }

  function togglePin(it: Item | undefined) {
    if (!it?.pin) return;
    const has = pins.some((p) => p.key === it.pin!.key);
    const next = has ? pins.filter((p) => p.key !== it.pin!.key) : [it.pin, ...pins];
    setPins(next);
    localStorage.setItem("wisp.pins", JSON.stringify(next));
    flash(has ? "Unpinned" : "Pinned to the top");
  }

  const fileItem = (h: FileHit, rank: number): Item => ({
    key: `file:${h.path}`,
    title: h.name,
    subtitle: parentOf(h.path),
    badge: h.dir ? "Folder" : "File",
    iconKey: `path:${h.path}`,
    glyph: h.dir ? <Folder size={16} /> : <FileIcon size={16} />,
    rank,
    run: () => invoke("shelf_open", { path: h.path }).then(hide),
    folder: () => invoke("shelf_reveal", { path: h.path }).then(hide),
    shelf: () => invoke("shelf_add", { paths: [h.path] }).then(() => flash("Added to the shelf")),
    pin: { key: `file:${h.path}`, title: h.name, kind: "file", ref: h.path, dir: h.dir },
  });

  function used(key: string) {
    const next = { ...usage, [key]: (usage[key] ?? 0) + 1 };
    setUsage(next);
    localStorage.setItem("wisp.usage", JSON.stringify(next));
  }

  const items = useMemo<Item[]>(() => {
    const out: Item[] = [];
    const pinned = new Set(pins.map((p) => p.key));
    const boost = (key: string) => Math.min((usage[key] ?? 0) * 15, 150) + (pinned.has(key) ? 300 : 0);
    const empty = !q.trim();

    if (empty && !mode && !web) {
      for (const p of pins) {
        const base = { key: `pin:${p.key}`, title: p.title, badge: "Pinned", rank: 2000, pin: p };
        if (p.kind === "app") {
          out.push({
            ...base,
            iconKey: p.key,
            run: () => invoke("launcher_open_app", { id: p.ref, admin: false }).then(hide),
            admin: () => invoke("launcher_open_app", { id: p.ref, admin: true }).then(hide),
          });
        } else if (p.kind === "setting") {
          out.push({ ...base, glyph: <span className="glyph">⚙</span>, run: () => invoke("launcher_open_uri", { uri: p.ref }).then(hide) });
        } else {
          out.push({
            ...base,
            subtitle: parentOf(p.ref),
            iconKey: `path:${p.ref}`,
            glyph: p.dir ? <Folder size={16} /> : <FileIcon size={16} />,
            run: () => invoke("shelf_open", { path: p.ref }).then(hide),
            folder: () => invoke("shelf_reveal", { path: p.ref }).then(hide),
          });
        }
      }
    }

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
      if (!empty) out.push(...pluginItems(q, boost));
      if (!empty) {
        const s = Math.max(score(q, "Wisp settings") ?? -1, score(q, "Live wallpaper") ?? -1, score(q, "preferences") ?? -1);
        if (s >= 0) {
          out.push({
            key: "wisp-settings",
            title: "Wisp settings",
            subtitle: "Live wallpaper, launcher hotkey",
            badge: "Wisp",
            glyph: <span className="glyph">⚙</span>,
            rank: s + 60,
            run: () => invoke("open_settings").then(hide),
          });
        }
      }
    }

    if (startMode && empty && !mode && !web) {
      // Start panel: every app, A to Z, under the pins.
      [...apps]
        .sort((x, y) => x.name.localeCompare(y.name))
        .forEach((a, i) => {
          const key = `app:${a.id}`;
          if (pinned.has(key)) return;
          out.push({
            key,
            title: a.name,
            badge: "App",
            iconKey: key,
            rank: 1000 - i * 0.001,
            run: () => invoke("launcher_open_app", { id: a.id, admin: false }).then(hide),
            admin: () => invoke("launcher_open_app", { id: a.id, admin: true }).then(hide),
            folder: hasFolder(a.id) ? () => invoke("launcher_app_folder", { id: a.id }).then(hide) : undefined,
            pin: { key, title: a.name, kind: "app", ref: a.id },
          });
        });
      return out.sort((x, y) => y.rank - x.rank);
    }

    if (!mode || mode === "a") {
      for (const a of apps) {
        const key = `app:${a.id}`;
        const s = empty ? (usage[key] && !pinned.has(key) ? 100 : null) : score(q, a.name);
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
          pin: { key, title: a.name, kind: "app", ref: a.id },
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
          pin: { key: `set:${uri}`, title: name, kind: "setting", ref: uri },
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
      if (!files || files.state === "building") {
        out.push({
          key: "files-building",
          title: files ? "Indexing your folders… (first time only)" : "Searching…",
          subtitle: "Desktop, Documents, Downloads, Pictures, Music, Videos",
          badge: "Files",
          glyph: <Folder size={16} />,
          rank: 0,
          run: () => {},
        });
      } else if (empty) {
        out.push({
          key: "files-hint",
          title: `Type to search ${files.count.toLocaleString()} files and folders`,
          subtitle: "Desktop, Documents, Downloads, Pictures, Music, Videos",
          badge: "Files",
          glyph: <Folder size={16} />,
          rank: 0,
          run: () => {},
        });
      } else {
        files.hits.forEach((h, i) => out.push(fileItem(h, 1000 - i + boost(`file:${h.path}`))));
        if (!files.hits.length) {
          out.push({ key: "files-none", title: "No files match", badge: "Files", glyph: <Folder size={16} />, rank: 0, run: () => {} });
        }
      }
    } else if (!mode && files?.state === "ready") {
      files.hits.forEach((h, i) => out.push(fileItem(h, 200 - i + boost(`file:${h.path}`))));
    }

    return out.sort((x, y) => y.rank - x.rank).slice(0, MAX_RESULTS);
  }, [q, mode, web, apps, wins, clips, usage, pins, files, startMode, plugins]);

  // Keep the selection in range and in view.
  useEffect(() => setSel(0), [query]);
  useEffect(() => {
    list.current?.children[sel]?.scrollIntoView({ block: "nearest" });
  }, [sel]);

  // Start grid icons (pins + group apps).
  useEffect(() => {
    if (!startMode) return;
    const keys = gridIconKeys(pins, groups).filter((k) => !(k in icons));
    if (!keys.length) return;
    invoke<Record<string, string>>("launcher_icons", { keys }).then((found) =>
      setIcons((old) => {
        const next = { ...old };
        for (const k of keys) next[k] = found[k] ?? "";
        return next;
      }),
    );
  }, [startMode, pins, groups, icons]);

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

  /** Plugins whose keyword starts the query ("yt cats") or whose name matches. */
  function pluginItems(text: string, boost: (key: string) => number): Item[] {
    const out: Item[] = [];
    const [, first = "", rest] = text.trimStart().match(/^(\S+)(?:\s+([\s\S]*))?$/) ?? [];
    const openFolder = () => invoke("plugins_open_folder").then(hide).catch((e) => flash(String(e)));
    const runPlugin = (p: PluginEntry, query: string) =>
      invoke("plugins_run", { id: p.id, query })
        .then(hide)
        .catch((e) => flash(String(e)));
    for (const p of plugins) {
      const key = `plugin:${p.id}`;
      const base = {
        key,
        badge: "Plugin",
        image: p.icon ?? undefined,
        glyph: <Puzzle size={16} />,
        confirm: p.confirm,
      };
      if (p.error) {
        const s = score(text, p.name);
        if (s !== null) {
          out.push({ ...base, title: p.name, subtitle: `Can't load: ${p.error}`, rank: s - 40, confirm: false, run: openFolder, hint: "↵ Open folder" });
        }
        continue;
      }
      if (p.keyword && first.toLowerCase() === p.keyword && (rest !== undefined || !p.takesQuery)) {
        const arg = (rest ?? "").trim();
        out.push({
          ...base,
          title: arg ? `${p.name}: ${arg}` : p.name,
          subtitle: p.takesQuery && !arg ? `Type what comes after “${p.keyword} ”` : p.description ?? undefined,
          rank: 4500,
          run: () => (p.takesQuery && !arg ? setQuery(`${p.keyword} `) : runPlugin(p, arg)),
        });
        continue;
      }
      const s = Math.max(score(text, p.name) ?? -1, p.keyword ? (score(text, p.keyword) ?? -1) - 20 : -1);
      if (s < 0) continue;
      // Needs text: Enter fills in the keyword instead of running it empty.
      const fill = p.takesQuery && p.keyword;
      out.push({
        ...base,
        title: p.name,
        subtitle: p.description ?? (p.keyword ? `Keyword: ${p.keyword}` : undefined),
        rank: s + boost(key),
        confirm: fill ? false : p.confirm,
        hint: fill ? `↵ Type ${p.keyword} …` : undefined,
        run: () => (fill ? setQuery(`${p.keyword} `) : runPlugin(p, "")),
      });
    }
    const s = Math.max(score(text, "Wisp plugins") ?? -1, score(text, "plugins folder") ?? -1);
    if (s >= 0) {
      out.push({
        key: "plugins-folder",
        title: "Wisp plugins folder",
        subtitle: "Add your own launcher commands",
        badge: "Wisp",
        glyph: <Puzzle size={16} />,
        rank: s + 40,
        run: openFolder,
      });
    }
    return out;
  }

  function quickItem(a: Quick): Item {
    switch (a.kind) {
      case "hotkey":
        return {
          key: "q:hotkey",
          title: `Set the launcher hotkey to ${a.combo}`,
          subtitle: `Now: ${hotkey}`,
          badge: "Wisp",
          glyph: <span className="glyph">⌨</span>,
          rank: 3000,
          keepOpen: true,
          run: () =>
            invoke<string>("launcher_set_hotkey", { combo: a.combo })
              .then((label) => {
                setHotkey(label);
                flash(`Hotkey is now ${label}`);
              })
              .catch((e) => flash(String(e))),
        };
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
    if (!it || performance.now() - shownAt.current < OPEN_GUARD_MS) return;
    // Filling a Start group: Enter / click adds the app instead of opening it.
    if (addingTo) {
      const key = it.pin?.kind === "app" ? it.pin.key : it.key;
      if (!key.startsWith("app:")) return flash("Only apps can go in a group");
      const g = groups.find((x) => x.id === addingTo);
      if (!g) return;
      const app = { id: key.slice(4), name: it.title };
      if (!g.apps.some((a) => a.id === app.id)) {
        const next = groups.map((x) => (x.id === addingTo ? { ...x, apps: [...x.apps, app] } : x));
        setGroups(next);
        saveGroups(next);
      }
      flash(`Added ${it.title} to ${g.name}`);
      return;
    }
    if (how === "run" && it.confirm && confirmKey !== it.key) {
      setConfirmKey(it.key);
      return;
    }
    const fn = how === "admin" ? it.admin : how === "folder" ? it.folder : it.run;
    // keepOpen actions (like changing the hotkey) report back in the footer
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
      if (e.repeat || e.nativeEvent.isComposing) return;
      activate(items[sel], e.ctrlKey ? "admin" : "run");
    } else if (e.key.toLowerCase() === "o" && e.ctrlKey) {
      e.preventDefault();
      activate(items[sel], "folder");
    } else if (e.key.toLowerCase() === "p" && e.ctrlKey) {
      e.preventDefault();
      togglePin(items[sel]);
    } else if (e.key.toLowerCase() === "s" && e.ctrlKey) {
      e.preventDefault();
      items[sel]?.shelf?.();
    } else if (e.key === "Escape") {
      e.preventDefault();
      if (query) setQuery("");
      else if (addingTo) setAddingTo(null);
      else if (showAll) setShowAll(false);
      else hide();
    }
  }

  const startGrid = startMode && !query && !showAll && !addingTo;
  const cur = startGrid ? undefined : items[sel];
  const hints = cur
    ? [
        cur.hint ?? (cur.confirm && confirmKey === cur.key ? "↵ Confirm" : "↵ Open"),
        cur.admin && "Ctrl+↵ Admin",
        cur.folder && "Ctrl+O Folder",
        cur.shelf && "Ctrl+S Shelf",
        cur.pin && (pins.some((p) => p.key === cur.pin!.key) ? "Ctrl+P Unpin" : "Ctrl+P Pin"),
      ].filter(Boolean)
    : [];

  return (
    <div className={`lx-wrap${startMode ? " lx-start" : ""}`} onMouseDown={(e) => e.target === e.currentTarget && hide()}>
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
            placeholder={
              addingTo
                ? "Find an app to add…"
                : startMode
                  ? "Search apps, files, settings…"
                  : "Search apps, windows, settings… or type 15% of 80"
            }
            spellCheck={false}
            autoComplete="off"
            aria-label="Search"
            aria-controls="lx-results"
            aria-activedescendant={cur ? `lx-${sel}` : undefined}
          />
        </div>
        {addingTo && (
          <div className="sg-adding">
            <span>
              Adding apps to <strong>{groups.find((g) => g.id === addingTo)?.name}</strong>. Click an app or press Enter.
            </span>
            <button className="chip on" onClick={() => setAddingTo(null)}>
              Done
            </button>
          </div>
        )}
        {startGrid ? (
          <StartGrid
            pins={pins}
            groups={groups}
            setGroups={setGroups}
            icons={icons}
            launchPin={(p) => {
              if (performance.now() - shownAt.current < OPEN_GUARD_MS) return;
              const run =
                p.kind === "app"
                  ? invoke("launcher_open_app", { id: p.ref, admin: false })
                  : p.kind === "setting"
                    ? invoke("launcher_open_uri", { uri: p.ref })
                    : invoke("shelf_open", { path: p.ref });
              run.then(hide);
            }}
            launchApp={(a) => {
              if (performance.now() - shownAt.current < OPEN_GUARD_MS) return;
              used(`app:${a.id}`);
              invoke("launcher_open_app", { id: a.id, admin: false }).then(hide);
            }}
            addTo={(id) => {
              setAddingTo(id);
              input.current?.focus();
            }}
            showAll={() => {
              setShowAll(true);
              input.current?.focus();
            }}
          />
        ) : items.length > 0 && (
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
                  {it.pin && pins.some((p) => p.key === it.pin!.key) && (
                    <span className="lx-pin" aria-label="Pinned">
                      <Pin size={12} />
                    </span>
                  )}
                  <span className="lx-badge">{it.badge}</span>
                </li>
              );
            })}
          </ul>
        )}
        {startMode && !query && (
          <div className="lx-power" role="group" aria-label="Power">
            {(
              [
                ["lock", "Lock"],
                ["sleep", "Sleep"],
                ["restart", "Restart"],
                ["shutdown", "Shut down"],
              ] as const
            ).map(([action, label]) => (
              <button
                key={action}
                className={`lx-power-btn${powerConfirm === action ? " confirm" : ""}`}
                onClick={() => {
                  if (performance.now() - shownAt.current < OPEN_GUARD_MS) return;
                  if (action !== "lock" && powerConfirm !== action) return setPowerConfirm(action);
                  hide();
                  invoke("launcher_system", { action });
                }}
              >
                {powerConfirm === action ? `${label}? Click again` : label}
              </button>
            ))}
          </div>
        )}
        <div className="lx-foot">
          <span className="lx-hints">
            {notice ? (
              <span className="lx-notice">{notice}</span>
            ) : (
              hints.map((h) => <span key={h as string}>{h}</span>)
            )}
          </span>
          <span className="lx-prefix-help">
            {query ? "a: apps · f: files · w: windows · s: settings · c: clipboard · g web" : `${hotkey} opens this · Ctrl+P pins`}
          </span>
        </div>
      </div>
    </div>
  );
}
