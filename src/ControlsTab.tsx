import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Bluetooth, Gauge, Mic, MicOff, Moon, Speaker, SpeakerOff, Sun, Tray, Wifi } from "./icons";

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

const POWER: { id: NonNullable<Controls["powerMode"]>; label: string }[] = [
  { id: "efficiency", label: "Efficiency" },
  { id: "balanced", label: "Balanced" },
  { id: "performance", label: "Performance" },
];
const SLIDER_SAVE_MS = 60; // brightness/volume follow the slider without flooding WMI

/** Quick controls: read when the tab opens, written when touched. */
export default function ControlsTab({ active }: { active: boolean }) {
  const [c, setC] = useState<Controls | null>(null);
  const [error, setError] = useState<string | null>(null);
  const timers = useRef<Record<string, ReturnType<typeof setTimeout>>>({});

  const load = () => invoke<Controls>("controls_state").then(setC).catch((e) => setError(String(e)));
  useEffect(() => {
    if (active) load();
  }, [active]);

  if (!c) return <div className="ctl-empty">Loading…</div>;

  const run = (cmd: string, args: Record<string, unknown>, patch: Partial<Controls>) => {
    setError(null);
    setC({ ...c, ...patch });
    invoke(cmd, args).catch((e) => {
      setError(String(e));
      load();
    });
  };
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
    <div className="ctl">
      <div className="ctl-tiles">
        <Tile
          on={!!c.wifi}
          disabled={c.wifi === null}
          icon={<Wifi size={16} />}
          label="Wi-Fi"
          sub={c.wifi === null ? "Not available" : c.wifi ? c.network ?? "On" : "Off"}
          onClick={() => run("controls_set_radio", { kind: "wifi", on: !c.wifi }, { wifi: !c.wifi, network: c.wifi ? null : c.network })}
        />
        <Tile
          on={!!c.bluetooth}
          disabled={c.bluetooth === null}
          icon={<Bluetooth size={16} />}
          label="Bluetooth"
          sub={c.bluetooth === null ? "Not available" : c.bluetooth ? "On" : "Off"}
          onClick={() => run("controls_set_radio", { kind: "bluetooth", on: !c.bluetooth }, { bluetooth: !c.bluetooth })}
        />
        <Tile
          on={c.micMuted === false}
          disabled={c.micMuted === null}
          icon={c.micMuted ? <MicOff size={16} /> : <Mic size={16} />}
          label="Microphone"
          sub={c.micMuted === null ? "None found" : c.micMuted ? "Muted" : "On"}
          onClick={() => run("controls_set_mute", { device: "mic", muted: !c.micMuted }, { micMuted: !c.micMuted })}
        />
        <Tile
          on={c.powerMode === "performance"}
          disabled={c.powerMode === null}
          icon={<Gauge size={16} />}
          label="Power mode"
          sub={POWER.find((p) => p.id === c.powerMode)?.label ?? "Not available"}
          onClick={nextPower}
        />
      </div>
      <div className="ctl-side">
        <section className="card ctl-sliders" aria-label="Brightness and volume">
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
        </section>
        <button className="ctl-more" onClick={() => invoke("dock_show_tray").catch((e) => setError(String(e)))}>
          <Tray size={14} />
          <span>Tray icons</span>
        </button>
        <button className="ctl-more" onClick={() => invoke("controls_open_quick_settings")}>
          <Moon size={14} />
          <span>Night light, Focus…</span>
        </button>
      </div>
      {error && (
        <p className="ctl-error" role="status">
          {error}
        </p>
      )}
    </div>
  );
}

function Tile({
  on,
  disabled,
  icon,
  label,
  sub,
  onClick,
}: {
  on: boolean;
  disabled: boolean;
  icon: ReactNode;
  label: string;
  sub: string;
  onClick: () => void;
}) {
  return (
    <button className={`ctl-tile${on ? " on" : ""}`} aria-pressed={on} disabled={disabled} onClick={onClick}>
      <span className="ctl-icon">{icon}</span>
      <span className="ctl-text">
        <span className="ctl-label">{label}</span>
        <span className="ctl-sub">{sub}</span>
      </span>
    </button>
  );
}
