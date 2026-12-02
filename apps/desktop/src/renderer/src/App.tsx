import { ConnectionStatus } from "./ConnectionStatus";

export function App() {
  const platform = window.kern?.platform;
  const appVersion = window.kern?.versions.app;

  return (
    <div className="flex h-full min-h-0 flex-col bg-[var(--kern-bg)] text-[var(--kern-text)]">
      <header className="app-drag-region flex h-11 shrink-0 items-center justify-between border-b border-[var(--kern-border)] bg-[var(--kern-bg-elevated)] pl-20 pr-4">
        <div className="app-no-drag text-xs text-[var(--kern-text-muted)]">
          {platform === undefined
            ? "Modo web"
            : `${platform}${appVersion === undefined ? "" : ` · v${appVersion}`}`}
        </div>
        <ConnectionStatus />
      </header>

      <div className="flex min-h-0 flex-1">
        <aside
          data-testid="sidebar"
          className="w-[260px] shrink-0 border-r border-[var(--kern-border)] bg-[var(--kern-bg-elevated)] p-4"
        >
          <p className="text-sm text-[var(--kern-text-muted)]">Barra lateral</p>
        </aside>

        <main
          data-testid="center-panel"
          className="flex min-w-0 flex-1 flex-col items-center justify-center gap-2 p-6"
        >
          <h1 className="text-3xl font-semibold tracking-tight">Kern</h1>
          <p className="text-sm text-[var(--kern-text-muted)]">Área central</p>
        </main>

        <aside
          data-testid="right-panel"
          className="w-[320px] shrink-0 border-l border-[var(--kern-border)] bg-[var(--kern-bg-elevated)] p-4"
        >
          <p className="text-sm text-[var(--kern-text-muted)]">Panel derecho</p>
        </aside>
      </div>
    </div>
  );
}
