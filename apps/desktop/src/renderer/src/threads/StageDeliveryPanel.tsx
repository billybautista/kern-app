import type { StageDelivery, ThreadWavesResult } from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import { Button, Textarea } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { onWorkChanged } from "../kernd-data/live-reload";

const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";
const POLL_MS = 3000;

const REASONS: Record<string, I18nKey> = {
  dependencies: "delivery.queued.dependencies",
  blocked: "delivery.queued.blocked",
  zone: "delivery.queued.zone",
  concurrency: "delivery.queued.concurrency",
  pending_decisions: "delivery.queued.decisions",
};

/**
 * How the confirmed tasks are doing and, once all are integrated, the pull
 * requests Kern opened.
 */
export function StageDeliveryPanel({ threadId }: { threadId: string }) {
  const { t } = useI18n();
  const client = getKerndClient();
  const [stage, setStage] = useState<StageDelivery | null>(null);
  const [waves, setWaves] = useState<ThreadWavesResult | null>(null);
  const [problem, setProblem] = useState<{ key: string; note: string } | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);

  const load = useCallback(async () => {
    try {
      const [next, plan] = await Promise.all([
        client.request("thread.delivery_get", { threadId }),
        client.request("thread.waves", { threadId }),
      ]);
      setStage(next);
      setWaves(plan);
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    }
  }, [client, threadId]);

  const delivered = stage?.approvedAt != null;
  useEffect(() => {
    void load();
    const stop = onWorkChanged(client, () => void load());
    // The session branch moves without a notification of its own.
    const timer = delivered ? null : setInterval(() => void load(), POLL_MS);
    return () => {
      stop();
      if (timer !== null) {
        clearInterval(timer);
      }
    };
  }, [client, delivered, load]);

  const act = async (request: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await request();
      setProblem(null);
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    }
    await load();
    setBusy(false);
  };

  if (stage === null || stage.tasks.length === 0) {
    return error === null ? null : (
      <p role="alert" className={MUTED}>
        {t(error)}
      </p>
    );
  }
  const integrated = stage.tasks.filter((task) => task.status === "completed");
  const title = (key: string) =>
    stage.tasks.find((task) => task.key === key)?.title ?? key;

  return (
    <div
      data-testid="stage-delivery"
      className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-2)]"
    >
      <p className="text-[length:var(--kern-font-size-sm)]">
        {t("delivery.progress", {
          done: integrated.length,
          total: stage.tasks.length,
        })}
      </p>
      {(waves?.queued ?? []).map((queued) => (
        <p key={queued.key} className={MUTED}>
          {title(queued.key)}:{" "}
          {t(REASONS[queued.reason] ?? "delivery.queued.dependencies")}
        </p>
      ))}
      {delivered ? (
        <ul className="flex flex-col gap-[var(--kern-space-1)]">
          {stage.prs.map((pr) => (
            <li key={pr.url}>
              <a
                className="text-[length:var(--kern-font-size-sm)] underline"
                href={pr.url}
                target="_blank"
                rel="noreferrer"
              >
                {t("delivery.pr", { repo: pr.repo })}
              </a>
            </li>
          ))}
        </ul>
      ) : null}
      {!stage.ready && stage.heads.length > 0 ? (
        <div>
          <Button
            size="sm"
            disabled={busy || stage.verifying === true}
            onClick={() =>
              void act(() =>
                client.request("thread.delivery_verify", { threadId }),
              )
            }
          >
            {t(stage.verifying ? "delivery.verifying" : "delivery.verify")}
          </Button>
          {stage.verificationError ? (
            <p role="alert" className={MUTED}>
              {stage.verificationError}
            </p>
          ) : null}
        </div>
      ) : null}
      {stage.ready && !delivered ? (
        <>
          {/* Kern opens them by itself; the button only retries a failure. */}
          <p className="text-[length:var(--kern-font-size-sm)] font-medium">
            {t("delivery.ready")}
          </p>
          <p className={MUTED}>{t("delivery.opening")}</p>
          <div>
            <Button
              size="sm"
              variant="ghost"
              data-testid="stage-approve"
              disabled={busy}
              onClick={() =>
                void act(() =>
                  client.request("thread.delivery_approve", {
                    threadId,
                    heads: stage.heads,
                    verified: true,
                  }),
                )
              }
            >
              {t("delivery.approve")}
            </Button>
          </div>
        </>
      ) : null}
      {integrated.map((task) => (
        <div key={task.key} className="flex flex-col gap-[var(--kern-space-1)]">
          <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
            <span className={MUTED}>{task.title}</span>
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => setProblem({ key: task.key, note: "" })}
            >
              {t("delivery.problem")}
            </Button>
          </div>
          {problem?.key === task.key ? (
            <>
              <Textarea
                autoFocus
                aria-label={t("delivery.problem.label")}
                placeholder={t("delivery.problem.label")}
                value={problem.note}
                onChange={(event) =>
                  setProblem({ key: task.key, note: event.target.value })
                }
              />
              <div className="flex gap-[var(--kern-space-2)]">
                <Button
                  size="sm"
                  disabled={busy || problem.note.trim() === ""}
                  onClick={() =>
                    void act(() =>
                      client.request("thread.delivery_reject", {
                        threadId,
                        key: task.key,
                        note: problem.note.trim(),
                      }),
                    )
                  }
                >
                  {t("delivery.problem.send")}
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => setProblem(null)}
                >
                  {t("backlog.change.cancel")}
                </Button>
              </div>
            </>
          ) : null}
        </div>
      ))}
      {error !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(error)}
        </p>
      ) : null}
    </div>
  );
}
