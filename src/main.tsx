import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import Launcher from "./launcher/Launcher";
import "./App.css";

// One bundle, two windows: the notch and the Alt+Space launcher.
const isLauncher = getCurrentWindow().label === "launcher";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>{isLauncher ? <Launcher /> : <App />}</React.StrictMode>,
);
