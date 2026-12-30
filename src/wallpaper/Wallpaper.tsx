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
    // Asked only once listening, so no pause can fall in between.
    un2.then(() => invoke<boolean>("wall_paused").then(setPaused));
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
    };
  }, []);

  // "Match wallpaper" themes: sample one small frame, once per wallpaper.
  useEffect(() => {
    if (!cfg) return;
    let gone = false;
    const sample = (src: CanvasImageSource) => {
      if (gone) return;
      try {
        const c = document.createElement("canvas");
        c.width = c.height = 24;
        const ctx = c.getContext("2d");
        if (!ctx) return;
        ctx.drawImage(src, 0, 0, 24, 24);
        const d = ctx.getImageData(0, 0, 24, 24).data;
        const rgb: number[] = [];
        for (let i = 0; i < d.length; i += 4) rgb.push(d[i], d[i + 1], d[i + 2]);
        invoke("theme_wall_pixels", { rgb });
      } catch {
        // the file couldn't be read back (cross-origin): keep the last colour
      }
    };
    if (cfg.gif) {
      const im = new Image();
      im.crossOrigin = "anonymous";
      im.onload = () => sample(im);
      im.src = cfg.url;
    } else {
      const v = document.createElement("video");
      v.crossOrigin = "anonymous";
      v.muted = true;
      v.preload = "auto";
      v.onloadeddata = () => {
        v.currentTime = Math.min(1, (v.duration || 2) / 2);
      };
      v.onseeked = () => {
        sample(v);
        v.removeAttribute("src");
        v.load(); // let go of the decoder
      };
      v.src = cfg.url;
    }
    return () => {
      gone = true;
    };
  }, [cfg]);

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
