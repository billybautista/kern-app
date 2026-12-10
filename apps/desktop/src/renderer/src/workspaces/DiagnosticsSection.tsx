import type {
  DiagnosticsProvider,
  DiagnosticsReport,
  FeatureStatus,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  SettingsError,
  SettingsGroup,
  SettingsHint,
  SettingsRow,
} from "./SettingsPrimitives";

const STATUS_KEYS: Record<FeatureStatus, I18nKey> = {
  running: "feature.status.running",
  waiting_for_user: "feature.status.waiting",
  paused: "feature.status.paused",
  blocked: "feature.status.blocked",
  interrupted: "feature.status.interrupted",
  completed: "feature.status.completed",
  failed: "feature.status.failed",
  cancelled: "feature.status.cancelled",
};

function ValueRow({ label, value }: { label: string; value: string }) {
  return (
    <SettingsRow title={label}>
      <span className="max-w-[28rem] break-all text-right font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
        {value}
      </span>
    </SettingsRow>
  );
}

function providerLine(
  provider: DiagnosticsProvider,
  t: (key: I18nKey) => string,
): string {
  const installed = provider.installed
    ? t("diagnostics.provider.installed")
    : t("diagnostics.provider.notInstalled");
  const version = provider.version ? ` ${provider.version}` : "";
  const auth = t(`diagnostics.provider.${provider.authenticated}` as I18nKey);
  return `${provider.name}: ${installed}${version}, ${auth}`;
}

export function DiagnosticsSection() {
  const { t } = useI18n();
  const [report, setReport] = useState<DiagnosticsReport | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [exportedPath, setExportedPath] = useState<string | null>(null);
  const [exportFailed, setExportFailed] = useState(false);
  // Only the desktop app can show a file in Finder.
  const reveal = window.kern?.diagnostics?.reveal;

  useEffect(() => {
    let stop = false;
    getKerndClient()
      .request("diagnostics.get", { appVersion: __KERN_APP_VERSION__ })
      .then((result) => {
        if (!stop) {
          setReport(result);
        }
      })
      .catch(() => {
        if (!stop) {
          setLoadFailed(true);
        }
      });
    return () => {
      stop = true;
    };
  }, []);

  async function exportDiagnostics(): Promise<void> {
    setExporting(true);
    setExportFailed(false);
    try {
      const result = await getKerndClient().request("diagnostics.export", {
        appVersion: __KERN_APP_VERSION__,
      });
      setExportedPath(result.path);
    } catch {
      setExportFailed(true);
    } finally {
      setExporting(false);
    }
  }

  return (
    <div className="flex flex-col gap-[var(--kern-space-6)]">
      {loadFailed ? (
        <SettingsError>{t("diagnostics.error")}</SettingsError>
      ) : null}
      {report === null && !loadFailed ? (
        <SettingsGroup title={t("diagnostics.title")}>
          <SettingsHint>{t("diagnostics.loading")}</SettingsHint>
        </SettingsGroup>
      ) : null}
      {report !== null ? (
        <>
          <SettingsGroup
            title={t("settings.system.versionsTitle")}
            description={t("diagnostics.subtitle")}
          >
            <ValueRow
              label={t("diagnostics.appVersion")}
              value={report.appVersion ?? __KERN_APP_VERSION__}
            />
            <ValueRow
              label={t("diagnostics.kerndVersion")}
              value={report.kerndVersion}
            />
            <ValueRow
              label={t("diagnostics.schemaVersion")}
              value={String(report.schemaVersion)}
            />
            <ValueRow
              label={t("diagnostics.system")}
              value={`${report.os} ${report.arch}`}
            />
            <ValueRow label={t("diagnostics.dataDir")} value={report.dataDir} />
            <ValueRow label={t("diagnostics.logsDir")} value={report.logsDir} />
            <ValueRow
              label={t("diagnostics.worktreesDir")}
              value={report.worktreesDir}
            />
          </SettingsGroup>
          <SettingsGroup title={t("diagnostics.providers")}>
            {report.providers.length === 0 ? (
              <SettingsHint>{t("diagnostics.providers.none")}</SettingsHint>
            ) : (
              report.providers.map((provider) => (
                <SettingsRow
                  key={provider.id}
                  title={provider.name}
                  description={providerLine(provider, t)}
                />
              ))
            )}
          </SettingsGroup>
          <SettingsGroup title={t("diagnostics.features")}>
            {report.featureCounts.length === 0 ? (
              <SettingsHint>{t("diagnostics.features.none")}</SettingsHint>
            ) : (
              report.featureCounts.map((entry) => (
                <SettingsRow
                  key={entry.status}
                  title={`${t(STATUS_KEYS[entry.status])}: ${entry.count}`}
                />
              ))
            )}
          </SettingsGroup>
        </>
      ) : null}
      <SettingsGroup title={t("diagnostics.export")}>
        <SettingsRow
          title={t("diagnostics.export")}
          description={t("diagnostics.exportNote")}
        >
          {exportedPath !== null && reveal !== undefined ? (
            <Button
              type="button"
              variant="secondary"
              onClick={() => void reveal(exportedPath)}
            >
              {t("diagnostics.reveal")}
            </Button>
          ) : null}
          <Button
            type="button"
            variant="secondary"
            disabled={exporting}
            onClick={() => void exportDiagnostics()}
          >
            {exporting ? t("diagnostics.exporting") : t("diagnostics.export")}
          </Button>
        </SettingsRow>
        {exportedPath !== null ? (
          <p
            role="status"
            className="break-all px-[var(--kern-space-4)] py-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)]"
          >
            {t("diagnostics.exported", { path: exportedPath })}
          </p>
        ) : null}
      </SettingsGroup>
      {exportFailed ? (
        <SettingsError>{t("diagnostics.exportFailed")}</SettingsError>
      ) : null}
    </div>
  );
}
