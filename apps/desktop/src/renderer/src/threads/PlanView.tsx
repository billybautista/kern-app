import { Check, Minus } from "lucide-react";
import type {
  Backlog,
  BacklogItem,
  BacklogKind,
  BacklogPhase,
  PlanEdit,
  ThreadBacklogVersionsResult,
  ThreadWavesResult,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Badge, Button, Select } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { boardOpenStore } from "../state/layout-store";
import { PlanChangeComposer } from "./PlanChangeComposer";
import { PlanVersionHistory } from "./PlanVersionHistory";

const MUTED =
  "text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)]";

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

const KIND_KEYS: Record<BacklogKind, I18nKey> = {
  task: "plan.kindName.task",
  set: "plan.kindName.set",
  stages: "plan.kindName.stages",
};

/**
 * What the user changed in the plan itself. A change to an agent's model or
 * rules changes the workflow, which shows in the agent's own panel.
 */
function describeEdit(
  edit: PlanEdit,
  t: ReturnType<typeof useI18n>["t"],
): string | null {
  if (edit.type !== "classified") {
    return null;
  }
  return t("plan.edit.classified", {
    from: t(KIND_KEYS[edit.from]),
    to: t(KIND_KEYS[edit.to]),
  });
}

const CONFIRM_KEYS: Record<BacklogPhase, I18nKey> = {
  understanding: "plan.confirm.understanding",
  workflow: "plan.confirm.workflow",
  tasks: "backlog.confirm",
};

const SECTION_HEADING =
  "text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wider text-[var(--kern-color-text-muted)]";

function UnderstandingBlock({
  understanding,
}: {
  understanding: NonNullable<Backlog["understanding"]>;
}) {
  const { t } = useI18n();
  const scope = understanding.scope ?? [];
  const outOfScope = understanding.outOfScope ?? [];
  const assumptions = understanding.assumptions ?? [];
  return (
    <section
      data-testid="plan-understanding"
      className="flex flex-col gap-[var(--kern-space-6)]"
    >
      <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] border-l-[3px] border-l-[var(--kern-color-accent)] bg-[var(--kern-color-surface)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
        <h4 className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wider text-[var(--kern-color-accent-text)]">
          {t("plan.understanding.goal")}
        </h4>
        <p className="leading-relaxed">{understanding.goal}</p>
      </div>
      {scope.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-3)]">
          <h4 className={SECTION_HEADING}>{t("plan.understanding.scope")}</h4>
          <ul className="flex flex-col gap-[var(--kern-space-3)]">
            {scope.map((entry) => (
              <li
                key={entry}
                className="flex items-start gap-[var(--kern-space-3)] leading-relaxed"
              >
                <Check
                  aria-hidden
                  size={18}
                  strokeWidth={2.25}
                  className="mt-[0.25em] shrink-0 text-[var(--kern-color-accent-text)]"
                />
                <span>{entry}</span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      {outOfScope.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-3)]">
          <h4 className={SECTION_HEADING}>
            {t("plan.understanding.outOfScope")}
          </h4>
          <ul className="flex flex-col gap-[var(--kern-space-2)]">
            {outOfScope.map((entry) => (
              <li
                key={entry}
                className="flex items-start gap-[var(--kern-space-3)] leading-relaxed text-[var(--kern-color-text-muted)]"
              >
                <Minus
                  aria-hidden
                  size={18}
                  strokeWidth={2}
                  className="mt-[0.25em] shrink-0"
                />
                <span>{entry}</span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      {assumptions.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-bg-sunken)] px-[var(--kern-space-4)] py-[var(--kern-space-5)]">
          <h4 className={SECTION_HEADING}>
            {t("plan.understanding.assumptions")}
          </h4>
          <ul className="flex list-outside list-disc flex-col gap-[var(--kern-space-1)] pl-[var(--kern-space-5)] text-[length:var(--kern-font-size-md)] leading-relaxed text-[var(--kern-color-text-muted)]">
            {assumptions.map((entry) => (
              <li key={entry}>{entry}</li>
            ))}
          </ul>
        </div>
      ) : null}
    </section>
  );
}

/**
 * The whole plan of a session: every task with its criteria, what it waits for
 * and the wave it runs in, plus the advice on the workflow. It is where the
 * user confirms or asks for changes.
 */
export function PlanView({
  threadId,
  state,
  reload,
  onConfirmed,
  fixedFooter = false,
}: {
  threadId: string;
  state: ThreadBacklogVersionsResult;
  reload: () => Promise<void>;
  /** The user confirmed the plan: the board is what to look at now. */
  onConfirmed: () => void;
  /** The view fills its parent: the plan scrolls and the chat box stays in place below it. */
  fixedFooter?: boolean;
}) {
  const { t } = useI18n();
  const client = getKerndClient();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  const [waves, setWaves] = useState<ThreadWavesResult | null>(null);

  const backlog = state.versions.at(-1);
  const previous = state.versions.at(-2);
  const version = backlog?.version;
  useEffect(() => {
    if (version === undefined) {
      return;
    }
    let current = true;
    client
      .request("thread.waves", { threadId })
      .then((next) => {
        if (current) {
          setWaves(next);
        }
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [client, threadId, version]);

  if (backlog === undefined) {
    return null;
  }
  const act = async (request: () => Promise<unknown>) => {
    setBusy(true);
    setFailed(null);
    try {
      await request();
    } catch (err: unknown) {
      setFailed(mapKerndErrorToI18nKey(err));
    }
    await reload();
    setBusy(false);
  };
  const propose = (message: string) =>
    act(() => client.request("thread.backlog_message", { threadId, message }));
  const save = (items: BacklogItem[]) =>
    act(() => client.request("thread.backlog_save", { threadId, items }));

  const classify = (kind: BacklogKind) =>
    act(() =>
      client.request("thread.plan_classify", {
        threadId,
        version: backlog.version,
        kind,
      }),
    );
  const approved = backlog.approvedAt != null;
  const edit = backlog.edit == null ? null : describeEdit(backlog.edit, t);
  const phase: BacklogPhase = backlog.phase ?? "tasks";
  const understanding = backlog.understanding ?? null;
  const pending = backlog.items.filter((item) => item.featureId == null).length;
  const stages = backlog.stages ?? [];
  const editable = !approved && !state.running && !busy;
  const kind: BacklogKind = backlog.kind ?? "set";
  const removed =
    previous?.items.filter(
      (item) => !backlog.items.some((other) => other.key === item.key),
    ) ?? [];
  const title = (key: string) =>
    backlog.items.find((item) => item.key === key)?.title ?? key;
  const waveOf = (key: string) => {
    const index = waves?.waves.findIndex((wave) => wave.includes(key)) ?? -1;
    return index < 0 ? null : index + 1;
  };

  const footer = approved ? null : (
    <PlanChangeComposer
      fixed={fixedFooter}
      actions={
        phase !== "workflow" && (phase !== "tasks" || pending > 0) ? (
          <div className="flex flex-wrap gap-[var(--kern-space-2)]">
            <Button
              size="md"
              variant="primary"
              className="rounded-[var(--kern-radius-full)]! px-[var(--kern-space-4)]!"
              data-testid="backlog-confirm"
              disabled={busy || state.running}
              onClick={() =>
                void act(async () => {
                  await client.request("thread.backlog_approve", {
                    threadId,
                    version: backlog.version,
                  });
                  if (phase === "tasks") {
                    boardOpenStore.set(true);
                    onConfirmed();
                  }
                })
              }
            >
              {t(CONFIRM_KEYS[phase])}
            </Button>
          </div>
        ) : null
      }
      disabled={busy}
      running={state.running}
      onSend={propose}
    />
  );

  const body = (
    <div
      data-testid="plan-view"
      data-version={backlog.version}
      className="mx-auto flex min-h-full w-full max-w-3xl flex-col gap-[var(--kern-space-5)] px-[var(--kern-space-2)] font-[family-name:var(--kern-font-plan)] text-[length:var(--kern-font-size-lg)] leading-6"
    >
      <div className="-mb-[var(--kern-space-2)] flex justify-end empty:hidden">
        <PlanVersionHistory versions={state.versions} current={backlog} />
      </div>
      {phase === "tasks" ? (
        <div
          data-testid="plan-classify"
          className="flex flex-col gap-[var(--kern-space-1)]"
        >
          <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
            <span className="font-semibold">{t("plan.classify.label")}</span>
            {approved ? (
              <Badge tone="neutral">{t(KIND_KEYS[kind])}</Badge>
            ) : (
              <Select
                aria-label={t("plan.classify.aria")}
                value={kind}
                disabled={!editable}
                options={(["task", "set", "stages"] as const).map((option) => ({
                  value: option,
                  label: t(KIND_KEYS[option]),
                  // Stages are proposed by the orchestrator, never invented here.
                  disabled: option === "stages" && kind !== "stages",
                }))}
                onValueChange={(next) => {
                  if (next !== kind) {
                    void classify(next as BacklogKind);
                  }
                }}
              />
            )}
          </div>
          {!approved && kind === "set" && backlog.items.length > 1 ? (
            <p className={MUTED}>{t("plan.classify.hint")}</p>
          ) : null}
        </div>
      ) : null}
      {edit !== null ? (
        <p data-testid="plan-edit" className={MUTED}>
          {edit}
        </p>
      ) : null}
      {backlog.summary != null ? (
        <p className="text-[length:var(--kern-font-size-xl)] leading-relaxed text-[var(--kern-color-text)]">
          {backlog.summary}
        </p>
      ) : null}
      {phase === "understanding" && understanding !== null ? (
        <UnderstandingBlock understanding={understanding} />
      ) : null}
      {phase === "tasks" && stages.length > 0 ? (
        <ol className={`list-inside list-decimal ${MUTED}`}>
          {stages.map((stage) => (
            <li key={stage.name}>
              {stage.name}: {stage.summary}
            </li>
          ))}
        </ol>
      ) : null}
      <ol
        className={`flex flex-col gap-[var(--kern-space-3)] ${
          phase === "tasks" ? "" : "hidden"
        }`}
      >
        {backlog.items.map((item, index) => {
          const changed = changeOf(item, previous);
          const wave = waveOf(item.key);
          return (
            <li
              key={item.key}
              data-testid="backlog-item"
              className="flex flex-col gap-[var(--kern-space-1)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-2)]"
            >
              <div className="flex items-start justify-between gap-[var(--kern-space-2)]">
                <span className="min-w-0 font-semibold">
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
              {(item.criteria ?? []).length > 0 ? (
                <ul
                  className={`list-inside list-disc ${MUTED}`}
                  data-testid="plan-criteria"
                >
                  {(item.criteria ?? []).map((criterion) => (
                    <li key={criterion}>{criterion}</li>
                  ))}
                </ul>
              ) : null}
              {(item.developerPlan ?? []).length > 0 ? (
                <div data-testid="plan-developer-steps">
                  <h4 className="font-semibold">
                    {t("plan.developerPlan.title")}
                  </h4>
                  <ol className={`list-inside list-decimal ${MUTED}`}>
                    {(item.developerPlan ?? []).map((step) => (
                      <li key={step}>{step}</li>
                    ))}
                  </ol>
                </div>
              ) : null}
              <p className={MUTED}>
                {[
                  item.zones.map((zone) => zone.repo).join(", "),
                  item.stage ?? null,
                  wave !== null ? t("plan.wave", { n: wave }) : null,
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
      {phase === "tasks" && removed.length > 0 ? (
        <p className={MUTED}>
          {t("backlog.removed", {
            tasks: removed.map((item) => item.title).join(", "),
          })}
        </p>
      ) : null}
      {state.running && approved ? (
        <p data-testid="backlog-running" className={MUTED}>
          {t("backlog.running")}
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
      {fixedFooter ? null : footer}
    </div>
  );
  return fixedFooter ? (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto p-[var(--kern-space-4)] [overflow-wrap:anywhere]">
        <div className="mx-auto w-full max-w-3xl">{body}</div>
      </div>
      {footer}
    </div>
  ) : (
    body
  );
}
