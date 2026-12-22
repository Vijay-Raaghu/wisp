import { getVersion } from "@tauri-apps/api/app";

/** New versions, from the project's GitHub releases. Asked only when the user
 *  presses "Check for updates" or turned the daily check on. */
const LATEST = "https://api.github.com/repos/Vijay-Raaghu/wisp/releases/latest";
const AUTO_KEY = "wisp.updates";

export const autoCheck = () => localStorage.getItem(AUTO_KEY) === "1";
export const setAutoCheck = (on: boolean) => localStorage.setItem(AUTO_KEY, on ? "1" : "0");

const parts = (v: string) => v.replace(/^v/, "").split(".").map((n) => parseInt(n, 10) || 0);
export function newer(a: string, b: string) {
  const [x, y] = [parts(a), parts(b)];
  for (let i = 0; i < 3; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  return false;
}

/** The newer version, or null when this is the latest. */
export async function checkUpdate(): Promise<{ version: string; url: string } | null> {
  const r = await fetch(LATEST, { headers: { Accept: "application/vnd.github+json" } });
  if (!r.ok) throw new Error(r.status === 404 ? "no releases yet" : `GitHub said ${r.status}`);
  const rel: { tag_name: string; html_url: string } = await r.json();
  return newer(rel.tag_name, await getVersion()) ? { version: rel.tag_name.replace(/^v/, ""), url: rel.html_url } : null;
}
