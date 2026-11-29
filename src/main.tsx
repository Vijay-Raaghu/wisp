import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import Launcher from "./launcher/Launcher";
import Settings from "./settings/Settings";
import Wallpaper from "./wallpaper/Wallpaper";
import Bar from "./bar/Bar";
import "./App.css";

// One bundle, several windows: picked by the window's label.
const label = getCurrentWindow().label;
const View = { launcher: Launcher, settings: Settings, wallpaper: Wallpaper, bar: Bar }[label] ?? App;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <View />
  </React.StrictMode>,
);
