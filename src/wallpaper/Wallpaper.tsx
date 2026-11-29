import { useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./wallpaper.css";

interface Cfg {
  url: string;
  gif: boolean;
  fps: number; // 0 = the video's own rate
}

/**
 * The live wallpaper player (lives behind the desktop icons).
 * Videos decode on the GPU; frames are copied to a canvas only `fps` times a
 * second, so the screen is redrawn at the cap instead of the video's 30/60.
 * Paused = no timer and no decoding.
 */
export default function Wallpaper() {
  const [cfg, setCfg] = useState<Cfg | null>(null);
  const [paused, setPaused] = useState(false);
  const video = useRef<HTMLVideoElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const img = useRef<HTMLImageElement>(null);

  useEffect(() => {
    const load = () =>
      invoke<[string, number] | null>("wall_current").then((r) => {
        if (r) setCfg({ url: convertFileSrc(r[0]), gif: /\.gif$/i.test(r[0]), fps: r[1] });
      });
    load();
    const un1 = listen("wall-config", load);
    const un2 = listen<boolean>("wall-pause", (e) => setPaused(e.payload));
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
    };
  }, []);

  // Play / pause the video.
  useEffect(() => {
    const v = video.current;
    if (!v) return;
    if (paused) v.pause();
    else v.play().catch(() => {});
  }, [paused, cfg]);

  // Capped redraw loop: only while playing.
  useEffect(() => {
    const v = video.current;
    const c = canvas.current;
    if (!cfg || cfg.gif || !cfg.fps || !v || !c || paused) return;
    const ctx = c.getContext("2d", { alpha: false });
    if (!ctx) return;
    const fit = () => {
      const dpr = window.devicePixelRatio || 1;
      c.width = Math.round(window.innerWidth * dpr);
      c.height = Math.round(window.innerHeight * dpr);
    };
    fit();
    window.addEventListener("resize", fit);
    const draw = () => {
      if (v.readyState < 2 || !v.videoWidth) return;
      // object-fit: cover
      const s = Math.max(c.width / v.videoWidth, c.height / v.videoHeight);
      const w = c.width / s;
      const h = c.height / s;
      ctx.drawImage(v, (v.videoWidth - w) / 2, (v.videoHeight - h) / 2, w, h, 0, 0, c.width, c.height);
    };
    draw();
    const t = setInterval(draw, 1000 / cfg.fps);
    return () => {
      clearInterval(t);
      window.removeEventListener("resize", fit);
    };
  }, [cfg, paused]);

  if (!cfg) return <div className="wall" />;
  if (cfg.gif) {
    return (
      <div className="wall">
        <img ref={img} className="fill" src={cfg.url} alt="" style={{ visibility: paused ? "hidden" : "visible" }} />
      </div>
    );
  }
  const capped = cfg.fps > 0;
  return (
    <div className="wall">
      <video
        ref={video}
        key={cfg.url}
        className={capped ? "source" : "fill"}
        src={cfg.url}
        autoPlay
        loop
        muted
        playsInline
        disablePictureInPicture
      />
      {capped && <canvas ref={canvas} className="fill" />}
    </div>
  );
}
