import type {
  CoordinatorNotice,
  CoordinatorNoticeItem,
  HumanTaskItem,
} from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import { DecisionCard } from "../features/PendingDecisions";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";

/** Start of a system message that carries the Coordinator's notices. */
export const COORDINATOR_NOTICE_PREFIX = "[kern:notice]";
/** The hidden message that asks the Coordinator to sum up the session. */
export const KERN_SUMMARY = "[kern:summary]";

/** The notices a system message carries, or `null` when it is not one. */
export function parseCoordinatorNotices(
  text: string,
): CoordinatorNoticeItem[] | null {
  if (!text.startsWith(COORDINATOR_NOTICE_PREFIX)) {
    return null;
  }
  try {
    const parsed: unknown = JSON.parse(
      text.slice(COORDINATOR_NOTICE_PREFIX.length),
    );
    return Array.isArray(parsed) ? (parsed as CoordinatorNoticeItem[]) : null;
  } catch {
    return null;
  }
}

function NoticeLine({ notice }: { notice: CoordinatorNotice }) {
  const { t } = useI18n();
  switch (notice.type) {
    case "pull_request_open":
      return (
        <>
          {t("chat.notice.pullRequestOpen", { task: notice.task })}{" "}
          {notice.urls.map((url, index) => (
            <a
              key={url}
              href={url}
              rel="noreferrer noopener"
              target="_blank"
              className="text-[var(--kern-color-accent-text)] underline"
            >
              {notice.urls.length > 1
                ? t("chat.notice.pullRequestN", { n: index + 1 })
                : t("chat.notice.pullRequest")}
            </a>
          ))}
        </>
      );
    case "halfway":
      return (
        <>
          {t("chat.notice.halfway", {
            finished: notice.finished,
            total: notice.total,
          })}
        </>
      );
    case "ready_to_merge":
      return <>{t("chat.notice.readyToMerge", { count: notice.count })}</>;
    case "blocked":
      return (
        <>
          {t(notice.failed ? "chat.notice.failed" : "chat.notice.blocked", {
            task: notice.task,
          })}
        </>
      );
    case "needs_you":
      return (
        <>{t("chat.notice.needsYou", { task: notice.task, ask: notice.ask })}</>
      );
    case "model_changed":
      return (
        <>
          {t("chat.notice.modelChanged", {
            agent: notice.agent,
            task: notice.task,
            from: notice.from,
            to: notice.to,
          })}
        </>
      );
    case "all_done":
      return <>{t("chat.notice.allDone", { total: notice.total })}</>;
  }
}

/** The decision a task waits for, while it still waits. */
function NoticeDecision({
  featureId,
  taskId,
  onOpenFeature,
}: {
  featureId: string;
  taskId: string;
  onOpenFeature: (featureId: string) => void;
}) {
  const [task, setTask] = useState<HumanTaskItem | null>(null);
  const load = useCallback(async () => {
    try {
      const { tasks } = await getKerndClient().request("inbox.list", {
        featureId,
      });
      setTask(
        tasks.find((item) => item.id === taskId && item.status === "pending") ??
          null,
      );
    } catch {
      setTask(null);
    }
  }, [featureId, taskId]);
  useEffect(() => {
    void load();
    return getKerndClient().on("task.resolved", (params) => {
      if (params.task.id === taskId) {
        setTask(null);
      }
    });
  }, [load, taskId]);
  if (task === null) {
    return null;
  }
  return (
    <div className="mt-[var(--kern-space-2)]">
      <DecisionCard
        task={task}
        featureLabel={undefined}
        onOpenFeature={onOpenFeature}
        onDone={() => void load()}
      />
    </div>
  );
}

/**
 * What the Coordinator tells about the work of the session: one line per
 * fact, and the decision a task waits for, to answer it here.
 */
export function CoordinatorNotices({
  items,
  onOpenFeature,
}: {
  items: readonly CoordinatorNoticeItem[];
  onOpenFeature: ((featureId: string) => void) | null;
}) {
  return (
    <ul
      data-testid="coordinator-notices"
      className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
    >
      {items.map((item) => (
        <li
          key={item.key}
          data-testid="coordinator-notice"
          data-notice={item.notice.type}
        >
          <NoticeLine notice={item.notice} />
          {item.notice.type === "needs_you" && onOpenFeature !== null ? (
            <NoticeDecision
              featureId={item.notice.featureId}
              taskId={item.notice.taskId}
              onOpenFeature={onOpenFeature}
            />
          ) : null}
        </li>
      ))}
    </ul>
  );
}
