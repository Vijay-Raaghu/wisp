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
