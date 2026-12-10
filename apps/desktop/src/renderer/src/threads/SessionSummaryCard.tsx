import {
  ClipboardList,
  GitBranch,
  ListChecks,
  SquareCheck,
  Workflow,
} from "lucide-react";
import type { ChatChangesResult } from "protocol-ts";
import { useEffect } from "react";
import { LineCounts } from "../chat/TurnWork";
import { useI18n } from "../i18n";
import { useBacklog, useBoard } from "../kernd-data";
import {
  openSessionPanel,
  type SessionPanelTab,
  sessionDetailsOpenStore,
} from "../state/layout-store";
import { workflowVersion } from "../workflow/WorkflowView";
import { partOf, partVersion } from "./plan-anchors";

const MAX_TASKS = 3;

/** An item opens its tab in the side panel and the card steps aside. */
function openFromCard(tab: SessionPanelTab): void {
  sessionDetailsOpenStore.set(false);
  openSessionPanel(tab);
}

const SECTION_TITLE =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";
const ROW =
  "kern-focus-ring flex w-full min-w-0 cursor-pointer items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] py-[var(--kern-space-1)] text-left text-[length:var(--kern-font-size-md)]";

/**
 * A small card floating over the right margin of the chat, which the chat
 * leaves free so its scrollbar stays at the window edge: what the session
 * changed, its plan and its tasks. Each row opens the matching view.
 */
export function SessionSummaryCard({
  threadId,
  repoName,
  changes,
  chatRunning,
  rightOffset,
  onVisibleChange,
}: {
  threadId: string;
  repoName: string | null;
  changes: ChatChangesResult | null;
  chatRunning: boolean;
  /** Pixels taken at the right by the side panel, so the card floats over the chat. */
  rightOffset: number;
  /** Tells the chat whether to leave room for the card. */
  onVisibleChange: (visible: boolean) => void;
}) {
  const { t } = useI18n();
  const { cards } = useBoard(threadId);
  const { state } = useBacklog(threadId, chatRunning);
  const hasChanges = changes !== null && changes.files.length > 0;
  const versions = state?.versions ?? [];
  const hasPlan = versions.length > 0;
  const hasFeatures = partVersion(versions, "features") !== undefined;
  const hasWorkflow = workflowVersion(state) !== undefined;
  // The Technical Plan is listed from when Kern starts writing its tasks.
  const latest = versions.at(-1);
  const hasTechnical =
    partVersion(versions, "technical") !== undefined ||
    (latest !== undefined && partOf(latest) === "technical" && hasFeatures);
  const visible = hasChanges || hasPlan || cards.length > 0;
  useEffect(() => {
    onVisibleChange(visible);
    return () => onVisibleChange(false);
  }, [visible, onVisibleChange]);
  if (!visible) {
    return null;
  }
  const label = [repoName, changes?.branch]
    .flatMap((part) => part ?? [])
    .join(" · ");
  const hasWork = hasPlan || cards.length > 0;
  return (
    <div
      style={{ right: `calc(${rightOffset}px + var(--kern-space-3))` }}
      className="pointer-events-none absolute top-14 z-10 w-72"
    >
      <section
        data-testid="session-summary"
        aria-label={t("session.summary.title")}
        className="pointer-events-auto flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-xl)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] p-[var(--kern-space-4)] shadow-[var(--kern-shadow-lg)]"
      >
        {hasChanges ? (
          <div className="flex flex-col gap-[var(--kern-space-1)]">
            <h3 className={SECTION_TITLE}>{t("session.panel.tab.changes")}</h3>
            <button
              type="button"
              data-testid="session-summary-changes"
              onClick={() => openFromCard("changes")}
              className={ROW}
            >
              <GitBranch
                aria-hidden
                size={16}
                strokeWidth={1.75}
                className="shrink-0"
              />
              <span className="min-w-0 flex-1 truncate">{label}</span>
              <LineCounts
                additions={changes.additions}
                deletions={changes.deletions}
              />
            </button>
          </div>
        ) : null}
        {hasChanges && hasWork ? (
          <hr className="border-[var(--kern-color-border)]" />
        ) : null}
        {hasWork ? (
          <ul className="flex flex-col">
            {hasFeatures ? (
              <li>
                <button
                  type="button"
                  data-testid="session-summary-plan"
                  onClick={() => openFromCard("plan")}
                  className={ROW}
                >
                  <ListChecks
                    aria-hidden
                    size={16}
                    strokeWidth={1.75}
                    className="shrink-0"
                  />
                  <span className="min-w-0 flex-1 truncate">
                    {t("plan.name.features")}
                  </span>
                </button>
              </li>
            ) : null}
            {hasWorkflow ? (
              <li>
                <button
                  type="button"
                  data-testid="session-summary-workflow"
                  onClick={() => openFromCard("workflow")}
                  className={ROW}
                >
                  <Workflow
                    aria-hidden
                    size={16}
                    strokeWidth={1.75}
                    className="shrink-0"
                  />
                  <span className="min-w-0 flex-1 truncate">
                    {t("session.summary.workflow")}
                  </span>
                </button>
              </li>
            ) : null}
            {hasTechnical ? (
              <li>
                <button
                  type="button"
                  data-testid="session-summary-technical"
                  onClick={() => openFromCard("technical")}
                  className={ROW}
                >
                  <ClipboardList
                    aria-hidden
                    size={16}
                    strokeWidth={1.75}
                    className="shrink-0"
                  />
                  <span className="min-w-0 flex-1 truncate">
                    {t("plan.name.technical")}
                  </span>
                </button>
              </li>
            ) : null}
            {cards.slice(0, MAX_TASKS).map((card) => (
              <li key={card.feature.id}>
                <button
                  type="button"
                  data-testid="session-summary-task"
                  onClick={() => openFromCard("tasks")}
                  className={ROW}
                >
                  <SquareCheck
                    aria-hidden
                    size={16}
                    strokeWidth={1.75}
                    className="shrink-0"
                  />
                  <span className="min-w-0 flex-1 truncate">
                    {card.feature.title}
                  </span>
                </button>
              </li>
            ))}
            {cards.length > MAX_TASKS ? (
              <li>
                <button
                  type="button"
                  onClick={() => openFromCard("tasks")}
                  className={`${ROW} text-[var(--kern-color-text-muted)]`}
                >
                  {t("session.summary.viewAll")}
                </button>
              </li>
            ) : null}
          </ul>
        ) : null}
      </section>
    </div>
  );
}
