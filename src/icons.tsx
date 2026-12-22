// Small hand-drawn 16px icons, stroke = currentColor.
type P = { size?: number };
const base = (size = 16) => ({
  width: size,
  height: size,
  viewBox: "0 0 16 16",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.5,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
});

export const Play = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M5 3.5v9l7-4.5z" fill="currentColor" />
  </svg>
);
export const Pause = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M5.5 3.5v9M10.5 3.5v9" />
  </svg>
);
export const Reset = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M3 8a5 5 0 1 0 1.5-3.5M3 3v2.5h2.5" />
  </svg>
);
export const Cup = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M3 6h8v3.5A3.5 3.5 0 0 1 7.5 13h-1A3.5 3.5 0 0 1 3 9.5zM11 7h1a1.5 1.5 0 0 1 0 3h-1M5.5 2.5v1.5M8.5 2.5v1.5" />
  </svg>
);
export const Home = ({ size }: P) => (
  <svg {...base(size)}>
    <rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1" />
    <rect x="9" y="2.5" width="4.5" height="4.5" rx="1" />
    <rect x="2.5" y="9" width="4.5" height="4.5" rx="1" />
    <rect x="9" y="9" width="4.5" height="4.5" rx="1" />
  </svg>
);
export const Clip = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M5.5 3H4.5a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h7a1 1 0 0 0 1-1V4a1 1 0 0 0-1-1h-1" />
    <rect x="5.5" y="1.75" width="5" height="2.5" rx="0.75" />
    <path d="M6 7.5h4M6 10h3" />
  </svg>
);
export const Note = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M3.5 2.5h6l3 3v8h-9zM9.5 2.5v3h3M5.5 8.5h5M5.5 11h3.5" />
  </svg>
);
export const Pin = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M6 2.5h4M6.5 2.5v4L4.5 9h7l-2-2.5v-4M8 9v4.5" />
  </svg>
);
export const Trash = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5" />
  </svg>
);
export const Plus = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M8 3.5v9M3.5 8h9" />
  </svg>
);
export const Folder = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M2.5 4.5a1 1 0 0 1 1-1h3l1.5 1.5h4.5a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1z" />
  </svg>
);
export const Prev = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M12 3.5v9L6 8zM4 3.5v9" fill="currentColor" />
  </svg>
);
export const Next = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M4 3.5v9L10 8zM12 3.5v9" fill="currentColor" />
  </svg>
);
export const Tray = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M2.5 9.5 4 4a1 1 0 0 1 1-.75h6a1 1 0 0 1 1 .75l1.5 5.5v3a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1zM2.5 9.5h3l1 1.5h3l1-1.5h3" />
  </svg>
);
export const Close = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M4.5 4.5l7 7M11.5 4.5l-7 7" />
  </svg>
);
export const Pipette = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M9.5 4.5l2 2M10.75 2.75a1.77 1.77 0 0 1 2.5 2.5L11.5 7 9 4.5zM9.75 5.75 4 11.5 3.5 13 5 12.5l5.75-5.75" />
  </svg>
);
export const Crop = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M4.5 1.5v9.5a.5.5 0 0 0 .5.5h9.5M1.5 4.5H11a.5.5 0 0 1 .5.5v9.5" />
  </svg>
);
export const Puzzle = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M3 5.5h2.5a1.5 1.5 0 1 1 3 0H11V8a1.5 1.5 0 1 1 0 3v2H3z" />
  </svg>
);
export const FileIcon = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M4 1.75h5l3 3v9.5H4zM9 1.75v3h3" />
  </svg>
);

/** Battery outline with a fill for the level; a bolt overlays it while charging. */
/** Battery with its level filled in: green while charging, red at 20% or less. Same look everywhere. */
export const BatteryIcon = ({ level, charging }: { level: number; charging: boolean }) => {
  const fill = charging ? "#5ad08a" : level <= 20 ? "#ff6b5a" : "currentColor";
  return (
    <svg width="22" height="12" viewBox="0 0 22 12" aria-hidden>
      <rect x="0.75" y="0.75" width="17" height="10.5" rx="3" fill="none" stroke="currentColor" strokeOpacity="0.55" strokeWidth="1.3" />
      <rect x="2.5" y="2.5" width={Math.max(1.5, (Math.min(100, level) / 100) * 13.5)} height="7" rx="1.5" fill={fill} />
      <rect x="18.8" y="4" width="1.8" height="4" rx="0.9" fill="currentColor" fillOpacity="0.55" />
      {charging && <path d="M10.2 1.6 6.6 6.5h2.6L8.1 10.4l3.6-4.9H9.1z" fill="#000" stroke="#000" strokeWidth="0.6" strokeLinejoin="round" />}
    </svg>
  );
};

// ---------- controls panel ----------
export const Wifi = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M2 6.2a9 9 0 0 1 12 0M4.2 8.6a5.8 5.8 0 0 1 7.6 0M6.4 11a2.6 2.6 0 0 1 3.2 0" />
    <circle cx="8" cy="13" r="0.6" fill="currentColor" />
  </svg>
);
export const Bluetooth = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M4.5 5l7 6L8 14V2l3.5 3-7 6" />
  </svg>
);
export const Mic = ({ size }: P) => (
  <svg {...base(size)}>
    <rect x="6" y="2" width="4" height="8" rx="2" />
    <path d="M3.5 8a4.5 4.5 0 0 0 9 0M8 12.5V14" />
  </svg>
);
export const MicOff = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M10 6.5V4a2 2 0 0 0-3.8-.9M6 6v2a2 2 0 0 0 3.2 1.6M3.5 8a4.5 4.5 0 0 0 7.4 3.4M12.5 8c0 .5-.1 1-.2 1.4M8 12.5V14M2.5 2.5l11 11" />
  </svg>
);
export const Gauge = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M2.5 11a5.5 5.5 0 1 1 11 0M8 11l2.5-3.5" />
  </svg>
);
export const Sun = ({ size }: P) => (
  <svg {...base(size)}>
    <circle cx="8" cy="8" r="2.5" />
    <path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1" />
  </svg>
);
export const Speaker = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M2.5 6v4h2.5l3.5 3V3L5 6z" />
    <path d="M11 5.5a3.5 3.5 0 0 1 0 5" />
  </svg>
);
export const SpeakerOff = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M2.5 6v4h2.5l3.5 3V3L5 6z" />
    <path d="M11 6.5l3 3M14 6.5l-3 3" />
  </svg>
);
export const Moon = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M13 9.5A5.5 5.5 0 1 1 6.5 3a4.5 4.5 0 0 0 6.5 6.5z" />
  </svg>
);
export const Sliders = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M3 4.5h6M12 4.5h1M3 11.5h1M7 11.5h6" />
    <circle cx="10.5" cy="4.5" r="1.5" />
    <circle cx="5.5" cy="11.5" r="1.5" />
  </svg>
);
export const Grid = ({ size }: P) => (
  <svg {...base(size)}>
    <rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1" />
    <rect x="9" y="2.5" width="4.5" height="4.5" rx="1" />
    <rect x="2.5" y="9" width="4.5" height="4.5" rx="1" />
    <rect x="9" y="9" width="4.5" height="4.5" rx="1" />
  </svg>
);
export const Gear = ({ size }: P) => (
  <svg {...base(size)}>
    <circle cx="8" cy="8" r="2" />
    <path d="M8 1.8v1.6M8 12.6v1.6M1.8 8h1.6M12.6 8h1.6M3.6 3.6l1.1 1.1M11.3 11.3l1.1 1.1M3.6 12.4l1.1-1.1M11.3 4.7l1.1-1.1" />
    <circle cx="8" cy="8" r="4.2" />
  </svg>
);
export const Hotspot = ({ size }: P) => (
  <svg {...base(size)}>
    <circle cx="8" cy="9" r="1.2" fill="currentColor" />
    <path d="M5.4 11.6a3.7 3.7 0 0 1 0-5.2M10.6 6.4a3.7 3.7 0 0 1 0 5.2M3.2 13.8a6.8 6.8 0 0 1 0-9.6M12.8 4.2a6.8 6.8 0 0 1 0 9.6" />
  </svg>
);
export const Plane = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M14 8c0-.6-.5-1-1-1H9.6L6.8 2.5H5.6L7 7H4L3 5.5H2L2.6 8 2 10.5h1L4 9h3l-1.4 4.5h1.2L9.6 9H13c.5 0 1-.4 1-1z" />
  </svg>
);
export const Leaf = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M3 13c0-6 4-9.5 10-10-0.5 6-4 10-10 10zM3 13l5-5" />
  </svg>
);
export const Target = ({ size }: P) => (
  <svg {...base(size)}>
    <circle cx="8" cy="8" r="5.5" />
    <circle cx="8" cy="8" r="2" />
  </svg>
);
export const Picture = ({ size }: P) => (
  <svg {...base(size)}>
    <rect x="2" y="3" width="12" height="10" rx="2" />
    <path d="M2.5 11.5l3.5-3.5 3 3 2-2 2.5 2.5" />
    <circle cx="10.5" cy="6" r="1" />
  </svg>
);
export const LyricsIcon = ({ size }: P) => (
  <svg {...base(size)}>
    <path d="M2.5 4h11M2.5 8h7M2.5 12h5" />
    <circle cx="11.2" cy="12" r="1.6" />
    <path d="M12.8 12V7.5l1.2.8" />
  </svg>
);
