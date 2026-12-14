import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { applyTheme, loadTheme } from "./api/theme";
import "./styles/index.css";
import "./styles/mascot.css";

// 首帧前同步确定明暗，避免白闪。
applyTheme(loadTheme());

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ErrorBoundary>
      <App />
    </ErrorBoundary>
  </StrictMode>,
);
