import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { BatteryIcon, Bluetooth, Gauge, Gear, Hotspot, Leaf, Mic, MicOff, Moon, Plane, Speaker, SpeakerOff, Sun, Target, Wifi } from "./icons";
import { useClock } from "./useClock";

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
interface Power {
  hasBattery: boolean;
  battery: number;
  charging: boolean;
}

const POWER: { id: NonNullable<Controls["powerMode"]>; label: string }[] = [
  { id: "efficiency", label: "Efficiency" },
  { id: "balanced", label: "Balanced" },
  { id: "performance", label: "Performance" },
];
const SLIDER_SAVE_MS = 60; // brightness/volume follow the slider without flooding WMI

/**
 * The Windows tray and quick settings, in the notch: tray icons (real clicks
 * and menus), keyboard language, Wi-Fi / volume / battery and the clock on
 * top, quick-settings tiles and sliders below. Read when the tab opens.
 */
export default function ControlsTab({ active, power }: { active: boolean; power: Power | null }) {
  const [c, setC] = useState<Controls | null>(null);
  const [sys, setSys] = useState<SystemState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const timers = useRef<Record<string, ReturnType<typeof setTimeout>>>({});

  const load = () => {
    invoke<Controls>("controls_state").then(setC).catch((e) => setError(String(e)));
    invoke<SystemState>("system_state").then(setSys).catch(() => {});
  };
  useEffect(() => {
    if (active) load();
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
  const nextPower = () => {
    const i = POWER.findIndex((p) => p.id === c.powerMode);
    const next = POWER[(i + 1) % POWER.length].id;
    run("controls_set_power_mode", { mode: next }, { powerMode: next });
  };
  const volume = Math.round((c.volume ?? 0) * 100);

  return (
    <div className="sys">
      <TrayRow c={c} sys={sys} power={power} active={active} />

      <div className="sys-tiles">
        <Tile
          on={!!c.wifi}
          disabled={c.wifi === null}
          icon={<Wifi size={16} />}
          label={c.wifi ? c.network ?? "Wi-Fi" : "Wi-Fi"}
          onClick={() => run("controls_set_radio", { kind: "wifi", on: !c.wifi }, { wifi: !c.wifi })}
          more={() => open("networks")}
          moreLabel="Wi-Fi networks"
        />
        <Tile
          on={!!c.bluetooth}
          disabled={c.bluetooth === null}
          icon={<Bluetooth size={16} />}
          label={c.bluetooth ? sys.btDevice ?? "Bluetooth" : "Bluetooth"}
          onClick={() => run("controls_set_radio", { kind: "bluetooth", on: !c.bluetooth }, { bluetooth: !c.bluetooth })}
          more={() => open("bluetooth")}
          moreLabel="Bluetooth devices"
        />
        <Tile
          on={!!sys.hotspot}
          disabled={sys.hotspot === null}
          icon={<Hotspot size={16} />}
          label="Hotspot"
          onClick={() => runSys("system_set_hotspot", { on: !sys.hotspot }, { hotspot: !sys.hotspot })}
        />
        <Tile
          on={sys.airplane}
          disabled={false}
          icon={<Plane size={16} />}
          label="Airplane mode"
          onClick={() => runSys("system_set_airplane", { on: !sys.airplane }, { airplane: !sys.airplane })}
        />
        <Tile
          on={!!sys.energySaver}
          disabled={false}
          icon={<Leaf size={16} />}
          label="Energy saver"
          hint="Opens Windows' switch"
          onClick={() => open("energysaver")}
        />
        <Tile on={false} disabled={false} icon={<Moon size={16} />} label="Night light" hint="Opens Windows' switch" onClick={() => open("nightlight")} />
        <Tile on={false} disabled={false} icon={<Target size={16} />} label="Focus" hint="Opens Windows' switch" onClick={() => open("focus")} />
        <Tile
          on={c.powerMode === "performance"}
          disabled={c.powerMode === null}
          icon={<Gauge size={16} />}
          label={POWER.find((p) => p.id === c.powerMode)?.label ?? "Power mode"}
          onClick={nextPower}
        />
      </div>

      <div className="sys-sliders">
        <label className="ctl-slider">
          <Sun size={15} />
          <input
            type="range"
            min={0}
            max={100}
            value={c.brightness ?? 0}
            disabled={c.brightness === null}
            aria-label="Brightness"
            onChange={(e) => {
              const level = Number(e.target.value);
              slide("brightness", "controls_set_brightness", { level }, { brightness: level });
            }}
          />
        </label>
        <div className="ctl-slider">
          <button
            className="ctl-mute"
            aria-label={c.muted ? "Unmute speakers" : "Mute speakers"}
            aria-pressed={c.muted}
            onClick={() => run("controls_set_mute", { device: "speakers", muted: !c.muted }, { muted: !c.muted })}
          >
            {c.muted || volume === 0 ? <SpeakerOff size={15} /> : <Speaker size={15} />}
          </button>
          <input
            type="range"
            min={0}
            max={100}
            value={c.muted ? 0 : volume}
            disabled={c.volume === null}
            aria-label="Volume"
            onChange={(e) => {
              const level = Number(e.target.value) / 100;
              slide("volume", "controls_set_volume", { level }, { volume: level, muted: false });
            }}
          />
        </div>
      </div>

      <div className="sys-foot">
        {power?.hasBattery && (
          <button className="sys-foot-btn" onClick={() => open("battery")} aria-label={`Battery ${power.battery}%, battery settings`}>
            <BatteryIcon level={power.battery} charging={power.charging} />
            {power.battery}%
          </button>
        )}
        <button
          className={`sys-foot-btn${c.micMuted ? " warn" : ""}`}
          disabled={c.micMuted === null}
          aria-pressed={!!c.micMuted}
          onClick={() => run("controls_set_mute", { device: "mic", muted: !c.micMuted }, { micMuted: !c.micMuted })}
        >
          {c.micMuted ? <MicOff size={14} /> : <Mic size={14} />}
          {c.micMuted ? "Mic off" : "Mic on"}
        </button>
        {error && (
          <span className="sys-error" role="status">
            {error}
          </span>
        )}
        <button className="sys-foot-btn icon" aria-label="Windows Settings" title="Settings" onClick={() => open("settings")}>
          <Gear size={15} />
        </button>
      </div>
    </div>
  );
}

/** Like the taskbar's corner: tray app icons, keyboard, status icons, clock. */
function TrayRow({ c, sys, power, active }: { c: Controls; sys: SystemState; power: Power | null; active: boolean }) {
  const [icons, setIcons] = useState<TrayIcon[]>([]);
  const now = useClock();
  useEffect(() => {
    if (!active) return;
    const load = () => invoke<TrayIcon[]>("notch_tray").then(setIcons).catch(() => {});
    load();
    const un = listen("notch-tray", load);
    return () => {
      un.then((f) => f());
    };
  }, [active]);

  const click = (e: React.MouseEvent, key: string, button: "left" | "right" | "double") => {
    e.preventDefault();
    const dpr = window.devicePixelRatio || 1;
    invoke("notch_tray_click", { key, button, x: Math.round(e.screenX * dpr), y: Math.round(e.screenY * dpr) });
  };

  return (
    <div className="sys-tray" role="group" aria-label="Tray">
      <div className="sys-tray-icons">
        {icons.map((t) => (
          <button
            key={t.key}
            className="sys-tray-ico"
            title={t.tip}
            aria-label={t.tip || "Tray icon"}
            onClick={(e) => click(e, t.key, "left")}
            onDoubleClick={(e) => click(e, t.key, "double")}
            onContextMenu={(e) => click(e, t.key, "right")}
          >
            {t.icon ? <img src={t.icon} alt="" draggable={false} /> : <span className="sys-tray-dot" />}
          </button>
        ))}
        {icons.length === 0 && <span className="sys-tray-empty">Tray icons appear here</span>}
      </div>
      {sys.keyboard && (
        <span className="sys-kb" title="Keyboard language">
          <span>{sys.keyboard[0]}</span>
          <span>{sys.keyboard[1]}</span>
        </span>
      )}
      <span className="sys-status" aria-hidden="true">
        {c.wifi ? <Wifi size={14} /> : null}
        {c.muted ? <SpeakerOff size={14} /> : <Speaker size={14} />}
        {power?.hasBattery && <BatteryIcon level={power.battery} charging={power.charging} />}
        {power?.hasBattery && <span>{power.battery}%</span>}
      </span>
      <span className="sys-clock">
        <span>{now.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}</span>
        <span>{now.toLocaleDateString("en-IN", { day: "2-digit", month: "2-digit", year: "numeric" }).replace(/\//g, "-")}</span>
      </span>
    </div>
  );
}

function Tile({
  on,
  disabled,
  icon,
  label,
  hint,
  onClick,
  more,
  moreLabel,
}: {
  on: boolean;
  disabled: boolean;
  icon: ReactNode;
  label: string;
  hint?: string;
  onClick: () => void;
  more?: () => void;
  moreLabel?: string;
}) {
  return (
    <div className="sys-tile-wrap">
      <div className={`sys-tile${on ? " on" : ""}${more ? " split" : ""}`}>
        <button className="sys-tile-main" aria-pressed={on} aria-label={label} title={hint ?? label} disabled={disabled} onClick={onClick}>
          {icon}
        </button>
        {more && (
          <button className="sys-tile-more" aria-label={moreLabel} title={moreLabel} disabled={disabled} onClick={more}>
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
              <path d="M3.5 2l3 3-3 3" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </button>
        )}
      </div>
      <span className="sys-tile-label">{label}</span>
    </div>
  );
}
