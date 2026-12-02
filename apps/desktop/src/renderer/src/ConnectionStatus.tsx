import type { ConnectionStatus as Status } from "client";
import { useEffect, useState, useSyncExternalStore } from "react";
import { t } from "./i18n/translate";
import { getKerndClient } from "./kernd-connection";

function statusLabel(status: Status): string {
  switch (status) {
    case "connecting":
      return t("connection.connecting");
    case "connected":
      return t("connection.connected");
    case "reconnecting":
      return t("connection.reconnecting");
    case "down":
      return t("connection.down");
  }
}

function statusDotClass(status: Status): string {
  switch (status) {
    case "connected":
      return "bg-[var(--kern-text)]";
    case "connecting":
    case "reconnecting":
      return "bg-[var(--kern-text-muted)]";
    case "down":
      return "bg-[var(--kern-text-muted)] opacity-60";
  }
}

export function ConnectionStatus() {
  const client = getKerndClient();
  const status = useSyncExternalStore(
    (listener) => client.onStatus(listener),
    () => client.getStatus(),
    () => client.getStatus(),
  );
  const [version, setVersion] = useState<string | null>(null);

  useEffect(() => {
    if (status !== "connected") {
      return;
    }
    let cancelled = false;
    void client
      .request("system.info", {})
      .then((info) => {
        if (!cancelled) {
          setVersion(info.version);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setVersion(null);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [client, status]);

  return (
    <div
      data-testid="connection-status"
      className="app-no-drag flex items-center gap-2 text-xs text-[var(--kern-text-muted)]"
    >
      <span
        className={`inline-block h-2 w-2 shrink-0 rounded-full ${statusDotClass(status)}`}
        aria-hidden
      />
      <span>{statusLabel(status)}</span>
      {status === "connected" && version !== null ? (
        <span>{t("connection.kerndVersion", { version })}</span>
      ) : null}
    </div>
  );
}
