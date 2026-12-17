import { Component, type ErrorInfo, type ReactNode } from "react";
import {
  CheckIcon,
  CopyIcon,
  RefreshIcon,
  ShieldCheckIcon,
} from "../icons";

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
    console.error("UniSync Web error:", error, info.componentStack);
  }

  private copyDetails = () => {
    const details = [
      this.state.error?.name ?? "Error",
      this.state.error?.message ?? "Unexpected workspace error",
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
      <main className="page" role="alert">
        <div className="panel">
          <h1>Workspace paused to recover</h1>
          <p>
            The browser interface encountered an unexpected error. Your
            encrypted local clips remain safe in this browser’s storage.
          </p>
          <p className="row">
            <ShieldCheckIcon size={15} active color="var(--us-sig-em)" />
            <span>Zero data lost — reload to restore your workspace.</span>
          </p>
          <small className="mono">{this.state.error.message}</small>
          <div className="actions" style={{ marginTop: 16 }}>
            <button
              type="button"
              className="btn pri"
              onClick={() => window.location.reload()}
            >
              <RefreshIcon size={14} />
              Reload workspace
            </button>
            <button type="button" className="btn" onClick={this.copyDetails}>
              {this.state.copied ? (
                <CheckIcon size={14} active />
              ) : (
                <CopyIcon size={14} />
              )}
              {this.state.copied ? "Details copied" : "Copy error details"}
            </button>
          </div>
        </div>
      </main>
    );
  }
}
