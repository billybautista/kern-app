import type { RepoLocalWork } from "protocol-ts";
import { useState } from "react";
import { Badge, Button } from "ui";
import { useI18n } from "../i18n";
import type { UseLocalWorkResult } from "../kernd-data/use-local-work";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

/**
 * Work in the user's checkouts that the tasks would not get: every task starts
 * from the base branch on origin. Shown over the button that confirms the
 * tasks, which waits until it is pushed or the user confirms anyway.
 */
export function LocalWorkNotice({
  work,
  onConfirmAnyway,
  disabled,
}: {
  work: UseLocalWorkResult;
  onConfirmAnyway: () => void;
  disabled: boolean;
}) {
  const { t } = useI18n();
  const [publishing, setPublishing] = useState<string | null>(null);
  const repos = work.repos ?? [];
  if (repos.length === 0) {
    return null;
  }
  return (
    <div
      role="status"
      data-testid="local-work"
      className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] border-l-4 border-l-[var(--kern-color-warning)] p-[var(--kern-space-3)] font-[family-name:var(--kern-font-sans)]"
    >
      <p className="text-[length:var(--kern-font-size-sm)] font-medium">
        {t("localWork.title")}
      </p>
      <ul className="flex flex-col gap-[var(--kern-space-2)]">
        {repos.map((repo) => (
          <li
            key={repo.repoId}
            data-testid="local-work-repo"
            className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)]"
          >
            <span className="flex flex-col">
              <span className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]">
                {repo.repo}
                <Badge tone="warning">{describe(repo, t)}</Badge>
              </span>
              <span className={MUTED}>
                {onBase(repo)
                  ? t("localWork.missing", { base: repo.baseBranch })
                  : t("localWork.otherBranch", {
                      branch: repo.branch ?? "HEAD",
                      base: repo.baseBranch,
                    })}
              </span>
            </span>
            {onBase(repo) ? (
              <Button
                size="sm"
                variant="secondary"
                data-testid="local-work-publish"
                disabled={disabled || publishing !== null}
                onClick={() => {
                  setPublishing(repo.repoId);
                  void work
                    .publish(repo.repoId)
                    .finally(() => setPublishing(null));
                }}
              >
                {publishing === repo.repoId
                  ? t("localWork.publishing")
                  : t("localWork.publish", { base: repo.baseBranch })}
              </Button>
            ) : null}
          </li>
        ))}
      </ul>
      {work.error !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t("localWork.publishFailed")}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="ghost"
          data-testid="local-work-recheck"
          disabled={work.checking}
          onClick={() => void work.recheck()}
        >
          {t("localWork.recheck")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          data-testid="local-work-confirm-anyway"
          disabled={disabled}
          onClick={onConfirmAnyway}
        >
          {t("localWork.confirmAnyway")}
        </Button>
      </div>
    </div>
  );
}

function onBase(repo: RepoLocalWork): boolean {
  return repo.branch === repo.baseBranch;
}

function describe(
  repo: RepoLocalWork,
  t: ReturnType<typeof useI18n>["t"],
): string {
  const parts: string[] = [];
  if (repo.uncommittedFiles > 0) {
    parts.push(t("localWork.files", { count: repo.uncommittedFiles }));
  }
  if (repo.commitsMissing > 0) {
    parts.push(t("localWork.commits", { count: repo.commitsMissing }));
  }
  return parts.join(" · ");
}
