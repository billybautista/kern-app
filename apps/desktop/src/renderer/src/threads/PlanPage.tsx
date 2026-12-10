import { ListChecks } from "lucide-react";
import type { ReactNode } from "react";
import { Toggle } from "ui";
import { useI18n } from "../i18n";
import { useBacklog } from "../kernd-data";
import { PlanView } from "./PlanView";
import { shownVersion } from "./plan-anchors";
import { planTitleKey } from "./plan-history";

const CRUMB =
  "kern-focus-ring max-w-48 shrink-0 cursor-pointer truncate rounded-[var(--kern-radius-sm)] text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)] transition-colors hover:text-[var(--kern-color-text)]";

function Separator() {
  return (
    <span
      aria-hidden
      className="-mx-[var(--kern-space-1)] text-[var(--kern-color-text-muted)]"
    >
      /
    </span>
  );
}

/**
 * A subpage of a session: `project / session / plan`. The session crumb goes
 * back to the chat; `children` is the page body.
 */
export function SessionSubpage({
  projectName,
  threadTitle,
  pageTitle,
  onBack,
  onProject,
  wide = false,
  aside = null,
  children,
}: {
  projectName: string | null;
  threadTitle: string;
  pageTitle: string;
  onBack: () => void;
  onProject: () => void;
  wide?: boolean;
  /** Shown beside the page, full height, such as the task open from a board. */
  aside?: ReactNode;
  children: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <div
      data-testid="session-subpage"
      className="flex h-full min-h-0 min-w-0 flex-1 flex-col"
    >
      <header className="flex h-11 shrink-0 items-center gap-[var(--kern-space-3)] border-b border-[var(--kern-color-border)] pl-[var(--kern-space-6)] pr-[var(--kern-space-3)]">
        <nav
          aria-label={t("shell.breadcrumbAria")}
          className="flex min-w-0 items-center gap-[var(--kern-space-3)]"
        >
          {projectName !== null ? (
            <>
              <button type="button" onClick={onProject} className={CRUMB}>
                {projectName}
              </button>
              <Separator />
            </>
          ) : null}
          <button
            type="button"
            data-testid="subpage-back"
            onClick={onBack}
            className={`${CRUMB} max-w-64`}
          >
            {threadTitle}
          </button>
          <Separator />
          <h2
            aria-current="page"
            className="truncate text-[length:var(--kern-font-size-md)] font-medium"
          >
            {pageTitle}
          </h2>
        </nav>
      </header>
      <div className="flex min-h-0 flex-1">
        <div className="min-h-0 min-w-0 flex-1 overflow-y-auto">
          <div
            className={`mx-auto w-full ${wide ? "max-w-7xl" : "max-w-4xl"} px-[var(--kern-space-6)] py-[var(--kern-space-6)] [overflow-wrap:anywhere]`}
          >
            {children}
          </div>
        </div>
        {aside}
      </div>
    </div>
  );
}

/** The whole plan of a session as a page of its own. */
export function PlanPage({
  threadId,
  chatRunning,
  onConfirmed,
}: {
  threadId: string;
  chatRunning: boolean;
  onConfirmed: () => void;
}) {
  const { t } = useI18n();
  const { state, reload } = useBacklog(threadId, chatRunning);
  if (state === null || state.versions.length === 0) {
    return null;
  }
  return (
    <div className="flex flex-col gap-[var(--kern-space-5)]">
      <h1 className="font-[family-name:var(--kern-font-plan)] text-[length:var(--kern-font-size-3xl)] font-semibold leading-9 tracking-normal">
        {t(planTitleKey(shownVersion(state.versions)))}
      </h1>
      <PlanView
        threadId={threadId}
        state={state}
        reload={reload}
        onConfirmed={onConfirmed}
      />
    </div>
  );
}

/** The icon of the chat header that opens the plan page. Absent until there is a plan. */
export function PlanPageButton({
  threadId,
  chatRunning,
  onOpen,
}: {
  threadId: string;
  chatRunning: boolean;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const { state } = useBacklog(threadId, chatRunning);
  if (state === null || state.versions.length === 0) {
    return null;
  }
  return (
    <Toggle
      aria-label={t("plan.openPage")}
      title={t("plan.openPage")}
      data-testid="plan-page-open"
      pressed={false}
      onPressedChange={onOpen}
      className="h-7 w-7 px-0!"
    >
      <ListChecks aria-hidden size={18} strokeWidth={1.75} />
    </Toggle>
  );
}
