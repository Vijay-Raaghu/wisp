import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import { autoCheck, checkUpdate, setAutoCheck } from "../updates";

/** Settings -> About: version and updates. Nothing is checked unless asked. */
export default function AboutCard() {
  const [version, setVersion] = useState("");
  const [auto, setAuto] = useState(autoCheck);
  const [state, setState] = useState<"idle" | "busy" | "latest" | { error: string } | { version: string; url: string }>("idle");
  useEffect(() => {
    getVersion().then(setVersion);
  }, []);
  const check = () => {
    setState("busy");
    checkUpdate()
      .then((u) => setState(u ?? "latest"))
      .catch((e) => setState({ error: e instanceof TypeError ? "Couldn't reach GitHub. Check your internet connection." : String(e.message ?? e) }));
  };
  const found = typeof state === "object" && "url" in state ? state : null;
  return (
    <section className="st-card" aria-labelledby="about-h">
      <h2 id="about-h">About Wisp</h2>
      <p className="st-muted">Version {version}. Free and open source (MIT).</p>
      <label className="st-check">
        <input
          type="checkbox"
          checked={auto}
          onChange={(e) => {
            setAutoCheck(e.target.checked);
            setAuto(e.target.checked);
          }}
        />
        Look for a new version once a day (asks GitHub; nothing about you is sent)
      </label>
      <div className="st-row tight">
        {found ? (
          <button className="st-btn" onClick={() => invoke("launcher_open_uri", { uri: found.url })}>
            Get Wisp {found.version}
          </button>
        ) : (
          <button className="st-btn" disabled={state === "busy"} onClick={check}>
            {state === "busy" ? "Checking…" : "Check for updates"}
          </button>
        )}
        <button className="st-btn ghost" onClick={() => invoke("open_welcome")}>
          Show the welcome screen
        </button>
      </div>
      <p className="st-muted small" role="status">
        {state === "latest" ? "You have the latest version." : typeof state === "object" && "error" in state ? state.error : ""}
      </p>
    </section>
  );
}
