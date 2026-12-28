import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource-variable/inter";
import "@fontsource-variable/geist-mono";
import "./styles.css";
import App from "./App";
import { AmbientHudWindow } from "./AmbientHud";
import { hydrateAppearanceBeforeRender } from "./appearance";
import { ErrorBoundary } from "./ErrorBoundary";
import { OtpPillWindow } from "./OtpPill";
import { detectOs, pressButtonsOnce } from "./shortcuts";
import { QuickOverlayHost } from "./QuickOverlayHost";
import { ShelfPopoverWindow } from "./ShelfPopover";

hydrateAppearanceBeforeRender();
document.documentElement.dataset.os = detectOs();
pressButtonsOnce(window);

const params = new URLSearchParams(window.location.search);
const windowRoute = params.get("window");
const surfaceRoute = windowRoute === "quick-overlay-work" ? "quick-overlay" : windowRoute;
if (surfaceRoute && ["quick-overlay", "ambient-hud", "shelf-popover", "otp-pill"].includes(surfaceRoute)) {
  document.documentElement.dataset.window = surfaceRoute;
  document.documentElement.dataset.surface = "transparent";
}

function renderWindowRoot() {
  switch (windowRoute) {
    case "quick-overlay":
      return <QuickOverlayHost />;
    case "quick-overlay-work":
      return <QuickOverlayHost workOnly />;
    case "ambient-hud":
      return <AmbientHudWindow />;
    case "shelf-popover":
      return <ShelfPopoverWindow />;
    case "otp-pill":
      return <OtpPillWindow />;
    default:
      return <App />;
  }
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ErrorBoundary>{renderWindowRoot()}</ErrorBoundary>
  </React.StrictMode>,
);
