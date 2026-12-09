import type { WorktreesResult } from "protocol-ts";
import { useEffect, useState } from "react";
import { Button } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";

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
    <section
      data-testid="worktrees"
      aria-labelledby="worktrees-title"
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <h3
        id="worktrees-title"
        className="text-[length:var(--kern-font-size-md)] font-medium"
      >
        {t("settings.worktrees.title")}
      </h3>
      <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("settings.worktrees.hint")}
      </p>
      {failed ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t("settings.worktrees.error")}
        </p>
      ) : null}
      {result === null ? (
        failed ? null : (
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("settings.worktrees.loading")}
          </p>
        )
      ) : (
        <>
          {result.worktrees.length === 0 ? (
            <p className="text-[length:var(--kern-font-size-sm)]">
              {t("settings.worktrees.empty")}
            </p>
          ) : (
            <ul className="flex max-h-64 flex-col gap-[var(--kern-space-2)] overflow-y-auto text-[length:var(--kern-font-size-sm)]">
              {result.worktrees.map((worktree) => (
                <li
                  key={worktree.path}
                  className="flex items-baseline justify-between gap-[var(--kern-space-3)]"
                >
                  <span className="min-w-0 truncate" title={worktree.path}>
                    {worktree.readableId} · {worktree.repoName} ·{" "}
                    {worktree.title}
                  </span>
                  <span className="shrink-0 font-[family-name:var(--kern-font-mono)]">
                    {formatBytes(worktree.sizeBytes, locale)}
                  </span>
                </li>
              ))}
            </ul>
          )}
          <div className="flex flex-wrap items-center gap-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)]">
            <span data-testid="worktrees-total">
              {t("settings.worktrees.total", {
                size: formatBytes(result.totalBytes, locale),
              })}
            </span>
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
            {result.removed > 0 ? (
              <span role="status">
                {t("settings.worktrees.removed", { count: result.removed })}
              </span>
            ) : null}
          </div>
        </>
      )}
    </section>
  );
}
