import type {
  DiagnosticsProvider,
  DiagnosticsReport,
  FeatureStatus,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";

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

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex flex-wrap gap-x-[var(--kern-space-3)]">
      <dt className="text-[var(--kern-color-text-muted)]">{label}</dt>
      <dd className="font-[family-name:var(--kern-font-mono)] break-all">
        {value}
      </dd>
    </div>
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
    <section
      aria-label={t("diagnostics.title")}
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <h3 className="text-[length:var(--kern-font-size-md)] font-semibold">
        {t("diagnostics.title")}
      </h3>
      <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("diagnostics.subtitle")}
      </p>
      {loadFailed ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t("diagnostics.error")}
        </p>
      ) : null}
      {report === null && !loadFailed ? (
        <p className="text-[length:var(--kern-font-size-sm)]">
          {t("diagnostics.loading")}
        </p>
      ) : null}
      {report !== null ? (
        <dl className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
          <Row
            label={t("diagnostics.appVersion")}
            value={report.appVersion ?? __KERN_APP_VERSION__}
          />
          <Row
            label={t("diagnostics.kerndVersion")}
            value={report.kerndVersion}
          />
          <Row
            label={t("diagnostics.schemaVersion")}
            value={String(report.schemaVersion)}
          />
          <Row
            label={t("diagnostics.system")}
            value={`${report.os} ${report.arch}`}
          />
          <Row label={t("diagnostics.dataDir")} value={report.dataDir} />
          <Row label={t("diagnostics.logsDir")} value={report.logsDir} />
          <Row
            label={t("diagnostics.worktreesDir")}
            value={report.worktreesDir}
          />
          <div>
            <dt className="text-[var(--kern-color-text-muted)]">
              {t("diagnostics.providers")}
            </dt>
            {report.providers.length === 0 ? (
              <dd>{t("diagnostics.providers.none")}</dd>
            ) : (
              report.providers.map((provider) => (
                <dd key={provider.id}>{providerLine(provider, t)}</dd>
              ))
            )}
          </div>
          <div>
            <dt className="text-[var(--kern-color-text-muted)]">
              {t("diagnostics.features")}
            </dt>
            {report.featureCounts.length === 0 ? (
              <dd>{t("diagnostics.features.none")}</dd>
            ) : (
              report.featureCounts.map((entry) => (
                <dd key={entry.status}>
                  {t(STATUS_KEYS[entry.status])}: {entry.count}
                </dd>
              ))
            )}
          </div>
        </dl>
      ) : null}
      <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
        <Button
          type="button"
          variant="secondary"
          disabled={exporting}
          onClick={() => void exportDiagnostics()}
        >
          {exporting ? t("diagnostics.exporting") : t("diagnostics.export")}
        </Button>
        {exportedPath !== null && reveal !== undefined ? (
          <Button
            type="button"
            variant="secondary"
            onClick={() => void reveal(exportedPath)}
          >
            {t("diagnostics.reveal")}
          </Button>
        ) : null}
      </div>
      {exportedPath !== null ? (
        <p
          role="status"
          className="text-[length:var(--kern-font-size-sm)] break-all"
        >
          {t("diagnostics.exported", { path: exportedPath })}{" "}
          {t("diagnostics.exportNote")}
        </p>
      ) : null}
      {exportFailed ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t("diagnostics.exportFailed")}
        </p>
      ) : null}
    </section>
  );
}
