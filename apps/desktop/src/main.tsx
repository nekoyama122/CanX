import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import "./styles.css";

class ErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { error: Error | null }
> {
  constructor(props: { children: React.ReactNode }) {
    super(props);
    this.state = { error: null };
  }

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  render() {
    if (this.state.error) {
      return (
        <div
          style={{
            padding: 28,
            fontFamily: "system-ui, sans-serif",
            color: "#1f2937",
            background: "#f8f9fb",
            height: "100vh",
          }}
        >
          <h2 style={{ color: "#d93025", marginBottom: 10 }}>CanX UI Error</h2>
          <pre
            style={{
              background: "#fff",
              border: "1px solid #e5e7eb",
              borderRadius: 8,
              padding: 14,
              overflow: "auto",
              fontSize: 12,
              userSelect: "text",
            }}
          >
            {this.state.error.message}
            {"\n\n"}
            {this.state.error.stack}
          </pre>
          <button
            className="btn btn-primary"
            style={{ marginTop: 12 }}
            onClick={() => window.location.reload()}
          >
            Reload Window
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <App />
    </ErrorBoundary>
  </React.StrictMode>
);
