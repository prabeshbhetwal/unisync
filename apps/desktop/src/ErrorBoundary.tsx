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
    return (
      <main className="error-recovery-stage" role="alert">
        <div className="error-recovery-card">
          <div className="brand">
            <Brand size={28} />
            <span>UniSync</span>
          </div>
          <h1 className="error-recovery-title">Something went wrong</h1>
          <p className="error-recovery-copy">
            This window stopped working. Reload it to carry on.
          </p>
          <div className="error-trust-banner">
            <ShieldCheckIcon size={18} weight="BoldDuotone" color="var(--sig-em)" />
            <div>
              <strong>Your clips are safe</strong>
              <p>
                Your history, devices and teams are still saved on this computer.
              </p>
            </div>
          </div>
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
