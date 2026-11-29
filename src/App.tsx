import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { COLLAPSED, EXPANDED, reducedMotion, setRegion, takeFocus } from "./notch";
import { format, remainingOf, useTimer, type Timer } from "./timer";
import { Clip, Cup, Home as HomeIcon, Note } from "./icons";
import Home from "./Home";
import ClipboardTab from "./ClipboardTab";
import NotesTab from "./NotesTab";
import "./App.css";

const CLOSE_DELAY = 200; // ms grace before collapsing, so brushing the edge doesn't flicker

type Tab = "home" | "clipboard" | "notes";
const TABS: { id: Tab; label: string; Icon: typeof HomeIcon }[] = [
  { id: "home", label: "Home", Icon: HomeIcon },
  { id: "clipboard", label: "Clipboard", Icon: Clip },
  { id: "notes", label: "Notes", Icon: Note },
];

/** True while the user is typing in the notch: don't collapse under them. */
const typing = () => document.hasFocus() && !!document.activeElement?.matches("input, textarea");

export default function App() {
  const [open, setOpen] = useState(false);
  const [visible, setVisible] = useState(true);
  const [coffee, setCoffee] = useState(false);
  const [tab, setTab] = useState<Tab>("home");
  const openRef = useRef(false);
  const hovering = useRef(false);
  const closeTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const timer = useTimer(visible);

  useEffect(() => {
    const un = listen<boolean>("notch-visible", (e) => setVisible(e.payload));
    const noMenu = (e: MouseEvent) => e.preventDefault();
    const onBlur = () => {
      if (!hovering.current) collapse(0);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") collapse(0);
    };
    window.addEventListener("contextmenu", noMenu);
    window.addEventListener("blur", onBlur);
    window.addEventListener("keydown", onKey);
    return () => {
      un.then((f) => f());
      window.removeEventListener("contextmenu", noMenu);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("keydown", onKey);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function expand() {
    hovering.current = true;
    clearTimeout(closeTimer.current);
    if (openRef.current) return;
    openRef.current = true;
    await setRegion(EXPANDED); // grow the hit area first, then animate
    if (openRef.current) setOpen(true);
    timer.acknowledge();
  }

  function collapse(delay: number) {
    clearTimeout(closeTimer.current);
    closeTimer.current = setTimeout(() => {
      if (!openRef.current) return;
      openRef.current = false;
      setOpen(false);
      (document.activeElement as HTMLElement | null)?.blur();
      takeFocus(false);
      if (reducedMotion()) setRegion(COLLAPSED); // no transition, so no transitionend
    }, delay);
  }

  function onLeave() {
    hovering.current = false;
    if (!typing()) collapse(CLOSE_DELAY);
  }

  function onTransitionEnd(e: React.TransitionEvent) {
    if (e.target === e.currentTarget && e.propertyName === "clip-path" && !openRef.current) {
      setRegion(COLLAPSED); // shrink the hit area once the shape has closed
    }
  }

  async function toggleCoffee() {
    const next = !coffee;
    await invoke("set_coffee", { on: next });
    setCoffee(next);
  }

  return (
    <div
      className={`notch${open ? " open" : ""}`}
      onMouseEnter={expand}
      onMouseLeave={onLeave}
      onTransitionEnd={onTransitionEnd}
    >
      <div className="strip">
        <nav className="tabs" aria-label="Notch sections" inert={!open}>
          {TABS.map(({ id, label, Icon }) => (
            <button
              key={id}
              className={`tab-btn${tab === id ? " on" : ""}`}
              aria-label={label}
              aria-current={tab === id ? "page" : undefined}
              title={label}
              onClick={() => setTab(id)}
            >
              <Icon size={15} />
            </button>
          ))}
        </nav>
        <Status timer={timer} coffee={coffee} />
        <span />
      </div>
      <div className="body" aria-hidden={!open} inert={!open}>
        {tab === "home" && <Home timer={timer} coffee={coffee} toggleCoffee={toggleCoffee} />}
        {tab === "clipboard" && <ClipboardTab active={open} />}
        {tab === "notes" && <NotesTab active={open} />}
      </div>
    </div>
  );
}

/** Center of the strip: the part that stays visible in the collapsed pill. */
function Status({ timer, coffee }: { timer: Timer; coffee: boolean }) {
  const { s } = timer;
  let right = "";
  if (s.status === "running" || s.status === "paused") right = format(remainingOf(s));
  if (s.status === "done") right = "Time's up";
  return (
    <div className="status">
      <span className="coffee-dot" aria-label={coffee ? "Coffee on" : undefined}>
        {coffee && <Cup size={14} />}
      </span>
      <span className={`strip-time${s.status === "paused" ? " paused" : ""}${s.status === "done" ? " done" : ""}`}>
        {s.pomodoro && s.status !== "idle" && s.status !== "done" && <span className={`phase ${s.phase}`} aria-hidden />}
        {right}
      </span>
    </div>
  );
}
