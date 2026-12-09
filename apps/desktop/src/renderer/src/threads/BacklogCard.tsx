import type { Backlog, BacklogItem } from "protocol-ts";
import { useState } from "react";
import { Badge, Button, Textarea } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useBacklog } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { boardOpenStore } from "../state/layout-store";
import { StageDeliveryPanel } from "./StageDeliveryPanel";

const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";

function changeOf(
  item: BacklogItem,
  previous: Backlog | undefined,
): I18nKey | null {
  if (previous === undefined) {
    return null;
  }
  const before = previous.items.find((other) => other.key === item.key);
  if (before === undefined) {
    return "backlog.item.new";
  }
  const shape = ({ featureId: _, ...rest }: BacklogItem) =>
    JSON.stringify(rest);
  return shape(before) === shape(item) ? null : "backlog.item.changed";
}

/**
 * The tasks the orchestrator proposes, inside the conversation. Nothing is
 * created until the user confirms.
 */
export function BacklogCard({
  threadId,
  chatRunning,
  canPropose,
}: {
  threadId: string;
  chatRunning: boolean;
  /** There is something to build tasks from. */
  canPropose: boolean;
}) {
  const { t } = useI18n();
  const { state, error, reload } = useBacklog(threadId, chatRunning);
  const [change, setChange] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);

  if (state === null) {
    return error === null ? null : (
      <p role="alert" className={MUTED}>
        {t(error)}
      </p>
    );
  }

  const act = async (request: () => Promise<unknown>) => {
    setBusy(true);
    setFailed(null);
    try {
      await request();
      setChange(null);
    } catch (err: unknown) {
      setFailed(mapKerndErrorToI18nKey(err));
    }
    await reload();
    setBusy(false);
  };
  const client = getKerndClient();
  const propose = (message?: string) =>
    act(() =>
      client.request("thread.backlog_message", {
        threadId,
        ...(message === undefined ? {} : { message }),
      }),
    );

  const backlog = state.versions.at(-1);
  const previous = state.versions.at(-2);
  const approved = backlog?.approvedAt != null;
  const pending =
    backlog?.items.filter((item) => item.featureId == null).length ?? 0;
  const questions = backlog?.questions ?? [];
  const stages = backlog?.stages ?? [];
  const removed =
    previous?.items.filter(
      (item) => !backlog?.items.some((other) => other.key === item.key),
    ) ?? [];
  const title = (key: string) =>
    backlog?.items.find((item) => item.key === key)?.title ?? key;
  const save = (items: BacklogItem[]) =>
    act(() => client.request("thread.backlog_save", { threadId, items }));

  const notices = (
    <>
      {state.running ? (
        <p data-testid="backlog-running" className={MUTED}>
          {t("backlog.running")}
        </p>
      ) : null}
      {state.error != null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {state.error}
        </p>
      ) : null}
      {failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(failed)}
        </p>
      ) : null}
    </>
  );

  if (backlog === undefined) {
    return (
      <div className="flex flex-col items-start gap-[var(--kern-space-2)] py-[var(--kern-space-2)]">
        {notices}
        {canPropose && !state.running && !chatRunning ? (
          <Button
            size="sm"
            variant="ghost"
            data-testid="backlog-propose"
            disabled={busy}
            onClick={() => void propose()}
          >
            {t("backlog.propose")}
          </Button>
        ) : null}
      </div>
    );
  }

  return (
    <section
      data-testid="backlog-card"
      data-version={backlog.version}
      aria-label={t("backlog.title")}
      className="my-[var(--kern-space-2)] flex max-h-[45vh] flex-col gap-[var(--kern-space-3)] overflow-y-auto rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
    >
      <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
        <h3 className="text-[length:var(--kern-font-size-sm)] font-medium">
          {t("backlog.title")}
        </h3>
        <span className={MUTED}>
          {approved
            ? t("backlog.confirmed")
            : t("backlog.version", { version: backlog.version })}
        </span>
      </div>
      {backlog.summary != null ? (
        <p className="text-[length:var(--kern-font-size-sm)]">
          {backlog.summary}
        </p>
      ) : null}
      {stages.length > 0 ? (
        <ol className={`list-inside list-decimal ${MUTED}`}>
          {stages.map((stage) => (
            <li key={stage.name}>
              {stage.name}: {stage.summary}
            </li>
          ))}
        </ol>
      ) : null}
      {questions.length > 0 ? (
        <ul
          data-testid="backlog-questions"
          className="list-inside list-disc text-[length:var(--kern-font-size-sm)]"
        >
          {questions.map((question) => (
            <li key={question}>{question}</li>
          ))}
        </ul>
      ) : null}
      <ol className="flex flex-col gap-[var(--kern-space-2)]">
        {backlog.items.map((item, index) => {
          const changed = changeOf(item, previous);
          return (
            <li
              key={item.key}
              data-testid="backlog-item"
              className="flex flex-col gap-[var(--kern-space-1)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-2)]"
            >
              <div className="flex items-start justify-between gap-[var(--kern-space-2)]">
                <span className="min-w-0 text-[length:var(--kern-font-size-sm)] font-medium">
                  {index + 1}. {item.title}{" "}
                  {changed !== null ? (
                    <Badge tone="info">{t(changed)}</Badge>
                  ) : null}
                </span>
                {!approved && item.featureId == null ? (
                  <span className="flex shrink-0 gap-[var(--kern-space-1)]">
                    {index > 0 ? (
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={busy || state.running}
                        onClick={() =>
                          void save([
                            item,
                            ...backlog.items.filter((other) => other !== item),
                          ])
                        }
                      >
                        {t("backlog.item.first")}
                      </Button>
                    ) : null}
                    <Button
                      size="sm"
                      variant="ghost"
                      data-testid="backlog-item-remove"
                      disabled={
                        busy || state.running || backlog.items.length === 1
                      }
                      onClick={() =>
                        void save(
                          backlog.items
                            .filter((other) => other !== item)
                            .map((other) => ({
                              ...other,
                              dependsOn: (other.dependsOn ?? []).filter(
                                (key) => key !== item.key,
                              ),
                            })),
                        )
                      }
                    >
                      {t("backlog.item.remove")}
                    </Button>
                  </span>
                ) : null}
              </div>
              <p className={MUTED}>{item.summary}</p>
              <p className={MUTED}>
                {[
                  item.zones.map((zone) => zone.repo).join(", "),
                  item.stage ?? null,
                  (item.dependsOn ?? []).length > 0
                    ? t("backlog.item.after", {
                        tasks: (item.dependsOn ?? []).map(title).join(", "),
                      })
                    : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
            </li>
          );
        })}
      </ol>
      {removed.length > 0 ? (
        <p className={MUTED}>
          {t("backlog.removed", {
            tasks: removed.map((item) => item.title).join(", "),
          })}
        </p>
      ) : null}
      {state.versions.some((version) => version.approvedAt != null) ? (
        <StageDeliveryPanel threadId={threadId} />
      ) : null}
      {notices}
      {change !== null ? (
        <Textarea
          autoFocus
          aria-label={t("backlog.change.label")}
          placeholder={t("backlog.change.label")}
          value={change}
          onChange={(event) => setChange(event.target.value)}
        />
      ) : null}
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        {change !== null ? (
          <>
            <Button
              size="sm"
              data-testid="backlog-change-send"
              disabled={busy || state.running || change.trim() === ""}
              onClick={() => void propose(change.trim())}
            >
              {t("backlog.change.send")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setChange(null)}>
              {t("backlog.change.cancel")}
            </Button>
          </>
        ) : (
          <>
            {!approved && questions.length === 0 && pending > 0 ? (
              <Button
                size="sm"
                data-testid="backlog-confirm"
                disabled={busy || state.running}
                onClick={() =>
                  void act(async () => {
                    await client.request("thread.backlog_approve", {
                      threadId,
                      version: backlog.version,
                    });
                    boardOpenStore.set(true);
                  })
                }
              >
                {t("backlog.confirm")}
              </Button>
            ) : null}
            <Button
              size="sm"
              variant="ghost"
              data-testid="backlog-change"
              disabled={busy || state.running}
              onClick={() => setChange("")}
            >
              {questions.length > 0 ? t("backlog.answer") : t("backlog.change")}
            </Button>
          </>
        )}
      </div>
    </section>
  );
}
