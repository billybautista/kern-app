import { Ellipsis } from "lucide-react";
import type { HumanTaskItem, ProjectInfo, ThreadInfo } from "protocol-ts";
import { useState } from "react";
import { Badge, Button, Dialog, Menu } from "ui";
import {
  featureStatusKey,
  featureStatusTone,
} from "../features/feature-status";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  mapKerndErrorToI18nKey,
  notifyChatsChanged,
  useWorkspace,
} from "../kernd-data";
import {
  currentTask,
  taskIsFinished,
  threadWaitsForUser,
} from "../threads/thread-state";
import { ProjectDialog } from "./ProjectDialog";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";
const LIST =
  "flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)]";

function DeleteProjectDialog({
  project,
  open,
  onOpenChange,
  onDeleted,
}: {
  project: ProjectInfo;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);

  async function remove(): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      await getKerndClient().request("project.delete", {
        projectId: project.id,
      });
      notifyChatsChanged();
      onDeleted();
    } catch (err: unknown) {
      const key = mapKerndErrorToI18nKey(err);
      setError(key === "errors.invalidState" ? "project.delete.busy" : key);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        setError(null);
        onOpenChange(next);
      }}
    >
      <Dialog.Content data-testid="project-delete-dialog">
        <Dialog.Title>
          {t("project.delete.title", { name: project.name })}
        </Dialog.Title>
        <Dialog.Description>
          {t("project.delete.description")}
        </Dialog.Description>
        {error !== null ? (
          <p
            role="alert"
            className="mt-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(error)}
          </p>
        ) : null}
        <div className="mt-[var(--kern-space-4)] flex justify-end gap-[var(--kern-space-2)]">
          <Dialog.Close asChild>
            <Button size="sm" variant="ghost">
              {t("project.form.cancel")}
            </Button>
          </Dialog.Close>
          <Button
            size="sm"
            variant="danger"
            data-testid="project-delete-confirm"
            disabled={busy}
            onClick={() => void remove()}
          >
            {t("project.delete.confirm")}
          </Button>
        </div>
      </Dialog.Content>
    </Dialog.Root>
  );
}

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
