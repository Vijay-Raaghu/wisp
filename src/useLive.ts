import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface Media {
  title: string;
  artist: string;
  app: string;
  playing: boolean;
  canPrev: boolean;
  canNext: boolean;
  art: string | null;
  /** Track length and the position it was at `atMs` (Unix ms), if the app reports them. */
  durationMs: number | null;
  positionMs: number | null;
  atMs: number;
  canSeek: boolean;
}

export interface ShelfItem {
  path: string;
  name: string;
  isDir: boolean;
  size: number;
}

/** Now playing: pushed by Rust only when something changes. */
export function useMedia() {
  const [media, setMedia] = useState<Media | null>(null);
  useEffect(() => {
    invoke<Media | null>("media_get").then(setMedia).catch(() => {});
    const un = listen<Media | null>("media-changed", (e) => setMedia(e.payload));
    return () => {
      un.then((f) => f());
    };
  }, []);
  return media;
}

/** Shelf contents, refreshed on change events. */
export function useShelf() {
  const [items, setItems] = useState<ShelfItem[]>([]);
  useEffect(() => {
    const load = () => invoke<ShelfItem[]>("shelf_list").then(setItems).catch(() => {});
    load();
    const un = listen("shelf-changed", load);
    return () => {
      un.then((f) => f());
    };
  }, []);
  return items;
}
