import { Plus } from "lucide-react";
import type { HumanTaskItem, ProjectInfo, ThreadInfo } from "protocol-ts";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { ACTIVITY_STYLES } from "../shell/Sidebar";
import { threadAgeLabel } from "../shell/thread-age";
import {
  type ThreadActivity,
  threadActivity,
} from "../threads/thread-activity";
import { currentTask, threadWaitsForUser } from "../threads/thread-state";

type ProjectGroup = "attention" | "working" | "done" | "idle";

const GROUP_ORDER: readonly ProjectGroup[] = [
  "attention",
  "working",
  "idle",
  "done",
];

const GROUP_LABEL: Record<ProjectGroup, I18nKey> = {
  attention: "project.view.attention",
  working: "project.view.working",
  idle: "project.view.idle",
  done: "project.view.done",
};

const GROUP_TONE: Record<ProjectGroup, string> = {
  attention: "text-[var(--kern-color-warning)]",
  working: "text-[var(--kern-color-info)]",
  idle: "text-[var(--kern-color-text-muted)]",
  done: "text-[var(--kern-color-success)]",
};

function groupOf(activity: ThreadActivity | null): ProjectGroup {
  switch (activity) {
    case "blocked":
    case "approval":
    case "question":
    case "failed":
      return "attention";
    case "working":
      return "working";
    case "done":
      return "done";
    case null:
      return "idle";
  }
}

/** The sessions of one project, grouped by what they are doing right now. */
export function ProjectView({
  project,
  threads,
  inboxTasks,
  onOpenThread,
  onNewThread,
}: {
  project: ProjectInfo;
  threads: readonly ThreadInfo[];
  inboxTasks: readonly HumanTaskItem[];
  onOpenThread: (thread: ThreadInfo) => void;
  onNewThread: () => void;
}) {
  const { t } = useI18n();
  const own = threads.filter(
    (thread) => thread.projectId === project.id && !thread.archived,
  );
  const rows = own.map((thread) => ({
    thread,
    activity: threadActivity(thread, threadWaitsForUser(thread, inboxTasks)),
  }));

  return (
    <div
      data-testid="project-view"
      className="flex h-full min-h-0 w-full flex-col"
    >
      <div className="flex h-14 shrink-0 items-center justify-between gap-[var(--kern-space-4)] px-[var(--kern-space-5)]">
        <h2 className="truncate text-[length:var(--kern-font-size-lg)] font-medium">
          {project.name}
        </h2>
        <button
          type="button"
          data-testid="project-view-new-thread"
          onClick={onNewThread}
          className="kern-focus-ring flex h-8 shrink-0 cursor-pointer items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] bg-[var(--kern-color-surface)] px-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] hover:bg-[var(--kern-color-border)]"
        >
          <Plus aria-hidden size={14} strokeWidth={1.75} />
          {t("shell.sidebar.newChat")}
        </button>
      </div>
      <div className="grid min-h-0 flex-1 grid-cols-4 overflow-x-auto">
        {GROUP_ORDER.map((group) => {
          const inGroup = rows
            .filter((row) => groupOf(row.activity) === group)
            .sort((a, b) =>
              b.thread.updatedAt.localeCompare(a.thread.updatedAt),
            );
          return (
            <section
              key={group}
              data-testid="project-view-group"
              data-group={group}
              className="flex min-w-56 min-h-0 flex-col"
            >
              <h3
                className={`flex h-12 shrink-0 items-center gap-[var(--kern-space-2)] px-[var(--kern-space-4)] text-[length:var(--kern-font-size-md)] ${GROUP_TONE[group]}`}
              >
                <span
                  aria-hidden
                  className="size-2 rounded-[var(--kern-radius-full)] bg-current"
                />
                <span className="flex-1 truncate">{t(GROUP_LABEL[group])}</span>
                <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                  {inGroup.length}
                </span>
              </h3>
              <ul className="flex min-h-0 flex-1 flex-col gap-[var(--kern-space-3)] overflow-y-auto p-[var(--kern-space-3)]">
                {inGroup.map(({ thread, activity }) => (
                  <li key={thread.id}>
                    <button
                      type="button"
                      data-testid="project-view-thread"
                      data-thread-id={thread.id}
                      onClick={() => onOpenThread(thread)}
                      className="kern-focus-ring flex w-full cursor-pointer flex-col rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] text-left transition-colors hover:bg-[var(--kern-color-border)]"
                    >
                      <span className="flex flex-col gap-[var(--kern-space-1)] p-[var(--kern-space-3)]">
                        <span className="line-clamp-2 text-[length:var(--kern-font-size-md)] font-medium">
                          {thread.title}
                        </span>
                        <TaskProgress thread={thread} />
                      </span>
                      <span className="flex items-center justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-3)] py-[var(--kern-space-2)]">
                        {activity !== null ? (
                          <ActivityBadge activity={activity} />
                        ) : (
                          <span />
                        )}
                        <span className="shrink-0 text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                          {threadAgeLabel(thread.updatedAt, t)}
                        </span>
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          );
        })}
      </div>
    </div>
  );
}

function TaskProgress({ thread }: { thread: ThreadInfo }) {
  const { t } = useI18n();
  const task = currentTask(thread);
  if (task === null) {
    return null;
  }
  const finished = thread.features.filter(
    (feature) => feature.status === "completed",
  ).length;
  return (
    <span className="block truncate text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
      {t("project.view.tasks", {
        done: finished,
        total: thread.features.length,
      })}
    </span>
  );
}

function ActivityBadge({ activity }: { activity: ThreadActivity }) {
  const { t } = useI18n();
  const { icon: Icon, tone, soft, spin } = ACTIVITY_STYLES[activity];
  return (
    <span
      className={`flex h-6 shrink-0 items-center gap-1 rounded-[var(--kern-radius-full)] pl-1.5 pr-2 ${soft} ${tone}`}
    >
      <Icon
        aria-hidden
        size={14}
        strokeWidth={2}
        className={spin ? "animate-spin" : undefined}
      />
      <span className="text-[length:var(--kern-font-size-xs)] font-medium">
        {t(`thread.activity.${activity}`)}
      </span>
    </span>
  );
}
