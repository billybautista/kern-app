import { Ellipsis } from "lucide-react";
import type {
  BoardCard,
  BoardColumnInfo,
  BoardWaitInfo,
  ProjectInfo,
} from "protocol-ts";
import { useState } from "react";
import { Badge, type BadgeTone, Button, Dialog, Menu, Tabs } from "ui";
import { DecisionCard, PendingDecisions } from "../features/PendingDecisions";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  mapKerndErrorToI18nKey,
  notifyChatsChanged,
  type UseInboxResult,
  useBoard,
  useWorkspace,
} from "../kernd-data";
import { ProjectDialog } from "./ProjectDialog";

const COLUMNS: ReadonlyArray<{ id: BoardColumnInfo; labelKey: I18nKey }> = [
  { id: "todo", labelKey: "board.column.todo" },
  { id: "in_progress", labelKey: "board.column.inProgress" },
  { id: "review", labelKey: "board.column.review" },
  { id: "done", labelKey: "board.column.done" },
];

const WAITS: Record<BoardWaitInfo, { labelKey: I18nKey; tone: BadgeTone }> = {
  user: { labelKey: "board.wait.user", tone: "warning" },
  agent_slot: { labelKey: "board.wait.agentSlot", tone: "info" },
  heavy_slot: { labelKey: "board.wait.heavySlot", tone: "info" },
  usage_limit: { labelKey: "board.wait.usageLimit", tone: "info" },
  paused: { labelKey: "board.wait.paused", tone: "neutral" },
  blocked: { labelKey: "board.wait.blocked", tone: "danger" },
  interrupted: { labelKey: "board.wait.interrupted", tone: "warning" },
  failed: { labelKey: "board.wait.failed", tone: "danger" },
};

function TaskSummary({
  card,
  repoNames,
  onOpen,
  asRow = false,
}: {
  card: BoardCard;
  repoNames: ReadonlyMap<string, string>;
  onOpen: () => void;
  asRow?: boolean;
}) {
  const { t } = useI18n();
  const wait = card.waitingFor != null ? WAITS[card.waitingFor] : null;
  const details = [
    ...card.repoIds.flatMap((id) => repoNames.get(id) ?? []),
    ...(card.subtasksTotal > 0
      ? [
          t("feature.tasks.count", {
            done: card.subtasksDone,
            total: card.subtasksTotal,
          }),
        ]
      : []),
  ];
  return (
    <button
      type="button"
      data-testid="board-card"
      data-feature-id={card.feature.id}
      data-column={card.column}
      draggable={false}
      onClick={onOpen}
      className={`kern-focus-ring flex w-full cursor-pointer text-left transition-colors ${
        asRow
          ? "items-center gap-[var(--kern-space-4)] px-[var(--kern-space-2)] py-[var(--kern-space-3)] hover:bg-[var(--kern-color-surface)]"
          : "flex-col items-start gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-3)] hover:border-[var(--kern-color-border-strong)]"
      }`}
    >
      <span
        className={`flex min-w-0 flex-col gap-[var(--kern-space-1)] ${asRow ? "flex-1" : "w-full"}`}
      >
        <span className="break-words">{card.feature.title}</span>
        {card.stepLabel != null && card.column !== "done" ? (
          <span
            data-testid="board-card-step"
            className="text-[length:var(--kern-font-size-sm)]"
          >
            {card.stepLabel}
          </span>
        ) : null}
        {details.length > 0 ? (
          <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {details.join(" · ")}
          </span>
        ) : null}
      </span>
      {wait !== null ? (
        <Badge tone={wait.tone} data-testid="board-card-wait">
          {t(wait.labelKey)}
        </Badge>
      ) : null}
      {card.feature.status === "cancelled" ? (
        <Badge tone="neutral">{t("feature.status.cancelled")}</Badge>
      ) : null}
    </button>
  );
}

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

export function ProjectView({
  project,
  inbox,
  onNewThread,
  onOpenFeature,
  onDeleted,
}: {
  project: ProjectInfo;
  inbox: UseInboxResult;
  onNewThread: () => void;
  onOpenFeature: (featureId: string) => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const board = useBoard(project.id);
  const workspace = useWorkspace(project.workspaceId);
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const repoNames = new Map(
    (workspace.data?.repositories ?? []).map((repo) => [repo.id, repo.name]),
  );
  const titles = new Map(
    board.cards.map((card) => [card.feature.id, card.feature.title]),
  );
  const decisions = inbox.tasks.filter((task) => titles.has(task.featureId));
  const columns = COLUMNS.map((column) => ({
    ...column,
    cards: board.cards.filter((card) => card.column === column.id),
  }));
  const summary = (card: BoardCard, asRow = false) => (
    <li key={card.threadId}>
      <TaskSummary
        card={card}
        repoNames={repoNames}
        asRow={asRow}
        onOpen={() => onOpenFeature(card.feature.id)}
      />
    </li>
  );

  return (
    <div
      data-testid="project-view"
      data-project-id={project.id}
      className="flex min-h-full flex-col gap-[var(--kern-space-5)] px-[var(--kern-space-6)] py-[var(--kern-space-6)]"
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

      {board.error !== null || inbox.error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(board.error ?? inbox.error ?? "errors.generic")}
        </p>
      ) : null}

      <div className="max-w-3xl empty:hidden">
        <PendingDecisions tasks={decisions}>
          {(task) => (
            <DecisionCard
              key={task.id}
              task={task}
              featureLabel={titles.get(task.featureId)}
              onOpenFeature={onOpenFeature}
              onDone={inbox.reload}
            />
          )}
        </PendingDecisions>
      </div>

      <Tabs.Root
        defaultValue="board"
        className="flex flex-1 flex-col gap-[var(--kern-space-4)]"
      >
        <Tabs.List aria-label={t("board.viewAria")}>
          <Tabs.Trigger value="board">{t("board.view.board")}</Tabs.Trigger>
          <Tabs.Trigger value="list">{t("board.view.list")}</Tabs.Trigger>
        </Tabs.List>
        <Tabs.Content value="board" className="flex-1 overflow-x-auto">
          <div className="grid min-w-[52rem] grid-cols-4 gap-[var(--kern-space-4)]">
            {columns.map((column) => (
              <section
                key={column.id}
                data-testid="board-column"
                data-column={column.id}
                aria-labelledby={`board-column-${column.id}`}
                className="flex min-w-0 flex-col gap-[var(--kern-space-3)]"
              >
                <h3
                  id={`board-column-${column.id}`}
                  className="flex gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] pb-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium"
                >
                  {t(column.labelKey)}
                  <span className="tabular-nums text-[var(--kern-color-text-muted)]">
                    {column.cards.length}
                  </span>
                </h3>
                <ul className="flex flex-col gap-[var(--kern-space-2)]">
                  {column.cards.map((card) => summary(card))}
                </ul>
              </section>
            ))}
          </div>
          {!board.loading &&
          board.error === null &&
          board.cards.length === 0 ? (
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("board.empty")}
            </p>
          ) : null}
        </Tabs.Content>
        <Tabs.Content value="list">
          <div className="flex max-w-3xl flex-col gap-[var(--kern-space-5)]">
            {columns
              .filter((column) => column.cards.length > 0)
              .map((column) => (
                <section
                  key={column.id}
                  aria-labelledby={`board-list-${column.id}`}
                  className="flex flex-col gap-[var(--kern-space-2)]"
                >
                  <h3
                    id={`board-list-${column.id}`}
                    className="text-[length:var(--kern-font-size-sm)] font-medium"
                  >
                    {t(column.labelKey)}
                  </h3>
                  <ul className="flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)]">
                    {column.cards.map((card) => summary(card, true))}
                  </ul>
                </section>
              ))}
            {!board.loading &&
            board.error === null &&
            board.cards.length === 0 ? (
              <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                {t("board.empty")}
              </p>
            ) : null}
          </div>
        </Tabs.Content>
      </Tabs.Root>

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
