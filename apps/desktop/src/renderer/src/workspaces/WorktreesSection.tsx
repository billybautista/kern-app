import type { WorktreesResult } from "protocol-ts";
import { useEffect, useState } from "react";
import { Button } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  SettingsError,
  SettingsGroup,
  SettingsHint,
  SettingsRow,
} from "./SettingsPrimitives";

const UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

export function formatBytes(bytes: number, locale: string): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const digits = unit === 0 || value >= 100 ? 0 : 1;
  return `${value.toLocaleString(locale, { maximumFractionDigits: digits })} ${UNITS[unit]}`;
}

/** The worktrees of the workspace that are still on disk and what each takes. */
export function WorktreesSection({ workspaceId }: { workspaceId: string }) {
  const { t, locale } = useI18n();
  const [result, setResult] = useState<WorktreesResult | null>(null);
  const [failed, setFailed] = useState(false);
  const [cleaning, setCleaning] = useState(false);

  useEffect(() => {
    let stop = false;
    getKerndClient()
      .request("worktrees.list", { workspaceId })
      .then((next) => {
        if (!stop) {
          setResult(next);
        }
      })
      .catch(() => {
        if (!stop) {
          setFailed(true);
        }
      });
    return () => {
      stop = true;
    };
  }, [workspaceId]);

  async function clean(): Promise<void> {
    setCleaning(true);
    setFailed(false);
    try {
      setResult(
        await getKerndClient().request("worktrees.cleanup", { workspaceId }),
      );
    } catch {
      setFailed(true);
    } finally {
      setCleaning(false);
    }
  }

  return (
    <div
      data-testid="worktrees"
      className="flex flex-col gap-[var(--kern-space-4)]"
    >
      {failed ? (
        <SettingsError>{t("settings.worktrees.error")}</SettingsError>
      ) : null}
      <SettingsGroup
        title={t("settings.worktrees.title")}
        description={t("settings.worktrees.hint")}
      >
        {result === null ? (
          failed ? null : (
            <SettingsHint>{t("settings.worktrees.loading")}</SettingsHint>
          )
        ) : (
          <>
            {result.worktrees.length === 0 ? (
              <SettingsHint>{t("settings.worktrees.empty")}</SettingsHint>
            ) : (
              <ul className="flex max-h-72 flex-col divide-y divide-[var(--kern-color-border)] overflow-y-auto">
                {result.worktrees.map((worktree) => (
                  <li
                    key={worktree.path}
                    className="flex items-baseline justify-between gap-[var(--kern-space-3)] px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
                  >
                    <span className="min-w-0 truncate" title={worktree.path}>
                      {worktree.readableId} · {worktree.repoName} ·{" "}
                      {worktree.title}
                    </span>
                    <span className="shrink-0 font-[family-name:var(--kern-font-mono)] text-[var(--kern-color-text-muted)]">
                      {formatBytes(worktree.sizeBytes, locale)}
                    </span>
                  </li>
                ))}
              </ul>
            )}
            <SettingsRow
              title={t("settings.worktrees.total", {
                size: formatBytes(result.totalBytes, locale),
              })}
              description={
                result.removed > 0 ? (
                  <span role="status">
                    {t("settings.worktrees.removed", { count: result.removed })}
                  </span>
                ) : undefined
              }
            >
              <Button
                size="sm"
                variant="secondary"
                disabled={cleaning}
                onClick={() => void clean()}
              >
                {cleaning
                  ? t("settings.worktrees.cleaning")
                  : t("settings.worktrees.clean")}
              </Button>
            </SettingsRow>
          </>
        )}
      </SettingsGroup>
    </div>
  );
}
