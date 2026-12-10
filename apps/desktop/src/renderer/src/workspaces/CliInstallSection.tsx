import { useEffect, useState } from "react";
import { Button } from "ui";
import type { CliInstallStatus } from "../../../shared/kern-api";
import { type I18nKey, useI18n } from "../i18n";
import { SettingsGroup, SettingsRow } from "./SettingsPrimitives";

function statusMessage(
  status: CliInstallStatus,
  t: (key: I18nKey, vars?: Record<string, string>) => string,
): string | null {
  switch (status.state) {
    case "installed":
      return t("cli.installed", { path: status.linkPath });
    case "taken":
      return t(`cli.taken.${status.by}` as I18nKey, {
        path: status.linkPath,
        target: status.target ?? "",
      });
    case "manual":
      return t("cli.manual");
    case "unavailable":
      return t("cli.unavailable");
    case "not_installed":
      return null;
  }
}

/** Desktop only: the web build has no app bundle to link to. */
export function CliInstallSection() {
  const { t } = useI18n();
  const cli = window.kern?.cli;
  const [status, setStatus] = useState<CliInstallStatus | null>(null);
  const [installing, setInstalling] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (cli === undefined) {
      return;
    }
    let stop = false;
    cli
      .getStatus()
      .then((current) => {
        if (!stop) {
          setStatus(current);
        }
      })
      .catch(() => {
        if (!stop) {
          setStatus({ state: "unavailable" });
        }
      });
    return () => {
      stop = true;
    };
  }, [cli]);

  if (cli === undefined || status === null) {
    return null;
  }

  async function install(): Promise<void> {
    if (cli === undefined) {
      return;
    }
    setInstalling(true);
    setFailed(false);
    try {
      setStatus(await cli.install());
    } catch {
      setFailed(true);
    } finally {
      setInstalling(false);
    }
  }

  const message = statusMessage(status, t);
  return (
    <SettingsGroup title={t("cli.title")} description={t("cli.description")}>
      <SettingsRow
        title={t("cli.title")}
        description={
          message !== null ? (
            <span role="status" className="break-all">
              {message}
            </span>
          ) : undefined
        }
      >
        {status.state === "not_installed" ? (
          <Button
            type="button"
            variant="secondary"
            disabled={installing}
            onClick={() => void install()}
          >
            {installing ? t("cli.installing") : t("cli.install")}
          </Button>
        ) : null}
      </SettingsRow>
      {status.state === "manual" ? (
        <div className="px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
          <code className="block select-all break-all rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-2)] font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-sm)]">
            {status.command}
          </code>
        </div>
      ) : null}
      {failed ? (
        <p
          role="alert"
          className="px-[var(--kern-space-4)] py-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t("cli.failed")}
        </p>
      ) : null}
    </SettingsGroup>
  );
}
