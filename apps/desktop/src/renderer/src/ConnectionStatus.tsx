import type { ConnectionStatus as Status } from "client";
import { useEffect, useState, useSyncExternalStore } from "react";
import { type I18nKey, useI18n } from "./i18n";
import { getKerndClient } from "./kernd-connection";

function statusKey(status: Status): I18nKey {
  switch (status) {
    case "connecting":
      return "connection.connecting";
    case "connected":
      return "connection.connected";
    case "reconnecting":
      return "connection.reconnecting";
    case "down":
      return "connection.down";
  }
}

function statusDotClass(status: Status): string {
  switch (status) {
    case "connected":
      return "bg-[var(--kern-color-success)]";
    case "connecting":
    case "reconnecting":
      return "bg-[var(--kern-color-warning)]";
    case "down":
      return "bg-[var(--kern-color-danger)]";
  }
}

export function ConnectionStatus() {
  const { t } = useI18n();
  const client = getKerndClient();
  const status = useSyncExternalStore(
    (listener) => client.onStatus(listener),
    () => client.getStatus(),
    () => client.getStatus(),
  );
  const [version, setVersion] = useState<string | null>(null);
  const [incompatible, setIncompatible] = useState<{
    runningVersion: string;
    expectedVersion: string;
  } | null>(null);

  useEffect(() => {
    return window.kern?.kernd.onStatus((event) => {
      setIncompatible(
        event.state === "incompatible"
          ? {
              runningVersion: event.runningVersion,
              expectedVersion: event.expectedVersion,
            }
          : null,
      );
    });
  }, []);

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
      className="app-no-drag flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
    >
      <span
        className={`inline-block h-2 w-2 shrink-0 rounded-[var(--kern-radius-full)] ${statusDotClass(status)}`}
        aria-hidden
      />
      <span>{t(statusKey(status))}</span>
      {incompatible !== null ? (
        <span role="alert" className="text-[var(--kern-color-danger)]">
          {t("connection.incompatible", incompatible)}
        </span>
      ) : null}
      {status === "connected" && version !== null ? (
        <span className="font-[family-name:var(--kern-font-mono)]">
          {t("connection.kerndVersion", { version })}
        </span>
      ) : null}
    </div>
  );
}
