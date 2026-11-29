// Pure search helpers for the launcher: fuzzy scoring, math, units, settings.

/** Higher is better; null = no match. */
export function score(query: string, text: string): number | null {
  const q = query.toLowerCase().trim();
  const t = text.toLowerCase();
  if (!q) return 0;
  if (t === q) return 1000;
  if (t.startsWith(q)) return 900 - Math.min(t.length, 100);
  const words = t.split(/[\s\-_.()]+/).filter(Boolean);
  if (words.some((w) => w.startsWith(q))) return 750 - Math.min(t.length, 100);
  const initials = words.map((w) => w[0]).join("");
  if (initials.startsWith(q)) return 700;
  const at = t.indexOf(q);
  if (at >= 0) return 500 - at;
  // Subsequence: every query letter appears in order.
  let i = 0;
  let gaps = 0;
  let last = -1;
  for (let j = 0; j < t.length && i < q.length; j++) {
    if (t[j] === q[i]) {
      if (last >= 0) gaps += j - last - 1;
      last = j;
      i++;
    }
  }
  return i === q.length && q.length > 1 ? Math.max(1, 300 - gaps * 10) : null;
}

// ---------- math ----------

const FUNCS: Record<string, (x: number) => number> = {
  sqrt: Math.sqrt,
  abs: Math.abs,
  round: Math.round,
  floor: Math.floor,
  ceil: Math.ceil,
  ln: Math.log,
  log: Math.log10,
  sin: (x) => Math.sin((x * Math.PI) / 180),
  cos: (x) => Math.cos((x * Math.PI) / 180),
  tan: (x) => Math.tan((x * Math.PI) / 180),
};
const CONSTS: Record<string, number> = { pi: Math.PI, e: Math.E };

/** Tiny recursive-descent calculator (no eval). Degrees for trig. */
function evaluate(src: string): number {
  const tokens = src.match(/\d+(?:\.\d+)?|[a-z]+|\*\*|[-+*/^%()×÷x]/gi);
  if (!tokens || tokens.join("").length !== src.replace(/\s+/g, "").length) throw new Error("bad");
  let i = 0;
  const peek = () => tokens[i];
  const next = () => tokens[i++];
  const expr = (): number => {
    let v = term();
    while (peek() === "+" || peek() === "-") v = next() === "+" ? v + term() : v - term();
    return v;
  };
  const term = (): number => {
    let v = power();
    while (["*", "/", "×", "÷", "x", "%"].includes(peek() ?? "")) {
      const op = next();
      const r = power();
      v = op === "/" || op === "÷" ? v / r : op === "%" ? v % r : v * r;
    }
    return v;
  };
  const power = (): number => {
    const b = unary();
    if (peek() === "^" || peek() === "**") {
      next();
      return b ** power();
    }
    return b;
  };
  const unary = (): number => {
    if (peek() === "-") {
      next();
      return -unary();
    }
    if (peek() === "+") {
      next();
      return unary();
    }
    return atom();
  };
  const atom = (): number => {
    const t = next();
    if (t === undefined) throw new Error("end");
    if (t === "(") {
      const v = expr();
      if (next() !== ")") throw new Error(")");
      return v;
    }
    if (/^\d/.test(t)) return parseFloat(t);
    const name = t.toLowerCase();
    if (name in CONSTS) return CONSTS[name];
    if (name in FUNCS) {
      if (next() !== "(") throw new Error("(");
      const v = expr();
      if (next() !== ")") throw new Error(")");
      return FUNCS[name](v);
    }
    throw new Error("unknown");
  };
  const v = expr();
  if (i !== tokens.length) throw new Error("trailing");
  return v;
}

export function fmt(n: number) {
  if (Number.isInteger(n) && Math.abs(n) < 1e15) return n.toLocaleString("en-US");
  const r = Number(n.toPrecision(10));
  return Math.abs(r) >= 1e15 || (Math.abs(r) < 1e-6 && r !== 0) ? r.toExponential(4) : r.toLocaleString("en-US", { maximumFractionDigits: 8 });
}

/** "15% of 80", "2^10", "sqrt(16)*3". Null when it isn't a calculation. */
export function calc(q: string): { value: number; text: string } | null {
  let s = q.trim().replace(/,/g, "");
  if (!s || /^-?\d+(\.\d+)?$/.test(s)) return null; // a bare number isn't a sum
  const pct = s.match(/^(-?\d+(?:\.\d+)?)\s*%\s*of\s+(.+)$/i);
  if (pct) s = `(${pct[1]}/100)*(${pct[2]})`;
  if (!/[-+*/^%()×÷]|\b(sqrt|abs|round|floor|ceil|ln|log|sin|cos|tan|pi)\b/i.test(s)) return null;
  try {
    const value = evaluate(s);
    return Number.isFinite(value) ? { value, text: fmt(value) } : null;
  } catch {
    return null;
  }
}

// ---------- units ----------

type Unit = { cat: string; f: number };
const U: Record<string, Unit> = {};
function add(cat: string, f: number, ...names: string[]) {
  for (const n of names) U[n] = { cat, f };
}
add("length", 1, "m", "meter", "meters", "metre", "metres");
add("length", 1000, "km", "kilometer", "kilometers", "kilometre", "kilometres");
add("length", 0.01, "cm", "centimeter", "centimeters");
add("length", 0.001, "mm", "millimeter", "millimeters");
add("length", 1609.344, "mi", "mile", "miles");
add("length", 0.9144, "yd", "yard", "yards");
add("length", 0.3048, "ft", "foot", "feet");
add("length", 0.0254, "in", "inch", "inches");
add("mass", 1, "kg", "kilogram", "kilograms", "kilo", "kilos");
add("mass", 0.001, "g", "gram", "grams");
add("mass", 1e-6, "mg", "milligram", "milligrams");
add("mass", 0.45359237, "lb", "lbs", "pound", "pounds");
add("mass", 0.028349523125, "oz", "ounce", "ounces");
add("mass", 1000, "t", "tonne", "tonnes");
add("volume", 1, "l", "liter", "liters", "litre", "litres");
add("volume", 0.001, "ml", "milliliter", "milliliters");
add("volume", 3.785411784, "gal", "gallon", "gallons");
add("volume", 0.2365882365, "cup", "cups");
add("volume", 0.0295735295625, "floz");
add("time", 1, "s", "sec", "secs", "second", "seconds");
add("time", 0.001, "ms");
add("time", 60, "min", "mins", "minute", "minutes");
add("time", 3600, "h", "hr", "hrs", "hour", "hours");
add("time", 86400, "d", "day", "days");
add("time", 604800, "wk", "week", "weeks");
add("speed", 1, "m/s", "mps");
add("speed", 1 / 3.6, "km/h", "kmh", "kph");
add("speed", 0.44704, "mph");
add("speed", 0.514444, "knot", "knots", "kn");
add("data", 1, "b", "byte", "bytes");
add("data", 1024, "kb", "kib");
add("data", 1024 ** 2, "mb", "mib");
add("data", 1024 ** 3, "gb", "gib");
add("data", 1024 ** 4, "tb", "tib");
const TEMP: Record<string, string> = { c: "c", "°c": "c", celsius: "c", f: "f", "°f": "f", fahrenheit: "f", k: "k", kelvin: "k" };

/** "5 km in miles", "100 f to c". */
export function convert(q: string): { text: string; copy: string } | null {
  const m = q.trim().match(/^(-?\d+(?:\.\d+)?)\s*([a-z°/]+?)\s+(?:to|in|as|=)\s+([a-z°/]+)$/i);
  if (!m) return null;
  const n = parseFloat(m[1]);
  const from = m[2].toLowerCase();
  const to = m[3].toLowerCase();
  let out: number | null = null;
  if (TEMP[from] && TEMP[to]) {
    const c = TEMP[from] === "c" ? n : TEMP[from] === "f" ? ((n - 32) * 5) / 9 : n - 273.15;
    out = TEMP[to] === "c" ? c : TEMP[to] === "f" ? (c * 9) / 5 + 32 : c + 273.15;
  } else if (U[from] && U[to] && U[from].cat === U[to].cat) {
    out = (n * U[from].f) / U[to].f;
  }
  if (out === null) return null;
  const v = fmt(out);
  return { text: `${v} ${m[3]}`, copy: v.replace(/,/g, "") };
}

// ---------- Windows settings ----------

export const SETTINGS: [string, string, string][] = [
  ["Display", "ms-settings:display", "screen resolution brightness scale"],
  ["Night light", "ms-settings:nightlight", "blue light warm"],
  ["Sound", "ms-settings:sound", "audio speakers volume output input"],
  ["App volume", "ms-settings:apps-volume", "mixer audio"],
  ["Bluetooth & devices", "ms-settings:bluetooth", "pair headphones"],
  ["Wi-Fi", "ms-settings:network-wifi", "wireless internet"],
  ["Network & internet", "ms-settings:network-status", "ethernet connection"],
  ["VPN", "ms-settings:network-vpn", ""],
  ["Mobile hotspot", "ms-settings:network-mobilehotspot", "share internet"],
  ["Airplane mode", "ms-settings:network-airplanemode", "flight"],
  ["Proxy", "ms-settings:network-proxy", ""],
  ["Power & battery", "ms-settings:powersleep", "sleep battery saver energy"],
  ["Storage", "ms-settings:storagesense", "disk space cleanup"],
  ["Installed apps", "ms-settings:appsfeatures", "uninstall programs"],
  ["Default apps", "ms-settings:defaultapps", "browser open with"],
  ["Startup apps", "ms-settings:startupapps", "boot login"],
  ["Optional features", "ms-settings:optionalfeatures", ""],
  ["Background", "ms-settings:personalization-background", "wallpaper personalization"],
  ["Colors", "ms-settings:colors", "dark mode accent theme"],
  ["Themes", "ms-settings:themes", "personalization"],
  ["Lock screen", "ms-settings:lockscreen", ""],
  ["Taskbar", "ms-settings:taskbar", "start menu"],
  ["Fonts", "ms-settings:fonts", ""],
  ["Mouse", "ms-settings:mousetouchpad", "cursor pointer"],
  ["Touchpad", "ms-settings:devices-touchpad", "gestures"],
  ["Keyboard", "ms-settings:keyboard", "typing"],
  ["Printers & scanners", "ms-settings:printers", ""],
  ["Notifications", "ms-settings:notifications", "alerts"],
  ["Focus", "ms-settings:quiethours", "do not disturb"],
  ["Multitasking", "ms-settings:multitasking", "snap windows"],
  ["Clipboard settings", "ms-settings:clipboard", "history"],
  ["Date & time", "ms-settings:dateandtime", "clock timezone"],
  ["Language & region", "ms-settings:regionlanguage", "keyboard layout"],
  ["Your info", "ms-settings:yourinfo", "account profile"],
  ["Sign-in options", "ms-settings:signinoptions", "password pin windows hello"],
  ["Windows Update", "ms-settings:windowsupdate", "updates"],
  ["Recovery", "ms-settings:recovery", "reset"],
  ["Activation", "ms-settings:activation", "license"],
  ["Privacy & security", "ms-settings:privacy", ""],
  ["Microphone privacy", "ms-settings:privacy-microphone", "mic"],
  ["Camera privacy", "ms-settings:privacy-webcam", "webcam"],
  ["Game Bar", "ms-settings:gaming-gamebar", "gaming xbox"],
  ["About this PC", "ms-settings:about", "specs system info"],
];

// ---------- quick actions ----------

export type Quick =
  | { kind: "hotkey"; combo: string }
  | { kind: "timer"; minutes: number; label: string }
  | { kind: "note"; text: string }
  | { kind: "coffee"; on: boolean }
  | { kind: "system"; action: "lock" | "sleep" | "restart" | "shutdown" | "signout"; label: string; confirm: boolean };

const SYSTEM: { words: string[]; action: "lock" | "sleep" | "restart" | "shutdown" | "signout"; label: string; confirm: boolean }[] = [
  { words: ["lock"], action: "lock", label: "Lock PC", confirm: false },
  { words: ["sleep"], action: "sleep", label: "Sleep", confirm: true },
  { words: ["restart", "reboot"], action: "restart", label: "Restart PC", confirm: true },
  { words: ["shut down", "shutdown", "power off"], action: "shutdown", label: "Shut down PC", confirm: true },
  { words: ["sign out", "log off", "logout"], action: "signout", label: "Sign out", confirm: true },
];

export function quick(q: string): Quick[] {
  const s = q.trim();
  const out: Quick[] = [];
  const hk = s.match(/^hotkey\s+(.+)$/i);
  if (hk) {
    const combo = hk[1]
      .split("+")
      .map((p) => p.trim())
      .filter(Boolean)
      .map((p) => (p.length === 1 ? p.toUpperCase() : p[0].toUpperCase() + p.slice(1).toLowerCase()))
      .join("+");
    if (combo.includes("+")) out.push({ kind: "hotkey", combo });
  }
  const t = s.match(/^timer\s+(\d+(?:\.\d+)?)\s*(s|sec|secs|m|min|mins|minutes?|h|hr|hours?)?$/i);
  if (t) {
    const n = parseFloat(t[1]);
    const u = (t[2] ?? "m").toLowerCase();
    const minutes = u.startsWith("s") ? n / 60 : u.startsWith("h") ? n * 60 : n;
    if (minutes > 0 && minutes <= 24 * 60) out.push({ kind: "timer", minutes, label: `${t[1]}${u.startsWith("s") ? " s" : u.startsWith("h") ? " h" : " min"}` });
  }
  const n = s.match(/^note:?\s+([\s\S]+)$/i);
  if (n) out.push({ kind: "note", text: n[1] });
  const c = s.match(/^coffee\s*(on|off)?$/i);
  if (c) out.push({ kind: "coffee", on: (c[1] ?? "on").toLowerCase() === "on" });
  const low = s.toLowerCase();
  if (low.length >= 3) {
    for (const sys of SYSTEM) {
      if (sys.words.some((w) => w.startsWith(low) || low === w)) out.push({ kind: "system", ...sys });
    }
  }
  return out;
}
