import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Bluetooth, Gear, Grid, Hotspot, Leaf, Mic, MicOff, Moon, Plane, Speaker, SpeakerOff, Sun, Target, Wifi } from "./icons";

interface Controls {
  wifi: boolean | null;
  bluetooth: boolean | null;
  network: string | null;
  brightness: number | null;
  volume: number | null;
  muted: boolean;
  micMuted: boolean | null;
  powerMode: "efficiency" | "balanced" | "performance" | null;
}
interface SystemState {
  hotspot: boolean | null;
  airplane: boolean;
  btDevice: string | null;
  keyboard: [string, string] | null;
  energySaver: boolean | null;
}
interface TrayIcon {
  key: string;
  tip: string;
  icon: string | null;
}

const POWER: { id: NonNullable<Controls["powerMode"]>; label: string }[] = [
  { id: "efficiency", label: "Efficiency" },
  { id: "balanced", label: "Balanced" },
  { id: "performance", label: "Performance" },
];
const SLIDER_SAVE_MS = 60; // brightness/volume follow the slider without flooding WMI

/**
 * The Windows tray and quick settings, in the notch: tray app icons on top,
 * brightness and volume as tall sliders, tiles, and the power mode. Wi-Fi
 * and Bluetooth open their lists right here. Read when the tab opens.
 */
export default function ControlsTab({ active }: { active: boolean }) {
  const [c, setC] = useState<Controls | null>(null);
  const [sys, setSys] = useState<SystemState | null>(null);
  const [view, setView] = useState<"main" | "wifi" | "bt" | "tray">("main");
  const [error, setError] = useState<string | null>(null);
  const timers = useRef<Record<string, ReturnType<typeof setTimeout>>>({});

  const load = () => {
    invoke<Controls>("controls_state").then(setC).catch((e) => setError(String(e)));
    invoke<SystemState>("system_state").then(setSys).catch(() => {});
  };
  useEffect(() => {
    if (active) load();
    else setView("main");
  }, [active]);

  if (!c || !sys) return <div className="ctl-empty">Loading…</div>;

  const fail = (e: unknown) => {
    setError(String(e));
    load();
  };
  const run = (cmd: string, args: Record<string, unknown>, patch: Partial<Controls>) => {
    setError(null);
    setC({ ...c, ...patch });
    invoke(cmd, args).catch(fail);
  };
  const runSys = (cmd: string, args: Record<string, unknown>, patch: Partial<SystemState>) => {
    setError(null);
    setSys({ ...sys, ...patch });
    invoke(cmd, args).then(load).catch(fail);
  };
  const open = (page: string) => invoke("system_open", { page }).catch(fail);
  const slide = (key: "brightness" | "volume", cmd: string, args: Record<string, unknown>, patch: Partial<Controls>) => {
    setC({ ...c, ...patch });
    clearTimeout(timers.current[key]);
    timers.current[key] = setTimeout(() => invoke(cmd, args).catch((e) => setError(String(e))), SLIDER_SAVE_MS);
  };

  if (view === "wifi") {
    return (
      <WifiList
        on={!!c.wifi}
        toggle={() => run("controls_set_radio", { kind: "wifi", on: !c.wifi }, { wifi: !c.wifi })}
        back={() => {
          setView("main");
          load();
        }}
        settings={() => open("wifisettings")}
      />
    );
  }
  if (view === "bt") {
    return (
      <BtList
        on={!!c.bluetooth}
        toggle={() => run("controls_set_radio", { kind: "bluetooth", on: !c.bluetooth }, { bluetooth: !c.bluetooth })}
        back={() => {
          setView("main");
          load();
        }}
        settings={() => open("bluetooth")}
      />
    );
  }

  if (view === "tray") return <TrayPanel back={() => setView("main")} />;

  const volume = c.muted ? 0 : Math.round((c.volume ?? 0) * 100);
  return (
    <div className="sys">
      <div className="sys-mid">
        <VSlider
          label="Brightness"
          value={c.brightness ?? 0}
          disabled={c.brightness === null}
          icon={<Sun size={16} />}
          onChange={(level) => slide("brightness", "controls_set_brightness", { level }, { brightness: level })}
        />
        <VSlider
          label="Volume"
          value={volume}
          disabled={c.volume === null}
          icon={volume === 0 ? <SpeakerOff size={16} /> : <Speaker size={16} />}
          onChange={(v) => slide("volume", "controls_set_volume", { level: v / 100 }, { volume: v / 100, muted: false })}
        />
        <div className="sys-tiles">
          <Tile
            on={!!c.wifi}
            disabled={c.wifi === null}
            icon={<Wifi size={16} />}
            label="Wi-Fi"
            sub={c.wifi ? c.network ?? "On" : "Off"}
            onClick={() => run("controls_set_radio", { kind: "wifi", on: !c.wifi }, { wifi: !c.wifi })}
            more={() => setView("wifi")}
            moreLabel="Wi-Fi networks"
          />
          <Tile
            on={!!c.bluetooth}
            disabled={c.bluetooth === null}
            icon={<Bluetooth size={16} />}
            label="Bluetooth"
            sub={c.bluetooth ? sys.btDevice ?? "On" : "Off"}
            onClick={() => run("controls_set_radio", { kind: "bluetooth", on: !c.bluetooth }, { bluetooth: !c.bluetooth })}
            more={() => setView("bt")}
            moreLabel="Bluetooth devices"
          />
          <Tile
            on={!!sys.hotspot}
            disabled={sys.hotspot === null}
            icon={<Hotspot size={16} />}
            label="Hotspot"
            sub={sys.hotspot ? "On" : "Off"}
            onClick={() => runSys("system_set_hotspot", { on: !sys.hotspot }, { hotspot: !sys.hotspot })}
          />
          <Tile
            on={sys.airplane}
            disabled={false}
            icon={<Plane size={16} />}
            label="Airplane"
            sub={sys.airplane ? "On" : "Off"}
            onClick={() => runSys("system_set_airplane", { on: !sys.airplane }, { airplane: !sys.airplane })}
          />
          <Tile
            on={!!sys.energySaver}
            disabled={false}
            icon={<Leaf size={16} />}
            label="Energy saver"
            sub={sys.energySaver ? "On" : "Off"}
            hint="Opens Windows' switch"
            onClick={() => open("energysaver")}
          />
          <Tile on={false} disabled={false} icon={<Moon size={16} />} label="Night light" sub="Settings" hint="Opens Windows' switch" onClick={() => open("nightlight")} />
          <Tile on={false} disabled={false} icon={<Target size={16} />} label="Focus" sub="Settings" hint="Opens Windows' switch" onClick={() => open("focus")} />
          <Tile
            on={c.micMuted === true}
            warn
            disabled={c.micMuted === null}
            icon={c.micMuted ? <MicOff size={16} /> : <Mic size={16} />}
            label="Mic"
            sub={c.micMuted === null ? "None" : c.micMuted ? "Muted" : "On"}
            onClick={() => run("controls_set_mute", { device: "mic", muted: !c.micMuted }, { micMuted: !c.micMuted })}
          />
        </div>
      </div>
      <div className="sys-foot">
        <div className="sys-power" role="radiogroup" aria-label="Power mode">
          {POWER.map((p) => (
            <button
              key={p.id}
              role="radio"
              aria-checked={c.powerMode === p.id}
              className={c.powerMode === p.id ? "on" : undefined}
              disabled={c.powerMode === null}
              onClick={() => run("controls_set_power_mode", { mode: p.id }, { powerMode: p.id })}
            >
              {p.label}
            </button>
          ))}
        </div>
        <button className="sys-gear" aria-label="Tray apps" title="Tray apps" onClick={() => setView("tray")}>
          <Grid size={15} />
        </button>
        <button className="sys-gear" aria-label="Windows Settings" title="Windows Settings" onClick={() => open("settings")}>
          <Gear size={15} />
        </button>
      </div>
      {error && (
        <p className="sys-error" role="status">
          {error}
        </p>
      )}
    </div>
  );
}

/** A tall slider that fills from the bottom (drag, scroll or arrow keys). */
function VSlider({ label, value, disabled, icon, onChange }: { label: string; value: number; disabled: boolean; icon: ReactNode; onChange: (v: number) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const clamp = (v: number) => Math.max(0, Math.min(100, Math.round(v)));
  const at = (y: number) => {
    const r = ref.current!.getBoundingClientRect();
    onChange(clamp(((r.bottom - y) / r.height) * 100));
  };
  return (
    <div
      ref={ref}
      className={`vs${disabled ? " disabled" : ""}`}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={value}
      aria-valuetext={`${value}%`}
      aria-disabled={disabled}
      title={`${label} ${value}%`}
      onPointerDown={(e) => {
        if (disabled) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        at(e.clientY);
      }}
      onPointerMove={(e) => e.currentTarget.hasPointerCapture(e.pointerId) && at(e.clientY)}
      onWheel={(e) => !disabled && onChange(clamp(value - Math.sign(e.deltaY) * 5))}
      onKeyDown={(e) => {
        if (disabled) return;
        const step = { ArrowUp: 5, ArrowRight: 5, ArrowDown: -5, ArrowLeft: -5, PageUp: 20, PageDown: -20 }[e.key];
        if (step) {
          e.preventDefault();
          onChange(clamp(value + step));
        } else if (e.key === "Home" || e.key === "End") {
          e.preventDefault();
          onChange(e.key === "Home" ? 0 : 100);
        }
      }}
    >
      <div className="vs-fill" style={{ height: `${value}%` }} />
      <span className="vs-icon">{icon}</span>
    </div>
  );
}

/** Your tray app icons (real clicks and menus), out of the way until asked for. */
function TrayPanel({ back }: { back: () => void }) {
  const [icons, setIcons] = useState<TrayIcon[] | null>(null);
  useEffect(() => {
    const load = () => invoke<TrayIcon[]>("notch_tray").then(setIcons).catch(() => setIcons([]));
    load();
    const un = listen("notch-tray", load);
    return () => {
      un.then((f) => f());
    };
  }, []);
  const click = (e: React.MouseEvent, key: string, button: "left" | "right" | "double") => {
    e.preventDefault();
    const dpr = window.devicePixelRatio || 1;
    invoke("notch_tray_click", { key, button, x: Math.round(e.screenX * dpr), y: Math.round(e.screenY * dpr) });
  };
  return (
    <div className="sys">
      <div className="sys-list-head">
        <button className="sys-back" onClick={back} aria-label="Back">
          <Chevron back />
          <span>Tray apps</span>
        </button>
      </div>
      <div className="sys-tray-grid" role="group" aria-label="Tray apps">
        {icons?.map((t) => (
          <button
            key={t.key}
            className="sys-tray-ico"
            title={t.tip}
            aria-label={t.tip || "Tray app"}
            onClick={(e) => click(e, t.key, "left")}
            onDoubleClick={(e) => click(e, t.key, "double")}
            onContextMenu={(e) => click(e, t.key, "right")}
          >
            {t.icon ? <img src={t.icon} alt="" draggable={false} /> : <span className="sys-tray-dot" />}
          </button>
        ))}
        {icons?.length === 0 && <span className="sys-muted">Tray apps show up here</span>}
      </div>
      <p className="sys-muted small">Click for the app, right-click for its menu.</p>
    </div>
  );
}

function Tile({
  on,
  warn,
  disabled,
  icon,
  label,
  sub,
  hint,
  onClick,
  more,
  moreLabel,
}: {
  on: boolean;
  warn?: boolean;
  disabled: boolean;
  icon: ReactNode;
  label: string;
  sub: string;
  hint?: string;
  onClick: () => void;
  more?: () => void;
  moreLabel?: string;
}) {
  return (
    <div className={`sys-tile${on ? (warn ? " warn" : " on") : ""}`}>
      <button className="sys-tile-main" aria-pressed={on} title={hint ?? label} disabled={disabled} onClick={onClick}>
        <span className="sys-tile-icon">{icon}</span>
        <span className="sys-tile-text">
          <span className="sys-tile-label">{label}</span>
          <span className="sys-tile-sub">{sub}</span>
        </span>
      </button>
      {more && (
        <button className="sys-tile-more" aria-label={moreLabel} title={moreLabel} disabled={disabled} onClick={more}>
          <Chevron />
        </button>
      )}
    </div>
  );
}

const Chevron = ({ back }: { back?: boolean }) => (
  <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
    <path d={back ? "M7.5 2.5 4 6l3.5 3.5" : "M4.5 2.5 8 6l-3.5 3.5"} fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
  </svg>
);

function ListHead({ title, on, toggle, back }: { title: string; on: boolean; toggle: () => void; back: () => void }) {
  return (
    <div className="sys-list-head">
      <button className="sys-back" onClick={back} aria-label="Back">
        <Chevron back />
        <span>{title}</span>
      </button>
      <button className={`sys-switch${on ? " on" : ""}`} role="switch" aria-checked={on} aria-label={title} onClick={toggle}>
        <span />
      </button>
    </div>
  );
}

// ---------- Wi-Fi list ----------

interface Network {
  ssid: string;
  signal: number;
  secure: boolean;
  connected: boolean;
  saved: boolean;
}

const Bars = ({ q }: { q: number }) => (
  <svg width="16" height="14" viewBox="0 0 16 14" aria-hidden="true">
    {[0, 1, 2, 3].map((i) => (
      <rect key={i} x={1 + i * 4} y={11 - i * 3} width="3" height={3 + i * 3} rx="1" fill="currentColor" opacity={q > i * 25 ? 1 : 0.25} />
    ))}
  </svg>
);

function WifiList({ on, toggle, back, settings }: { on: boolean; toggle: () => void; back: () => void; settings: () => void }) {
  const [nets, setNets] = useState<Network[] | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = (scan: boolean) =>
    invoke<Network[]>("wifi_networks", { scan })
      .then(setNets)
      .catch((e) => setError(String(e)));
  useEffect(() => {
    if (!on) return setNets([]);
    load(true);
    const t = setTimeout(() => load(false), 3500); // the scan's results arrive a moment later
    return () => clearTimeout(t);
  }, [on]);

  const connect = (n: Network) => {
    setBusy(n.ssid);
    setError(null);
    invoke("wifi_connect", { ssid: n.ssid, password: password || null })
      .then(() => setTimeout(() => load(false).then(() => setBusy(null)), 2500))
      .catch((e) => {
        setError(String(e));
        setBusy(null);
      });
  };
  const disconnect = () => {
    setBusy("…");
    invoke("wifi_disconnect")
      .then(() => setTimeout(() => load(false).then(() => setBusy(null)), 1200))
      .catch((e) => {
        setError(String(e));
        setBusy(null);
      });
  };

  return (
    <div className="sys-list">
      <ListHead title="Wi-Fi" on={on} toggle={toggle} back={back} />
      <ul className="sys-list-items">
        {!on && <li className="sys-muted sys-list-note">Wi-Fi is off</li>}
        {on && nets === null && <li className="sys-muted sys-list-note">Looking for networks…</li>}
        {on &&
          nets?.map((n) => {
            const open = picked === n.ssid;
            return (
              <li key={n.ssid} className={`sys-row${open ? " open" : ""}${n.connected ? " connected" : ""}`}>
                <button className="sys-row-main" onClick={() => setPicked(open ? null : n.ssid)} aria-expanded={open}>
                  <Bars q={n.signal} />
                  <span className="sys-row-text">
                    <span className="sys-row-name">{n.ssid}</span>
                    <span className="sys-row-sub">
                      {busy === n.ssid ? "Connecting…" : n.connected ? (n.secure ? "Connected, secured" : "Connected") : n.secure ? "Secured" : "Open"}
                    </span>
                  </span>
                </button>
                {open && (
                  <div className="sys-row-actions">
                    {n.connected ? (
                      <button className="sys-btn" onClick={disconnect} disabled={!!busy}>
                        Disconnect
                      </button>
                    ) : (
                      <form
                        className="sys-connect"
                        onSubmit={(e) => {
                          e.preventDefault();
                          connect(n);
                        }}
                      >
                        {n.secure && !n.saved && (
                          <input
                            type="password"
                            value={password}
                            onChange={(e) => setPassword(e.target.value)}
                            placeholder="Network password"
                            aria-label={`Password for ${n.ssid}`}
                            autoFocus
                          />
                        )}
                        <button className="sys-btn primary" disabled={!!busy || (n.secure && !n.saved && password.length < 8)}>
                          Connect
                        </button>
                      </form>
                    )}
                  </div>
                )}
              </li>
            );
          })}
      </ul>
      <div className="sys-list-foot">
        {error ? <span className="sys-error-inline">{error}</span> : <span />}
        <button className="sys-link" onClick={settings}>
          More Wi-Fi settings
        </button>
      </div>
    </div>
  );
}

// ---------- Bluetooth list ----------

interface BtDevice {
  name: string;
  connected: boolean;
}

function BtList({ on, toggle, back, settings }: { on: boolean; toggle: () => void; back: () => void; settings: () => void }) {
  const [devices, setDevices] = useState<BtDevice[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!on) return setDevices([]);
    invoke<BtDevice[]>("bt_devices").then(setDevices).catch((e) => setError(String(e)));
  }, [on]);
  return (
    <div className="sys-list">
      <ListHead title="Bluetooth" on={on} toggle={toggle} back={back} />
      <ul className="sys-list-items">
        {!on && <li className="sys-muted sys-list-note">Bluetooth is off</li>}
        {on && devices === null && <li className="sys-muted sys-list-note">Loading devices…</li>}
        {on && devices?.length === 0 && <li className="sys-muted sys-list-note">No paired devices</li>}
        {on &&
          devices?.map((d) => (
            <li key={d.name} className={`sys-row${d.connected ? " connected" : ""}`}>
              <button className="sys-row-main" onClick={settings} title="Connect or disconnect in Bluetooth settings">
                <Bluetooth size={15} />
                <span className="sys-row-text">
                  <span className="sys-row-name">{d.name}</span>
                  <span className="sys-row-sub">{d.connected ? "Connected" : "Not connected"}</span>
                </span>
              </button>
            </li>
          ))}
      </ul>
      <div className="sys-list-foot">
        {error ? <span className="sys-error-inline">{error}</span> : <span className="sys-muted">Windows only lets its own settings connect devices.</span>}
        <button className="sys-link" onClick={settings}>
          Bluetooth settings
        </button>
      </div>
    </div>
  );
}
