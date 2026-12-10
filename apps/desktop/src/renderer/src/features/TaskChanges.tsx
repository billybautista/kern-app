import { FileDiff } from "lucide-react";
import type { DiffFileInfo } from "protocol-ts";
import { useEffect, useState } from "react";
import { Button } from "ui";
import { LineCounts } from "../chat/TurnWork";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useFeatureRepos } from "../repo-view/use-feature-repos";
import { openDiffPanel } from "../state/right-panel-focus";

/** How often the files of a working task are read again. */
const REFRESH_MS = 8000;
/** Files listed by name; the rest are counted. */
const LISTED_FILES = 6;

interface ChangedFile {
  repo: string;
  path: string;
  additions: number;
  deletions: number;
}

/**
 * What the task has changed so far, in every repository it works on, with a
 * button to the diff. Agents edit while they work, so it reads again while the
 * task is open.
 */
export function TaskChanges({
  workspaceId,
  featureId,
  live,
}: {
  workspaceId: string;
  featureId: string;
  /** Read again every few seconds: an agent is at work. */
  live: boolean;
}) {
  const { t } = useI18n();
  const { repos } = useFeatureRepos(workspaceId, featureId);
  const [files, setFiles] = useState<ChangedFile[] | null>(null);
  const repoKey = repos.map((repo) => `${repo.id}:${repo.name}`).join("|");

  useEffect(() => {
    if (repoKey === "") {
      return;
    }
    const list = repoKey.split("|").map((entry) => {
      const [id = "", ...name] = entry.split(":");
      return { id, name: name.join(":") };
    });
    let cancelled = false;
    const read = async () => {
      const results = await Promise.allSettled(
        list.map((repo) =>
          getKerndClient()
            .request("git.diff", {
              workspaceId,
              featureId,
              repoId: repo.id,
              source: "feature",
            })
            .then((result) =>
              result.files.map((file: DiffFileInfo) => ({
                repo: repo.name,
                path: file.path,
                additions: file.additions,
                deletions: file.deletions,
              })),
            ),
        ),
      );
      if (!cancelled) {
        setFiles(
          results.flatMap((result) =>
            result.status === "fulfilled" ? result.value : [],
          ),
        );
      }
    };
    void read();
    const timer = live ? setInterval(() => void read(), REFRESH_MS) : null;
    return () => {
      cancelled = true;
      if (timer !== null) {
        clearInterval(timer);
      }
    };
  }, [workspaceId, featureId, repoKey, live]);

  if (files === null || files.length === 0) {
    return null;
  }
  const additions = files.reduce((sum, file) => sum + file.additions, 0);
  const deletions = files.reduce((sum, file) => sum + file.deletions, 0);
  const severalRepos = new Set(files.map((file) => file.repo)).size > 1;
  return (
    <section
      data-testid="task-changes"
      aria-label={t("feature.changes.title")}
      className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-4)]"
    >
      <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
        <h3 className="flex items-baseline gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-medium">
          {t("feature.changes.title")}
          <span className="text-[length:var(--kern-font-size-sm)] font-normal text-[var(--kern-color-text-muted)]">
            {t("feature.changes.count", { count: files.length })}
          </span>
          <LineCounts additions={additions} deletions={deletions} />
        </h3>
        <Button
          size="sm"
          variant="ghost"
          data-testid="task-changes-open"
          onClick={() => openDiffPanel()}
        >
          <FileDiff aria-hidden size={14} strokeWidth={1.75} />
          {t("feature.changes.open")}
        </Button>
      </div>
      <ul className="flex flex-col gap-0.5">
        {files.slice(0, LISTED_FILES).map((file) => (
          <li key={`${file.repo}:${file.path}`}>
            <button
              type="button"
              onClick={() => openDiffPanel(file.path)}
              className="kern-focus-ring flex w-full cursor-pointer items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-1)] py-0.5 text-left font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] hover:bg-[var(--kern-color-surface)]"
            >
              <span className="min-w-0 truncate">
                {severalRepos ? `${file.repo}/` : ""}
                {file.path}
              </span>
              <LineCounts
                additions={file.additions}
                deletions={file.deletions}
              />
            </button>
          </li>
        ))}
      </ul>
      {files.length > LISTED_FILES ? (
        <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("plan.card.more", { count: files.length - LISTED_FILES })}
        </p>
      ) : null}
    </section>
  );
}
