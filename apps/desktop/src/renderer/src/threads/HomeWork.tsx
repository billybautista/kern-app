import type { HumanTaskItem, ProjectInfo, ThreadInfo } from "protocol-ts";
import { Badge } from "ui";
import {
  featureStatusKey,
  featureStatusTone,
} from "../features/feature-status";
import { useI18n } from "../i18n";
import { threadIsFinished, threadWaitsForUser } from "./thread-state";

/** What waits for the user and what is in progress, across the workspace. */
export function HomeWork({
  threads,
  projects,
  inboxTasks,
  onOpenThread,
}: {
  threads: readonly ThreadInfo[];
  projects: readonly ProjectInfo[];
  inboxTasks: readonly HumanTaskItem[];
  onOpenThread: (thread: ThreadInfo) => void;
}) {
  const { t } = useI18n();
  const open = threads
    .filter((thread) => thread.feature != null && !threadIsFinished(thread))
    .sort((left, right) => right.updatedAt.localeCompare(left.updatedAt));
  const waiting = open.filter((thread) =>
    threadWaitsForUser(thread, inboxTasks),
  );
  const moving = open.filter((thread) => !waiting.includes(thread));
  const projectName = (thread: ThreadInfo): string =>
    projects.find((project) => project.id === thread.projectId)?.name ?? "";

  const section = (
    heading: string,
    list: readonly ThreadInfo[],
    waits: boolean,
  ) =>
    list.length === 0 ? null : (
      <section
        aria-label={heading}
        className="flex flex-col gap-[var(--kern-space-2)]"
      >
        <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
          {heading}
        </h3>
        <ul className="flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)]">
          {list.map((thread) => {
            const feature = thread.feature;
            if (feature == null) {
              return null;
            }
            const decision = inboxTasks.find(
              (task) =>
                task.featureId === feature.id && task.status === "pending",
            );
            return (
              <li key={thread.id}>
                <button
                  type="button"
                  data-testid="feature-row"
                  data-feature-id={feature.id}
                  data-feature-status={feature.status}
                  aria-label={t("features.row.open", { title: feature.title })}
                  onClick={() => onOpenThread(thread)}
                  className="kern-focus-ring flex w-full cursor-pointer items-center gap-[var(--kern-space-4)] px-[var(--kern-space-2)] py-[var(--kern-space-3)] text-left transition-colors hover:bg-[var(--kern-color-surface)]"
                >
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate">{feature.title}</span>
                    <span className="truncate text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                      {[projectName(thread), decision?.title]
                        .filter((part) => part !== undefined && part !== "")
                        .join(" · ")}
                    </span>
                  </span>
                  {waits ? (
                    <Badge tone="warning" data-testid="feature-row-waits">
                      {t("feature.waitsForYou")}
                    </Badge>
                  ) : (
                    <Badge tone={featureStatusTone(feature.status)}>
                      {t(featureStatusKey(feature.status))}
                    </Badge>
                  )}
                </button>
              </li>
            );
          })}
        </ul>
      </section>
    );

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-6)] px-[var(--kern-space-6)] pb-[var(--kern-space-7)] pt-[var(--kern-space-4)]">
      {section(t("feature.waiting.heading"), waiting, true)}
      {section(t("home.inProgress"), moving, false)}
    </div>
  );
}
