import { Component, type ErrorInfo, type ReactNode } from "react";
import { Check, Copy, RefreshCw, ShieldCheck } from "lucide-react";
import { Brand } from "./brand";

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
  copied: boolean;
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null, copied: false };

  static getDerivedStateFromError(error: Error): Partial<State> {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("UniSync UI error:", error, info.componentStack);
  }

  private copyDiagnostics = () => {
    const details = [
      this.state.error?.name ?? "Error",
      this.state.error?.message ?? "Unknown UI error",
      this.state.error?.stack ?? "",
    ]
      .filter(Boolean)
      .join("\n");
    void navigator.clipboard?.writeText(details).then(() => {
      this.setState({ copied: true });
      window.setTimeout(() => this.setState({ copied: false }), 1800);
    }, () => {});
  };

  render() {
    if (!this.state.error) return this.props.children;
    const message = this.state.error.message || "An unexpected interface error occurred.";
    return (
      <main className="startup" role="alert">
        <div className="setup-card">
          <div className="setup-brand">
            <Brand size={40} />
            <span>UniSync</span>
          </div>
          <h1>Interface paused to recover</h1>
          <p>
            The desktop view ran into an unexpected error and stopped rendering.
          </p>
          <div className="trust-card">
            <ShieldCheck size={19} aria-hidden="true" />
            <div>
              <strong>Your data is safe</strong>
              <p>
                Encrypted clipboard history and Device Circle keys remain intact on disk.
              </p>
            </div>
          </div>
          <small className="mono break-word">{message}</small>
          <div className="row wrap-row">
            <button
              type="button"
              className="button primary"
              onClick={() => {
                this.setState({ error: null, copied: false });
                window.location.reload();
              }}
            >
              <RefreshCw size={15} aria-hidden="true" />
              Reload UniSync
            </button>
            <button
              type="button"
              className="button secondary"
              onClick={this.copyDiagnostics}
            >
              {this.state.copied ? (
                <Check size={15} aria-hidden="true" />
              ) : (
                <Copy size={15} aria-hidden="true" />
              )}
              {this.state.copied ? "Details copied" : "Copy error details"}
            </button>
          </div>
        </div>
      </main>
    );
  }
}
