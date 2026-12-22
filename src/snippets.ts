/** Text you type often, pasted from the launcher by name. */
export interface Snippet {
  name: string;
  text: string;
}
const KEY = "wisp.snippets"; // shared by the launcher and Settings

export function loadSnippets(): Snippet[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((s) => typeof s?.name === "string" && typeof s?.text === "string") : [];
  } catch {
    return [];
  }
}
export const saveSnippets = (s: Snippet[]) => localStorage.setItem(KEY, JSON.stringify(s));

/** {date} and {time} become today's. */
export const expand = (text: string) =>
  text
    .replace(/\{date\}/gi, new Date().toLocaleDateString([], { day: "numeric", month: "long", year: "numeric" }))
    .replace(/\{time\}/gi, new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }));

/** Window positions for the launcher: x, y, width, height of the screen. */
export const SNAPS: { name: string; words: string; area: [number, number, number, number] }[] = [
  { name: "Left half", words: "snap window left", area: [0, 0, 0.5, 1] },
  { name: "Right half", words: "snap window right", area: [0.5, 0, 0.5, 1] },
  { name: "Top half", words: "snap window top", area: [0, 0, 1, 0.5] },
  { name: "Bottom half", words: "snap window bottom", area: [0, 0.5, 1, 0.5] },
  { name: "Top left quarter", words: "snap window corner", area: [0, 0, 0.5, 0.5] },
  { name: "Top right quarter", words: "snap window corner", area: [0.5, 0, 0.5, 0.5] },
  { name: "Bottom left quarter", words: "snap window corner", area: [0, 0.5, 0.5, 0.5] },
  { name: "Bottom right quarter", words: "snap window corner", area: [0.5, 0.5, 0.5, 0.5] },
  { name: "First third", words: "snap window left third", area: [0, 0, 1 / 3, 1] },
  { name: "Middle third", words: "snap window center third", area: [1 / 3, 0, 1 / 3, 1] },
  { name: "Last third", words: "snap window right third", area: [2 / 3, 0, 1 / 3, 1] },
  { name: "Center window", words: "snap window middle", area: [0.15, 0.1, 0.7, 0.8] },
  { name: "Fill the screen", words: "snap window maximize full", area: [0, 0, 1, 1] },
];
