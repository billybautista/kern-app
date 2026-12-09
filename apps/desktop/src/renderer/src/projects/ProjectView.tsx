import { Ellipsis } from "lucide-react";
import type { HumanTaskItem, ProjectInfo, ThreadInfo } from "protocol-ts";
import { useState } from "react";
import { Badge, Button, Menu } from "ui";
import {
  featureStatusKey,
  featureStatusTone,
} from "../features/feature-status";
import { useI18n } from "../i18n";
import { useWorkspace } from "../kernd-data";
import {
  currentTask,
  taskIsFinished,
  threadWaitsForUser,
} from "../threads/thread-state";
import { DeleteProjectDialog } from "./DeleteProjectDialog";
import { ProjectDialog } from "./ProjectDialog";
import { ProjectKnowledge } from "./ProjectKnowledge";
import { ProjectWorkflow } from "./ProjectWorkflow";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";
const LIST =
  "flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)]";

function SessionRow({
  thread,
  waits,
  onOpen,
}: {
  thread: ThreadInfo;
  waits: boolean;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const task = currentTask(thread);
  return (
    <button
      type="button"
      data-testid="project-session"
      onClick={onOpen}
      className="kern-focus-ring flex w-full cursor-pointer items-center gap-[var(--kern-space-4)] px-[var(--kern-space-2)] py-[var(--kern-space-3)] text-left transition-colors hover:bg-[var(--kern-color-surface)]"
    >
      <span className="min-w-0 flex-1 truncate">{thread.title}</span>
      {thread.features.length > 1 ? (
        <span className={`shrink-0 tabular-nums ${MUTED}`}>
          {t("session.tasksDone", {
            done: thread.features.filter(taskIsFinished).length,
            total: thread.features.length,
          })}
        </span>
      ) : null}
      {waits ? (
        <Badge tone="warning">{t("feature.waitsForYou")}</Badge>
      ) : task !== null ? (
        <Badge tone={featureStatusTone(task.status)}>
          {t(featureStatusKey(task.status))}
        </Badge>
      ) : null}
    </button>
  );
}

/** A project: the repositories its sessions work on, and those sessions. */
export function ProjectView({
  project,
  threads,
  inboxTasks,
  onNewThread,
  onOpenThread,
  onDeleted,
}: {
  project: ProjectInfo;
  threads: readonly ThreadInfo[];
  inboxTasks: readonly HumanTaskItem[];
  onNewThread: () => void;
  onOpenThread: (thread: ThreadInfo) => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const workspace = useWorkspace(project.workspaceId);
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const repositories = (workspace.data?.repositories ?? []).filter((repo) =>
    project.repoIds.includes(repo.id),
  );
  const sessions = threads.filter(
    (thread) => thread.projectId === project.id && !thread.archived,
  );

  return (
    <div
      data-testid="project-view"
      data-project-id={project.id}
      className="mx-auto flex w-full max-w-4xl flex-col gap-[var(--kern-space-6)] px-[var(--kern-space-6)] py-[var(--kern-space-7)]"
    >
      <header className="flex items-start justify-between gap-[var(--kern-space-4)]">
        <div className="flex min-w-0 flex-col gap-[var(--kern-space-1)]">
          <h2 className="truncate text-[length:var(--kern-font-size-2xl)] font-medium">
            {project.name}
          </h2>
          {project.goal != null && project.goal.length > 0 ? (
            <p className="max-w-3xl text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {project.goal}
            </p>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-[var(--kern-space-2)]">
          <Button
            size="sm"
            variant="primary"
            data-testid="project-new-thread"
            onClick={onNewThread}
          >
            {t("shell.sidebar.newChat")}
          </Button>
          <Menu.Root>
            <Menu.Trigger asChild>
              <Button
                size="sm"
                variant="ghost"
                className="w-7 px-0!"
                data-testid="project-more"
                aria-label={t("feature.controls.more")}
              >
                <Ellipsis aria-hidden size={16} strokeWidth={1.75} />
              </Button>
            </Menu.Trigger>
            <Menu.Content align="end">
              <Menu.Item onSelect={() => setEditing(true)}>
                {t("project.edit")}
              </Menu.Item>
              {project.isGeneral ? null : (
                <Menu.Item
                  className="text-[var(--kern-color-danger)]"
                  onSelect={() => setDeleting(true)}
                >
                  {t("project.delete")}
                </Menu.Item>
              )}
            </Menu.Content>
          </Menu.Root>
        </div>
      </header>

      {workspace.error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(workspace.error)}
        </p>
      ) : null}

      <section
        aria-labelledby="project-repos"
        className="flex flex-col gap-[var(--kern-space-2)]"
      >
        <div className="flex items-center justify-between">
          <h3
            id="project-repos"
            className="text-[length:var(--kern-font-size-md)] font-medium"
          >
            {t("project.repos")}
          </h3>
          <Button
            size="sm"
            variant="ghost"
            data-testid="project-change-repos"
            onClick={() => setEditing(true)}
          >
            {t("project.changeRepos")}
          </Button>
        </div>
        {repositories.length > 0 ? (
          <ul data-testid="project-repos" className={LIST}>
            {repositories.map((repo) => (
              <li
                key={repo.id}
                className="flex items-baseline gap-[var(--kern-space-4)] px-[var(--kern-space-2)] py-[var(--kern-space-2)]"
              >
                <span className="shrink-0">{repo.name}</span>
                <span className={`min-w-0 truncate ${MUTED}`}>{repo.path}</span>
              </li>
            ))}
          </ul>
        ) : workspace.data !== null ? (
          <p className={MUTED}>{t("project.withoutRepos")}</p>
        ) : null}
      </section>

      <ProjectKnowledge key={project.id} projectId={project.id} />

      <ProjectWorkflow
        key={project.id}
        project={project}
        repositories={repositories}
      />

      <section
        aria-labelledby="project-sessions"
        className="flex flex-col gap-[var(--kern-space-2)]"
      >
        <h3
          id="project-sessions"
          className="text-[length:var(--kern-font-size-md)] font-medium"
        >
          {t("project.sessions")}
        </h3>
        {sessions.length > 0 ? (
          <ul className={LIST}>
            {sessions.map((thread) => (
              <li key={thread.id}>
                <SessionRow
                  thread={thread}
                  waits={threadWaitsForUser(thread, inboxTasks)}
                  onOpen={() => onOpenThread(thread)}
                />
              </li>
            ))}
          </ul>
        ) : (
          <p className={MUTED}>{t("project.withoutSessions")}</p>
        )}
      </section>

      <ProjectDialog
        open={editing}
        onOpenChange={setEditing}
        workspaceId={project.workspaceId}
        project={project}
        onSaved={() => {}}
      />
      <DeleteProjectDialog
        project={project}
        open={deleting}
        onOpenChange={setDeleting}
        onDeleted={onDeleted}
      />
    </div>
  );
}
