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
import { Badge, Button, Select, Textarea } from "ui";
import { ProviderModelPicker } from "../features/ProviderModelPicker";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { useProviders } from "../kernd-data/use-providers";
import { boardOpenStore } from "../state/layout-store";
import { PlanStepRules } from "./PlanStepRules";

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

function describeEdit(
  edit: PlanEdit,
  t: ReturnType<typeof useI18n>["t"],
): string {
  if (edit.type === "classified") {
    return t("plan.edit.classified", {
      from: t(KIND_KEYS[edit.from]),
      to: t(KIND_KEYS[edit.to]),
    });
  }
  if (edit.type === "ruled") {
    return t("plan.edit.ruled", { step: edit.step });
  }
  return t("plan.edit.advised", {
    step: edit.step,
    setup: [edit.provider, edit.model].filter(Boolean).join(" · "),
  });
}

const CONFIRM_KEYS: Record<BacklogPhase, I18nKey> = {
  understanding: "plan.confirm.understanding",
  workflow: "plan.confirm.workflow",
  tasks: "backlog.confirm",
};

const PHASES: readonly BacklogPhase[] = ["understanding", "workflow", "tasks"];

const PHASE_KEYS: Record<BacklogPhase, I18nKey> = {
  understanding: "plan.step.understanding",
  workflow: "plan.step.workflow",
  tasks: "plan.step.tasks",
};

/** Where the plan is: what to do, how the team works, then the tasks. */
function PlanSteps({ phase, done }: { phase: BacklogPhase; done: boolean }) {
  const { t } = useI18n();
  const current = PHASES.indexOf(phase);
  return (
    <ol
      data-testid="plan-steps"
      data-phase={phase}
      className="flex flex-wrap items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)]"
    >
      {PHASES.map((step, index) => {
        const finished = done || index < current;
        const active = !done && index === current;
        return (
          <li
            key={step}
            aria-current={active ? "step" : undefined}
            className={`flex items-center gap-[var(--kern-space-2)] ${
              active
                ? "font-semibold text-[var(--kern-color-text)]"
                : "text-[var(--kern-color-text-muted)]"
            }`}
          >
            <span
              className={`flex size-5 items-center justify-center rounded-[var(--kern-radius-full)] text-[length:var(--kern-font-size-xs)] ${
                finished
                  ? "bg-[var(--kern-color-success)] text-[var(--kern-color-text-inverse)]"
                  : active
                    ? "bg-[var(--kern-color-accent)] text-[var(--kern-color-accent-fg)]"
                    : "border border-[var(--kern-color-border-strong)]"
              }`}
            >
              {finished ? "✓" : index + 1}
            </span>
            {t(PHASE_KEYS[step])}
            {index < PHASES.length - 1 ? (
              <span
                aria-hidden
                className="text-[var(--kern-color-border-strong)]"
              >
                ―
              </span>
            ) : null}
          </li>
        );
      })}
    </ol>
  );
}

function UnderstandingBlock({
  understanding,
}: {
  understanding: NonNullable<Backlog["understanding"]>;
}) {
  const { t } = useI18n();
  const lists: [I18nKey, string[]][] = [
    ["plan.understanding.scope", understanding.scope ?? []],
    ["plan.understanding.outOfScope", understanding.outOfScope ?? []],
    ["plan.understanding.assumptions", understanding.assumptions ?? []],
  ];
  return (
    <section
      data-testid="plan-understanding"
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      <p>
        <span className="font-semibold">{t("plan.understanding.goal")}: </span>
        {understanding.goal}
      </p>
      {lists.map(([label, entries]) =>
        entries.length > 0 ? (
          <div key={label}>
            <h4 className="font-semibold">{t(label)}</h4>
            <ul className={`list-inside list-disc ${MUTED}`}>
              {entries.map((entry) => (
                <li key={entry}>{entry}</li>
              ))}
            </ul>
          </div>
        ) : null,
      )}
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
}: {
  threadId: string;
  state: ThreadBacklogVersionsResult;
  reload: () => Promise<void>;
  /** The user confirmed the plan: the board is what to look at now. */
  onConfirmed: () => void;
}) {
  const { t } = useI18n();
  const client = getKerndClient();
  const [change, setChange] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  const [waves, setWaves] = useState<ThreadWavesResult | null>(null);
  const providers = useProviders().data ?? [];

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
      setChange(null);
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
  const advise = (step: string, provider: string, model: string) =>
    act(() =>
      client.request("thread.plan_advise", {
        threadId,
        version: backlog.version,
        step,
        provider,
        model: model === "" ? null : model,
      }),
    );

  const setRules = (step: string, rules: string[]) =>
    act(() =>
      client.request("thread.plan_rules", {
        threadId,
        version: backlog.version,
        step,
        rules,
      }),
    );
  const saveWorkflow = () =>
    act(() =>
      client.request("thread.plan_save_workflow", {
        threadId,
        version: backlog.version,
      }),
    );

  const approved = backlog.approvedAt != null;
  const phase: BacklogPhase = backlog.phase ?? "tasks";
  const understanding = backlog.understanding ?? null;
  const pending = backlog.items.filter((item) => item.featureId == null).length;
  const stages = backlog.stages ?? [];
  const advice = backlog.advice ?? [];
  // Nothing to say when the project workflow runs as it is.
  const showWorkflow =
    phase === "workflow" ||
    advice.length > 0 ||
    backlog.route === "short" ||
    (backlog.route != null && backlog.routeReason != null);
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

  return (
    <div
      data-testid="plan-view"
      data-version={backlog.version}
      className="flex flex-col gap-[var(--kern-space-4)] font-[family-name:var(--kern-font-plan)] text-[length:var(--kern-font-size-lg)] leading-6"
    >
      <PlanSteps phase={phase} done={approved} />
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
      {backlog.edit != null ? (
        <p data-testid="plan-edit" className={MUTED}>
          {describeEdit(backlog.edit, t)}
        </p>
      ) : null}
      {backlog.summary != null ? <p>{backlog.summary}</p> : null}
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
      {showWorkflow && phase !== "understanding" ? (
        <section
          data-testid="plan-workflow"
          aria-label={t("plan.workflow.title")}
          className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-2)]"
        >
          <h4 className="text-[length:var(--kern-font-size-xl)] font-semibold leading-7">
            {t("plan.workflow.title")}
          </h4>
          <p className="text-[length:var(--kern-font-size-sm)]">
            {backlog.route === "short"
              ? t("plan.workflow.short")
              : t("plan.workflow.full")}
          </p>
          {backlog.routeReason != null ? (
            <p data-testid="plan-route-reason" className={MUTED}>
              {backlog.routeReason}
            </p>
          ) : null}
          {advice.length > 0 ? (
            <>
              <p className={MUTED}>{t("plan.workflow.exceptions")}</p>
              <ul className="flex flex-col gap-[var(--kern-space-2)]">
                {advice.map((step) => (
                  <li
                    key={step.step}
                    data-testid="plan-exception"
                    className="text-[length:var(--kern-font-size-sm)]"
                  >
                    <span className="font-medium">{step.agent}</span>{" "}
                    <span className={MUTED}>
                      {[step.provider, step.model].filter(Boolean).join(" · ")}
                    </span>
                    {step.note !== "" ? (
                      <p className={MUTED}>{step.note}</p>
                    ) : null}
                    {step.rules != null && step.rules.length > 0 ? (
                      <ul
                        data-testid="plan-exception-rules"
                        className="list-disc pl-[var(--kern-space-5)]"
                      >
                        {step.rules.map((rule) => (
                          <li key={rule} className={MUTED}>
                            {rule}
                          </li>
                        ))}
                      </ul>
                    ) : null}
                    {!approved && step.provider !== "" ? (
                      <ProviderModelPicker
                        compact
                        value={{
                          provider: step.provider,
                          model: step.model ?? "",
                        }}
                        providers={providers}
                        disabled={!editable}
                        providerAriaLabel={t("plan.advice.providerAria", {
                          step: step.step,
                        })}
                        modelAriaLabel={t("plan.advice.modelAria", {
                          step: step.step,
                        })}
                        onChange={(next) => {
                          if (next !== null) {
                            void advise(step.step, next.provider, next.model);
                          }
                        }}
                      />
                    ) : null}
                  </li>
                ))}
              </ul>
              <p className={MUTED}>{t("plan.workflow.hint")}</p>
            </>
          ) : null}
        </section>
      ) : null}
      {!approved && phase !== "understanding" ? (
        <PlanStepRules
          backlog={backlog}
          disabled={!editable}
          onRules={setRules}
          onSaveToProject={saveWorkflow}
        />
      ) : null}
      {state.running ? (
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
            {!approved && (phase !== "tasks" || pending > 0) ? (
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
                    if (phase === "tasks") {
                      boardOpenStore.set(true);
                      onConfirmed();
                    }
                  })
                }
              >
                {t(CONFIRM_KEYS[phase])}
              </Button>
            ) : null}
            <Button
              size="sm"
              variant="ghost"
              data-testid="backlog-change"
              disabled={busy || state.running}
              onClick={() => setChange("")}
            >
              {t("backlog.change")}
            </Button>
          </>
        )}
      </div>
    </div>
  );
}
