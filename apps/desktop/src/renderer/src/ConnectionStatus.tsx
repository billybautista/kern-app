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

/**
 * The link to kernd. Connected is the normal state, so it stays out of sight
 * (still read by screen readers); anything else shows with its dot. The
 * versions are also in Settings → Diagnostics.
 */
export function ConnectionStatus({ detail }: { detail?: string }) {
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

  const quiet = status === "connected" && incompatible === null;

  return (
    <div
      data-testid="connection-status"
      data-status={status}
      className={`app-no-drag flex flex-wrap items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]${quiet ? " sr-only" : ""}`}
    >
      <span
        className={`inline-block h-1.5 w-1.5 shrink-0 rounded-[var(--kern-radius-full)] ${statusDotClass(status)}`}
        aria-hidden
      />
      <span>{t(statusKey(status))}</span>
      {incompatible !== null ? (
        <span role="alert" className="text-[var(--kern-color-danger)]">
          {t("connection.incompatible", incompatible)}
        </span>
      ) : null}
      {status === "connected" && version !== null ? (
        <span>{t("connection.kerndVersion", { version })}</span>
      ) : null}
      {detail !== undefined ? <span>{detail}</span> : null}
    </div>
  );
}
