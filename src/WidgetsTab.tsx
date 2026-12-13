import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useClock } from "./useClock";

interface Stats {
  cpuIdle: number;
  cpuTotal: number;
  memUsed: number;
  memTotal: number;
  netIn: number;
  netOut: number;
}
interface Sample {
  cpu: number; // 0..100
  mem: number; // 0..100
  down: number; // bytes/s
  up: number;
}
interface Weather {
  city: string;
  temp: number;
  code: number;
  high: number;
  low: number;
  at: number; // when fetched (ms)
}

const SAMPLE_MS = 1000; // only while this tab is open
const HISTORY = 40;
const WEATHER_MAX_AGE = 30 * 60_000;
const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/** Date, weather (only after you add a city) and a live system monitor. */
export default function WidgetsTab({ active }: { active: boolean }) {
  return (
    <div className="wg">
      <DateCard />
      <WeatherCard active={active} />
      <SystemCard active={active} />
      <ExtraCards active={active} />
    </div>
  );
}

// ---------- date ----------

/** ISO week number (weeks start on Monday). */
function isoWeek(d: Date) {
  const t = new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()));
  const day = t.getUTCDay() || 7;
  t.setUTCDate(t.getUTCDate() + 4 - day);
  const start = new Date(Date.UTC(t.getUTCFullYear(), 0, 1));
  return Math.ceil(((t.getTime() - start.getTime()) / 86_400_000 + 1) / 7);
}

function DateCard() {
  const now = useClock();
  const monday = new Date(now);
  monday.setDate(now.getDate() - ((now.getDay() + 6) % 7));
  const week = Array.from({ length: 7 }, (_, i) => {
    const d = new Date(monday);
    d.setDate(monday.getDate() + i);
    return d;
  });
  return (
    <section className="card wg-date" aria-label="Date">
      <div className="wg-date-head">
        <span className="wg-day">{now.getDate()}</span>
        <span className="wg-date-text">
          <span>{now.toLocaleDateString("en-IN", { weekday: "long" })}</span>
          <span className="wg-muted">
            {now.toLocaleDateString("en-IN", { month: "long" })} · Week {isoWeek(now)}
          </span>
        </span>
      </div>
      <ol className="wg-week">
        {week.map((d, i) => {
          const today = d.toDateString() === now.toDateString();
          return (
            <li key={i} className={today ? "today" : undefined} aria-current={today ? "date" : undefined}>
              <span>{DAYS[i][0]}</span>
              <span>{d.getDate()}</span>
            </li>
          );
        })}
      </ol>
    </section>
  );
}

// ---------- weather (Open-Meteo, only for a city you type) ----------

const CONDITIONS: [number, string][] = [
  [0, "Clear"],
  [2, "Partly cloudy"],
  [3, "Cloudy"],
  [48, "Fog"],
  [57, "Drizzle"],
  [67, "Rain"],
  [77, "Snow"],
  [82, "Showers"],
  [86, "Snow showers"],
  [99, "Thunderstorm"],
];
const condition = (code: number) => CONDITIONS.find(([max]) => code <= max)?.[1] ?? "—";

async function fetchWeather(city: string): Promise<Weather> {
  const geo = await fetch(`https://geocoding-api.open-meteo.com/v1/search?count=1&name=${encodeURIComponent(city)}`).then((r) => r.json());
  const place = geo.results?.[0];
  if (!place) throw new Error(`Couldn't find "${city}"`);
  const url =
    `https://api.open-meteo.com/v1/forecast?latitude=${place.latitude}&longitude=${place.longitude}` +
    `&current=temperature_2m,weather_code&daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto`;
  const f = await fetch(url).then((r) => r.json());
  return {
    city: place.name,
    temp: Math.round(f.current.temperature_2m),
    code: f.current.weather_code,
    high: Math.round(f.daily.temperature_2m_max[0]),
    low: Math.round(f.daily.temperature_2m_min[0]),
    at: Date.now(),
  };
}

function loadWeather(): Weather | null {
  try {
    return JSON.parse(localStorage.getItem("wisp.weather") ?? "null");
  } catch {
    return null;
  }
}

function WeatherCard({ active }: { active: boolean }) {
  const [city, setCity] = useState(() => localStorage.getItem("wisp.weather.city") ?? "");
  const [draft, setDraft] = useState("");
  const [w, setW] = useState<Weather | null>(loadWeather);
  const [error, setError] = useState<string | null>(null);

  const refresh = (name: string) =>
    fetchWeather(name)
      .then((next) => {
        setW(next);
        setError(null);
        localStorage.setItem("wisp.weather", JSON.stringify(next));
      })
      .catch((e) => setError(e instanceof Error ? e.message : "No connection"));

  useEffect(() => {
    if (active && city && (!w || Date.now() - w.at > WEATHER_MAX_AGE)) refresh(city);
  }, [active, city]);

  if (!city) {
    return (
      <section className="card wg-weather" aria-label="Weather">
        <form
          className="wg-city"
          onSubmit={(e) => {
            e.preventDefault();
            const name = draft.trim();
            if (!name) return;
            localStorage.setItem("wisp.weather.city", name);
            setCity(name);
          }}
        >
          <input value={draft} onChange={(e) => setDraft(e.target.value)} placeholder="Add a city for weather" aria-label="City for weather" />
        </form>
        <span className="wg-muted wg-small">Uses Open-Meteo; only the city name is sent.</span>
      </section>
    );
  }
  return (
    <section className="card wg-weather" aria-label="Weather">
      {w ? (
        <>
          <div className="wg-temp">
            <span className="wg-big">{w.temp}°</span>
            <span className="wg-date-text">
              <span>{condition(w.code)}</span>
              <span className="wg-muted">
                H {w.high}° · L {w.low}°
              </span>
            </span>
          </div>
          <button
            className="wg-muted wg-small wg-link"
            title="Change city"
            onClick={() => {
              localStorage.removeItem("wisp.weather.city");
              localStorage.removeItem("wisp.weather");
              setCity("");
              setW(null);
            }}
          >
            {w.city} · change
          </button>
        </>
      ) : (
        <span className="wg-muted">{error ?? "Loading weather…"}</span>
      )}
      {w && error && <span className="wg-muted wg-small">{error}</span>}
    </section>
  );
}

// ---------- system monitor ----------

const rate = (bps: number) =>
  bps >= 1_048_576 ? `${(bps / 1_048_576).toFixed(1)} MB/s` : bps >= 1024 ? `${Math.round(bps / 1024)} KB/s` : `${Math.round(bps)} B/s`;

function Spark({ values, max = 100 }: { values: number[]; max?: number }) {
  const top = Math.max(max, ...values, 1);
  // Newest sample at the right edge; the line grows in from the right.
  const offset = HISTORY - values.length;
  const pts = values.map((v, i) => `${((offset + i) / (HISTORY - 1)) * 100},${20 - (v / top) * 18}`).join(" ");
  return (
    <svg className="wg-spark" viewBox="0 0 100 20" preserveAspectRatio="none" aria-hidden="true">
      <polyline points={pts} />
    </svg>
  );
}

function SystemCard({ active }: { active: boolean }) {
  const [hist, setHist] = useState<Sample[]>([]);
  const prev = useRef<{ s: Stats; t: number } | null>(null);

  useEffect(() => {
    if (!active) {
      prev.current = null;
      return;
    }
    const tick = () =>
      invoke<Stats>("widgets_stats").then((s) => {
        const t = performance.now();
        const p = prev.current;
        prev.current = { s, t };
        if (!p) return;
        const dt = (t - p.t) / 1000;
        const total = s.cpuTotal - p.s.cpuTotal;
        const sample: Sample = {
          cpu: total > 0 ? Math.max(0, Math.min(100, (1 - (s.cpuIdle - p.s.cpuIdle) / total) * 100)) : 0,
          mem: (s.memUsed / s.memTotal) * 100,
          down: Math.max(0, (s.netIn - p.s.netIn) / dt),
          up: Math.max(0, (s.netOut - p.s.netOut) / dt),
        };
        setHist((h) => [...h.slice(-(HISTORY - 1)), sample]);
      });
    tick();
    const id = setInterval(tick, SAMPLE_MS);
    return () => clearInterval(id);
  }, [active]);

  const last = hist[hist.length - 1];
  const rows: { label: string; value: string; values: number[]; max?: number }[] = [
    { label: "CPU", value: last ? `${Math.round(last.cpu)}%` : "–", values: hist.map((h) => h.cpu) },
    { label: "RAM", value: last ? `${Math.round(last.mem)}%` : "–", values: hist.map((h) => h.mem) },
    { label: "↓", value: last ? rate(last.down) : "–", values: hist.map((h) => h.down), max: 1 },
    { label: "↑", value: last ? rate(last.up) : "–", values: hist.map((h) => h.up), max: 1 },
  ];
  return (
    <section className="card wg-sys" aria-label="System">
      {rows.map((r) => (
        <div key={r.label} className="wg-row">
          <span className="wg-label">{r.label}</span>
          <Spark values={r.values} max={r.max} />
          <span className="wg-value">{r.value}</span>
        </div>
      ))}
    </section>
  );
}

// ---------- storage, battery, temperature ----------

interface Drive {
  letter: string;
  label: string;
  free: number;
  total: number;
}
interface Extra {
  drives: Drive[];
  battery: {
    percent: number | null;
    charging: boolean;
    minutesLeft: number | null;
    minutesToFull: number | null;
    health: number | null;
    cycles: number | null;
  };
  temps: { gpu: number | null; gpuName: string | null; cpu: number | null };
}

const EXTRA_MS = 5000; // only while this tab is open
const gb = (b: number) => (b >= 1e12 ? `${(b / 1e12).toFixed(1)} TB` : `${Math.round(b / 1e9)} GB`);
const hm = (m: number) => (m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m} min`);
const heat = (c: number) => (c >= 85 ? " hot" : c >= 70 ? " warm" : "");

function ExtraCards({ active }: { active: boolean }) {
  const [x, setX] = useState<Extra | null>(null);
  useEffect(() => {
    if (!active) return;
    const load = () => invoke<Extra>("widgets_extra").then(setX).catch(() => {});
    load();
    const id = setInterval(load, EXTRA_MS);
    return () => clearInterval(id);
  }, [active]);
  if (!x) return null;
  const b = x.battery;
  return (
    <>
      <section className="card wg-storage" aria-label="Storage">
        <span className="card-title">Storage</span>
        {x.drives.map((d) => {
          const used = 1 - d.free / d.total;
          return (
            <div key={d.letter} className="wg-drive">
              <span className="wg-drive-name">
                {d.letter} <span className="wg-muted">{d.label}</span>
              </span>
              <span className={`wg-bar${used > 0.9 ? " full" : ""}`} role="meter" aria-valuenow={Math.round(used * 100)} aria-label={`${d.letter} used`}>
                <i style={{ width: `${used * 100}%` }} />
              </span>
              <span className="wg-muted wg-small">
                {gb(d.free)} free of {gb(d.total)}
              </span>
            </div>
          );
        })}
      </section>
      <section className="card wg-battery" aria-label="Battery">
        <span className="card-title">Battery</span>
        {b.percent === null ? (
          <span className="wg-muted">No battery</span>
        ) : (
          <>
            <span className="wg-big">{b.percent}%</span>
            <span className="wg-small">
              {b.charging
                ? b.minutesToFull != null
                  ? `Full in about ${hm(b.minutesToFull)}`
                  : "Charging"
                : b.minutesLeft != null
                  ? `About ${hm(b.minutesLeft)} left`
                  : "Plugged in"}
            </span>
            <span className="wg-muted wg-small">
              {b.health != null ? `Health ${b.health}%` : "Health unknown"}
              {b.cycles != null ? ` · ${b.cycles} cycles` : ""}
            </span>
          </>
        )}
      </section>
      <section className="card wg-temps" aria-label="Temperature">
        <span className="card-title">Temperature</span>
        <div className="wg-temp-row">
          <span>CPU</span>
          {x.temps.cpu != null ? <b className={`wg-heat${heat(x.temps.cpu)}`}>{Math.round(x.temps.cpu)}°C</b> : <span className="wg-muted wg-small">not available</span>}
        </div>
        <div className="wg-temp-row">
          <span>GPU</span>
          {x.temps.gpu != null ? <b className={`wg-heat${heat(x.temps.gpu)}`}>{x.temps.gpu}°C</b> : <span className="wg-muted wg-small">not available</span>}
        </div>
        {x.temps.gpuName && <span className="wg-muted wg-small">{x.temps.gpuName}</span>}
      </section>
    </>
  );
}
