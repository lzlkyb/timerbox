import React from "react";
import ReactDOM from "react-dom/client";
// token 必须先于组件样式加载：组件样式里的颜色全部是变量引用
import "./tokens.css";
import App from "./App";
import { ErrorBoundary } from "./ErrorBoundary";
import { monitorPanel } from "./panelActivity";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <App />
    </ErrorBoundary>
  </React.StrictMode>,
);

if ("__TAURI_INTERNALS__" in window) monitorPanel();
