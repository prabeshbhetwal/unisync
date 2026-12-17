import { Component, type ErrorInfo, type ReactNode } from "react";
import { Brand } from "./brand";
import { CheckIcon, CopyIcon, RefreshIcon, ShieldCheckIcon } from "./icons";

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
    void navigator.clipboard?.writeText(details).then(
      () => {
        this.setState({ copied: true });
        window.setTimeout(() => this.setState({ copied: false }), 1800);
      },
      () => {},
    );
  };

  render() {
    if (!this.state.error) return this.props.children;
    const message = this.state.error.message || "An unexpected interface error occurred.";
    return (
      <main className="error-recovery-stage" role="alert">
        <div className="error-recovery-card">
          <div className="brand">
            <Brand size={28} />
            <span>UniSync</span>
          </div>
          <h1 className="error-recovery-title">Interface paused to recover</h1>
          <p className="error-recovery-copy">
            The desktop view ran into an unexpected error and stopped rendering.
          </p>
          <div className="error-trust-banner">
            <ShieldCheckIcon size={18} weight="BoldDuotone" color="var(--sig-em)" />
            <div>
              <strong>Your vault is intact</strong>
              <p>
                Encrypted SQLCipher clipboard history, Spaces keys, and Circle identities remain safe on disk.
              </p>
            </div>
          </div>
          <pre className="error-recovery-detail mono">{message}</pre>
          <div className="error-recovery-actions">
            <button
              type="button"
              className="btn pri"
              onClick={() => {
                this.setState({ error: null, copied: false });
                window.location.reload();
              }}
            >
              <RefreshIcon size={14} />
              <span>Reload UniSync</span>
            </button>
            <button
              type="button"
              className="btn"
              onClick={this.copyDiagnostics}
            >
              {this.state.copied ? (
                <CheckIcon size={14} weight="BoldDuotone" color="var(--sig-em)" />
              ) : (
                <CopyIcon size={14} />
              )}
              <span>{this.state.copied ? "Details copied" : "Copy error details"}</span>
            </button>
          </div>
        </div>
      </main>
    );
  }
}
