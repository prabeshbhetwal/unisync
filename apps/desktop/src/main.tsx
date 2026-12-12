import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ErrorBoundary } from "./ErrorBoundary";
import { OtpPillWindow } from "./OtpPill";
import "./styles.css";

const params = new URLSearchParams(window.location.search);
const isOtpPillWindow = params.get("window") === "otp-pill";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ErrorBoundary>
      {isOtpPillWindow ? <OtpPillWindow /> : <App />}
    </ErrorBoundary>
  </React.StrictMode>,
);
