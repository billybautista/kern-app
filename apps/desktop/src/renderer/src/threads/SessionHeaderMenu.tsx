import {
  GitBranch,
  ListChecks,
  ListTodo,
  type LucideIcon,
  SquareKanban,
} from "lucide-react";
import type { ChatChangesResult } from "protocol-ts";
import type { ReactNode } from "react";
import { Popover } from "ui";
import { LineCounts } from "../chat/TurnWork";
import { useI18n } from "../i18n";
import { useBacklog } from "../kernd-data";

function MenuRow({
  icon: Icon,
  testId,
  onSelect,
  children,
}: {
  icon: LucideIcon;
  testId?: string;
  onSelect: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      data-testid={testId}
      onClick={onSelect}
      className="kern-focus-ring flex w-full cursor-pointer items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-md)] transition-colors hover:bg-[var(--kern-color-surface)]"
    >
      <Icon aria-hidden size={16} strokeWidth={1.75} className="shrink-0" />
      {children}
    </button>
  );
}

function SectionTitle({ children }: { children: ReactNode }) {
  return (
    <h3 className="px-[var(--kern-space-2)] pb-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
      {children}
    </h3>
  );
}

export interface SessionHeaderMenuProps {
  /** The session has a plan to open. */
  hasPlan: boolean;
  changes: ChatChangesResult | null;
  /** The repository the chat works on, shown before the branch. */
  repoName: string | null;
  /** A task of the session is open but hidden. */
  canShowTask: boolean;
  /** The board is closed, so the tasks have no place to be seen. */
  canShowBoard: boolean;
  onOpenPlan: () => void;
  onShowTask: () => void;
  onShowBoard: () => void;
  onOpenChanges: () => void;
}

/**
 * One button in the header of a session that gathers what used to be loose
 * there: the plan, the tasks and the changes of the chat.
 */
export function SessionHeaderMenu({
  hasPlan,
  changes,
  repoName,
  canShowTask,
  canShowBoard,
  onOpenPlan,
  onShowTask,
  onShowBoard,
  onOpenChanges,
}: SessionHeaderMenuProps) {
  const { t } = useI18n();
  const hasTasks = canShowTask || canShowBoard;

  if (!hasPlan && !hasTasks && changes === null) {
    return null;
  }

  const branch = [repoName, changes?.branch].filter(
    (part): part is string => part != null && part !== "",
  );

  return (
    <Popover.Root>
      <Popover.Trigger asChild>
        <button
          type="button"
          data-testid="session-menu"
          aria-label={t("session.menu.open")}
          title={t("session.menu.open")}
          className="kern-focus-ring flex h-7 w-7 cursor-pointer items-center justify-center rounded-[var(--kern-radius-sm)] text-[var(--kern-color-text-muted)] transition-colors hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)] data-[state=open]:bg-[var(--kern-color-surface)] data-[state=open]:text-[var(--kern-color-text)]"
        >
          <ListChecks aria-hidden size={18} strokeWidth={1.75} />
        </button>
      </Popover.Trigger>
      <Popover.Content
        align="end"
        className="flex w-80 flex-col gap-[var(--kern-space-3)] p-[var(--kern-space-3)]"
      >
        {hasPlan || hasTasks ? (
          <section className="flex flex-col">
            {hasPlan ? (
              <MenuRow
                icon={ListChecks}
                testId="plan-page-open"
                onSelect={onOpenPlan}
              >
                {t("plan.openPage")}
              </MenuRow>
            ) : null}
            {canShowBoard ? (
              <MenuRow
                icon={SquareKanban}
                testId="session-board-open"
                onSelect={onShowBoard}
              >
                {t("board.open")}
              </MenuRow>
            ) : null}
            {canShowTask ? (
              <MenuRow icon={ListTodo} onSelect={onShowTask}>
                {t("session.task.show")}
              </MenuRow>
            ) : null}
          </section>
        ) : null}
        {changes !== null ? (
          <section className="flex flex-col">
            <SectionTitle>{t("feature.changes.title")}</SectionTitle>
            <MenuRow
              icon={GitBranch}
              testId="chat-changes"
              onSelect={onOpenChanges}
            >
              <span className="min-w-0 flex-1 truncate">
                {branch.length > 0
                  ? branch.join(" · ")
                  : t("chat.changes.title")}
              </span>
              <LineCounts
                additions={changes.additions}
                deletions={changes.deletions}
              />
            </MenuRow>
          </section>
        ) : null}
      </Popover.Content>
    </Popover.Root>
  );
}

/** The menu of a session that has a thread, which is where a plan can exist. */
export function ThreadHeaderMenu({
  threadId,
  chatRunning,
  ...rest
}: Omit<SessionHeaderMenuProps, "hasPlan"> & {
  threadId: string;
  chatRunning: boolean;
}) {
  const { state } = useBacklog(threadId, chatRunning);
  return (
    <SessionHeaderMenu hasPlan={(state?.versions.length ?? 0) > 0} {...rest} />
  );
}
