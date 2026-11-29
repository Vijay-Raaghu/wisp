import { useEffect, useRef, useState } from "react";
import { Close, FileIcon, Folder, Plus } from "../icons";

export interface StartApp {
  id: string; // launcher (AppsFolder) id
  name: string;
}
export interface StartGroup {
  id: string;
  name: string;
  apps: StartApp[];
}
export interface GridPin {
  key: string;
  title: string;
  kind: "app" | "setting" | "file";
  ref: string;
  dir?: boolean;
}

export const GROUPS_KEY = "wisp.start.groups";

export function loadGroups(): StartGroup[] {
  try {
    return JSON.parse(localStorage.getItem(GROUPS_KEY) ?? "[]");
  } catch {
    return [];
  }
}

export function saveGroups(g: StartGroup[]) {
  localStorage.setItem(GROUPS_KEY, JSON.stringify(g));
}

/** Icon keys the grid wants (pins and every app in every group). */
export function gridIconKeys(pins: GridPin[], groups: StartGroup[]) {
  return [
    ...pins.map((p) => (p.kind === "app" ? p.key : p.kind === "file" ? `path:${p.ref}` : "")),
    ...groups.flatMap((g) => g.apps.map((a) => `app:${a.id}`)),
  ].filter(Boolean);
}

/**
 * Start panel home: Pinned + the user's own groups, as tiles.
 * Groups are created, renamed, filled and emptied right here.
 */
export default function StartGrid({
  pins,
  groups,
  setGroups,
  icons,
  launchPin,
  launchApp,
  addTo,
  showAll,
}: {
  pins: GridPin[];
  groups: StartGroup[];
  setGroups: (g: StartGroup[]) => void;
  icons: Record<string, string>;
  launchPin: (p: GridPin) => void;
  launchApp: (a: StartApp) => void;
  addTo: (groupId: string) => void;
  showAll: () => void;
}) {
  const [renaming, setRenaming] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [deleting, setDeleting] = useState<string | null>(null);
  const renameInput = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (renaming) renameInput.current?.select();
  }, [renaming]);

  const update = (next: StartGroup[]) => {
    setGroups(next);
    saveGroups(next);
  };

  function newGroup() {
    const g: StartGroup = { id: String(Date.now()), name: "New group", apps: [] };
    update([...groups, g]);
    setName(g.name);
    setRenaming(g.id);
  }

  function finishRename() {
    if (!renaming) return;
    const n = name.trim() || "Untitled";
    update(groups.map((g) => (g.id === renaming ? { ...g, name: n } : g)));
    setRenaming(null);
  }

  const pinIcon = (p: GridPin) =>
    p.kind === "app" ? icons[p.key] : p.kind === "file" ? icons[`path:${p.ref}`] : undefined;

  return (
    <div className="sg">
      {pins.length > 0 && (
        <section className="sg-sec" aria-label="Pinned">
          <h3 className="sg-title">Pinned</h3>
          <ul className="sg-grid">
            {pins.map((p) => {
              const icon = pinIcon(p);
              return (
                <li key={p.key}>
                  <button className="sg-tile" onClick={() => launchPin(p)} title={p.title}>
                    <span className="sg-icon">
                      {icon ? (
                        <img src={icon} alt="" draggable={false} />
                      ) : p.kind === "setting" ? (
                        <span className="glyph">⚙</span>
                      ) : p.dir ? (
                        <Folder size={20} />
                      ) : (
                        <FileIcon size={20} />
                      )}
                    </span>
                    <span className="sg-name">{p.title}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        </section>
      )}

      {groups.map((g) => (
        <section key={g.id} className="sg-sec" aria-label={g.name}>
          <div className="sg-head">
            {renaming === g.id ? (
              <input
                ref={renameInput}
                className="sg-rename"
                value={name}
                aria-label="Group name"
                onChange={(e) => setName(e.target.value)}
                onBlur={finishRename}
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (e.key === "Enter") finishRename();
                  if (e.key === "Escape") setRenaming(null);
                }}
              />
            ) : (
              <h3 className="sg-title" onDoubleClick={() => (setName(g.name), setRenaming(g.id))}>
                {g.name}
              </h3>
            )}
            <div className="sg-head-actions">
              <button className="mini" onClick={() => addTo(g.id)}>
                <Plus size={12} /> Add apps
              </button>
              <button className="mini" onClick={() => (setName(g.name), setRenaming(g.id))}>
                Rename
              </button>
              <button
                className={`mini${deleting === g.id ? " danger" : ""}`}
                onBlur={() => setDeleting(null)}
                onClick={() => {
                  if (deleting !== g.id) return setDeleting(g.id);
                  update(groups.filter((x) => x.id !== g.id));
                  setDeleting(null);
                }}
              >
                {deleting === g.id ? "Delete group?" : "Delete"}
              </button>
            </div>
          </div>
          {g.apps.length === 0 ? (
            <button className="sg-empty" onClick={() => addTo(g.id)}>
              Empty group. Add apps
            </button>
          ) : (
            <ul className="sg-grid">
              {g.apps.map((a) => {
                const icon = icons[`app:${a.id}`];
                return (
                  <li key={a.id} className="sg-cell">
                    <button className="sg-tile" onClick={() => launchApp(a)} title={a.name}>
                      <span className="sg-icon">{icon ? <img src={icon} alt="" draggable={false} /> : <span className="glyph">·</span>}</span>
                      <span className="sg-name">{a.name}</span>
                    </button>
                    <button
                      className="sg-remove"
                      aria-label={`Remove ${a.name} from ${g.name}`}
                      title="Remove from group"
                      onClick={() => update(groups.map((x) => (x.id === g.id ? { ...x, apps: x.apps.filter((y) => y.id !== a.id) } : x)))}
                    >
                      <Close size={10} />
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      ))}

      <div className="sg-actions">
        <button className="chip" onClick={newGroup}>
          <Plus size={12} /> New group
        </button>
        <button className="chip" onClick={showAll}>
          All apps
        </button>
      </div>
      {pins.length === 0 && groups.length === 0 && (
        <p className="sg-hint">Make a group for your apps (games, study, editing…) or pin things with Ctrl+P while searching.</p>
      )}
    </div>
  );
}
