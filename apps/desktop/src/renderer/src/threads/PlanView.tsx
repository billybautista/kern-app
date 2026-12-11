import { Check, ChevronDown, LoaderCircle, Minus } from "lucide-react";
import type {
  Backlog,
  BacklogItem,
  BacklogKind,
  BacklogPhase,
  DeliveryMode,
  PlanEdit,
  ThreadBacklogVersionsResult,
  ThreadWavesResult,
} from "protocol-ts";
import { useEffect, useRef, useState } from "react";
import { Badge, Button, Select } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { backlogChanged } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { useLocalWork } from "../kernd-data/use-local-work";
import { EnvironmentNotice } from "./EnvironmentNotice";
import { LocalWorkNotice } from "./LocalWorkNotice";
import { PlanChangeComposer } from "./PlanChangeComposer";
import { PlanSideChat, type PlanSideChatStatus } from "./PlanSideChat";
import { PlanVersionHistory } from "./PlanVersionHistory";
import {
  type PlanChat,
  planConversation,
  planExchange,
  updatedAfterLastAsk,
} from "./plan-chat";
import { isProposal, planHistory } from "./plan-history";
import { useReportPlanStepButton } from "./plan-step-visibility";
import { WorkingNotice } from "./WorkingNotice";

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
  if (edit.type === "seat_added") {
    return t("plan.edit.seatAdded", { seat: edit.label });
  }
  if (edit.type === "seat_removed") {
    return t("plan.edit.seatRemoved", { seat: edit.label });
  }
  if (edit.type === "seat_models") {
    return t("plan.edit.seatModels", { seat: edit.label });
  }
  if (edit.type === "level") {
    return t(
      edit.level === "large" ? "plan.edit.levelLarge" : "plan.edit.levelMedium",
    );
  }
  if (edit.type === "delivery") {
    return t("plan.edit.delivery", { to: t(DELIVERY_KEYS[edit.delivery]) });
  }
  if (edit.type !== "classified") {
    return null;
  }
  return t("plan.edit.classified", {
    from: t(KIND_KEYS[edit.from]),
    to: t(KIND_KEYS[edit.to]),
  });
}

const DELIVERY_KEYS: Record<DeliveryMode, I18nKey> = {
  per_task: "plan.delivery.perTask",
  combined: "plan.delivery.combined",
};

const DELIVERY_HINTS: Record<DeliveryMode, I18nKey> = {
  per_task: "plan.delivery.perTaskHint",
  combined: "plan.delivery.combinedHint",
};

export const CONFIRM_KEYS: Record<BacklogPhase, I18nKey> = {
  understanding: "plan.confirm.understanding",
  workflow: "plan.confirm.workflow",
  tasks: "backlog.confirm",
};

const SECTION_HEADING =
  "text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]";

/** A line the latest change to the plan added or rewrote: tinted, to find it at a glance. */
const CHANGED_LINE =
  "-mx-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] bg-[color-mix(in_srgb,var(--kern-color-accent)_12%,transparent)] px-[var(--kern-space-2)] py-[var(--kern-space-1)]";

function ChangeBadge({ label }: { label: I18nKey }) {
  const { t } = useI18n();
  return (
    <Badge tone="info" data-testid="plan-change-mark">
      {t(label)}
    </Badge>
  );
}

/** What the latest change removed, kept in sight once and crossed out. */
function RemovedEntries({ entries }: { entries: readonly string[] }) {
  return entries.map((entry) => (
    <li
      key={`removed:${entry}`}
      data-testid="plan-change-removed"
      className="flex items-start gap-[var(--kern-space-3)] leading-relaxed text-[var(--kern-color-text-muted)]"
    >
      <Minus
        aria-hidden
        size={18}
        strokeWidth={2}
        className="mt-[0.25em] shrink-0"
      />
      <span>
        <del>{entry}</del> <ChangeBadge label="plan.change.removed" />
      </span>
    </li>
  ));
}

function UnderstandingBlock({
  understanding,
  previous,
}: {
  understanding: NonNullable<Backlog["understanding"]>;
  /** The understanding before the change the user just asked for: what differs is marked. */
  previous: Backlog["understanding"] | undefined;
}) {
  const { t } = useI18n();
  const scope = understanding.scope ?? [];
  const outOfScope = understanding.outOfScope ?? [];
  const assumptions = understanding.assumptions ?? [];
  const isNew = (entry: string, before: readonly string[] | null | undefined) =>
    previous != null && !(before ?? []).includes(entry);
  const removed = (
    now: readonly string[],
    before: readonly string[] | null | undefined,
  ) =>
    previous == null
      ? []
      : (before ?? []).filter((entry) => !now.includes(entry));
  const scopeRemoved = removed(scope, previous?.scope);
  const outRemoved = removed(outOfScope, previous?.outOfScope);
  const assumptionsRemoved = removed(assumptions, previous?.assumptions);
  const goalChanged = previous != null && previous.goal !== understanding.goal;
  return (
    <section
      data-testid="plan-understanding"
      className="flex flex-col gap-[var(--kern-space-6)]"
    >
      <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] border-l-[3px] border-l-[var(--kern-color-accent)] bg-[var(--kern-color-surface)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
        <h4 className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
          {t("plan.understanding.goal")}
          {goalChanged ? <ChangeBadge label="plan.change.changed" /> : null}
        </h4>
        <p className="leading-relaxed">{understanding.goal}</p>
      </div>
      {scope.length + scopeRemoved.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-3)]">
          <h4 className={SECTION_HEADING}>{t("plan.understanding.scope")}</h4>
          <ul className="flex flex-col gap-[var(--kern-space-3)]">
            {scope.map((entry) => {
              const added = isNew(entry, previous?.scope);
              return (
                <li
                  key={entry}
                  className={`flex items-start gap-[var(--kern-space-3)] leading-relaxed ${added ? CHANGED_LINE : ""}`}
                >
                  <Check
                    aria-hidden
                    size={18}
                    strokeWidth={2.25}
                    className="mt-[0.25em] shrink-0 text-[var(--kern-color-accent-text)]"
                  />
                  <span>
                    {entry}{" "}
                    {added ? <ChangeBadge label="plan.change.new" /> : null}
                  </span>
                </li>
              );
            })}
            <RemovedEntries entries={scopeRemoved} />
          </ul>
        </div>
      ) : null}
      {outOfScope.length + outRemoved.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-3)]">
          <h4 className={SECTION_HEADING}>
            {t("plan.understanding.outOfScope")}
          </h4>
          <ul className="flex flex-col gap-[var(--kern-space-2)]">
            {outOfScope.map((entry) => {
              const added = isNew(entry, previous?.outOfScope);
              return (
                <li
                  key={entry}
                  className={`flex items-start gap-[var(--kern-space-3)] leading-relaxed text-[var(--kern-color-text-muted)] ${added ? CHANGED_LINE : ""}`}
                >
                  <Minus
                    aria-hidden
                    size={18}
                    strokeWidth={2}
                    className="mt-[0.25em] shrink-0"
                  />
                  <span>
                    {entry}{" "}
                    {added ? <ChangeBadge label="plan.change.new" /> : null}
                  </span>
                </li>
              );
            })}
            <RemovedEntries entries={outRemoved} />
          </ul>
        </div>
      ) : null}
      {assumptions.length + assumptionsRemoved.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-bg-sunken)] px-[var(--kern-space-4)] py-[var(--kern-space-5)]">
          <h4 className={SECTION_HEADING}>
            {t("plan.understanding.assumptions")}
          </h4>
          <ul className="flex list-outside list-disc flex-col gap-[var(--kern-space-1)] pl-[var(--kern-space-5)] text-[length:var(--kern-font-size-md)] leading-relaxed text-[var(--kern-color-text-muted)]">
            {assumptions.map((entry) => {
              const added = isNew(entry, previous?.assumptions);
              return (
                <li key={entry} className={added ? CHANGED_LINE : undefined}>
                  {entry}{" "}
                  {added ? <ChangeBadge label="plan.change.new" /> : null}
                </li>
              );
            })}
            {assumptionsRemoved.map((entry) => (
              <li key={`removed:${entry}`} data-testid="plan-change-removed">
                <del>{entry}</del> <ChangeBadge label="plan.change.removed" />
              </li>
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
  chat,
  chatBeside = false,
}: {
  threadId: string;
  state: ThreadBacklogVersionsResult;
  reload: () => Promise<void>;
  /** The user confirmed the plan: the board is what to look at now. */
  onConfirmed: () => void;
  /** The view fills its parent: the plan scrolls and the chat box stays in place below it. */
  fixedFooter?: boolean;
  /** The session's chat: changes asked here go to it, so they show there too. */
  chat?: PlanChat | undefined;
  /** Room for the plan's own chat at its right, instead of a box below it. */
  chatBeside?: boolean;
}) {
  const { t } = useI18n();
  const client = getKerndClient();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  const reportStepButton = useReportPlanStepButton();
  const [waves, setWaves] = useState<ThreadWavesResult | null>(null);
  // The earlier version the user chose in the history to compare with: only
  // then is what changed marked, so the plan reads clean by default.
  // What the user chose in the history for the version on screen: another
  // version to compare with, or no comparison. Without a choice, a change
  // the user asked for is compared with the plan as it was when asked.
  // The version on screen when a change was asked from this view's own box
  // without a chat: the new one is marked against it, like a change asked in
  // the chat.
  const [askedFrom, setAskedFrom] = useState<number | null>(null);
  const [choice, setChoice] = useState<{
    version: number;
    compareWith: number | null;
  } | null>(null);

  const backlog = state.versions.at(-1);
  const version = backlog?.version;
  // The work only in the user's checkouts, which the tasks would not get.
  const localWork = useLocalWork(
    threadId,
    backlog !== undefined &&
      backlog.approvedAt == null &&
      (backlog.phase ?? "tasks") === "tasks" &&
      backlog.items.some((item) => item.featureId == null),
  );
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

  const conversation =
    chat === undefined ? [] : planConversation(state.versions, chat.messages);
  // A change asked already brought a new version: what changed is marked
  // against the one before, so the user sees it was done.
  const updatedSinceAsk =
    backlog !== undefined && updatedAfterLastAsk(backlog, conversation);
  const samePhase = (other: Backlog) =>
    (other.phase ?? "tasks") === (backlog?.phase ?? "tasks");
  const lastAsk = conversation.findLast((message) => message.role === "user");
  // The plan as it was on screen when the user asked for the last change.
  const beforeAsk =
    !updatedSinceAsk || backlog === undefined || lastAsk === undefined
      ? undefined
      : state.versions.findLast(
          (other) =>
            other.version < backlog.version &&
            samePhase(other) &&
            isProposal(other) &&
            Date.parse(other.createdAt) <= Date.parse(lastAsk.createdAt),
        );
  const chosen =
    choice !== null && choice.version === backlog?.version ? choice : null;
  const askedBefore =
    askedFrom !== null && backlog !== undefined && askedFrom < backlog.version
      ? askedFrom
      : null;
  const compareWith =
    chosen === null ? (beforeAsk?.version ?? askedBefore) : chosen.compareWith;
  const marksFrom =
    compareWith === null
      ? undefined
      : state.versions.find(
          (other) => other.version === compareWith && samePhase(other),
        );
  const setCompareWith = (version: number | null) => {
    if (backlog !== undefined) {
      setChoice({ version: backlog.version, compareWith: version });
    }
  };
  const comparedNumber =
    marksFrom === undefined || backlog === undefined
      ? undefined
      : planHistory(state.versions, backlog).previous.find(
          (entry) => entry.version === marksFrom,
        )?.number;
  const exchange = chatBeside ? [] : planExchange(conversation);
  const exchangeTail = exchange.at(-1)?.id;
  const exchangeRef = useRef<HTMLOListElement>(null);
  // What was asked from the box below lands at the end of the plan: bring it
  // into view, wherever the user was reading.
  useEffect(() => {
    if (exchangeTail !== undefined) {
      exchangeRef.current?.scrollIntoView({ block: "end", behavior: "smooth" });
    }
  }, [exchangeTail]);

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
    // Other views of this plan (the bar over the composer) keep their own copy.
    backlogChanged(threadId);
    setBusy(false);
  };
  const propose = (message: string) =>
    act(() => client.request("thread.backlog_message", { threadId, message }));
  const save = (items: BacklogItem[]) =>
    act(() => client.request("thread.backlog_save", { threadId, items }));

  const assign = (key: string, assignee: string) =>
    act(() =>
      client.request("thread.plan_assign", {
        threadId,
        version: backlog.version,
        key,
        assignee,
      }),
    );
  const setDelivery = (delivery: DeliveryMode) =>
    act(() =>
      client.request("thread.plan_delivery", {
        threadId,
        version: backlog.version,
        delivery,
      }),
    );
  // A plan with seats gives its tasks to a seat; an older one, to a dev.
  const seats = backlog.seats ?? [];
  const devs: { id: string; name: string; specialty: string }[] =
    seats.length > 0
      ? seats.map((seat) => ({
          id: seat.id,
          name: seat.label,
          specialty:
            (backlog.team ?? []).find((agent) => agent.id === seat.agentId)
              ?.specialty ?? "",
        }))
      : (backlog.team ?? []).filter((agent) => agent.role === "dev");
  const devName = (id: string | null | undefined) =>
    devs.find((agent) => agent.id === id)?.name ?? devs[0]?.name ?? "";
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
  const delivery: DeliveryMode = backlog.delivery ?? "combined";
  const removed =
    marksFrom?.items.filter(
      (item) => !backlog.items.some((other) => other.key === item.key),
    ) ?? [];
  const title = (key: string) =>
    backlog.items.find((item) => item.key === key)?.title ?? key;
  const waveOf = (key: string) => {
    const index = waves?.waves.findIndex((wave) => wave.includes(key)) ?? -1;
    return index < 0 ? null : index + 1;
  };

  const askChange = async (message: string) => {
    if (chat === undefined) {
      setAskedFrom(backlog.version);
      await propose(message);
      return;
    }
    setFailed(null);
    if (!(await chat.send(message))) {
      setFailed("plan.chat.failed");
    }
  };

  const confirm = (ignoreLocalWork: boolean) =>
    act(async () => {
      await client.request("thread.backlog_approve", {
        threadId,
        version: backlog.version,
        ignoreLocalWork,
      });
      if (phase === "tasks") {
        onConfirmed();
      }
    });
  const waitsForLocalWork =
    phase === "tasks" && (localWork.repos?.length ?? 0) > 0;
  const actions =
    phase !== "workflow" && (phase !== "tasks" || pending > 0) ? (
      <div className="flex flex-col gap-[var(--kern-space-2)]">
        <EnvironmentNotice
          threadId={threadId}
          enabled={phase === "tasks" && !approved && pending > 0}
        />
        {phase === "tasks" ? (
          <LocalWorkNotice
            work={localWork}
            disabled={busy || state.running}
            onConfirmAnyway={() => void confirm(true)}
          />
        ) : null}
        <div className="flex flex-wrap gap-[var(--kern-space-2)]">
          <Button
            size="md"
            variant="primary"
            className="rounded-[var(--kern-radius-full)]! px-[var(--kern-space-4)]!"
            data-testid="backlog-confirm"
            ref={reportStepButton}
            disabled={busy || state.running || waitsForLocalWork}
            onClick={() => void confirm(false)}
          >
            {t(CONFIRM_KEYS[phase])}
          </Button>
        </div>
      </div>
    ) : null;

  const footer = approved ? null : (
    <PlanChangeComposer
      fixed={fixedFooter}
      actions={actions}
      disabled={busy}
      running={state.running}
      onSend={askChange}
    />
  );

  const body = (
    <div
      data-testid="plan-view"
      data-version={backlog.version}
      className="mx-auto flex min-h-full w-full max-w-3xl flex-col gap-[var(--kern-space-5)] px-[var(--kern-space-2)] font-[family-name:var(--kern-font-plan)] text-[length:var(--kern-font-size-lg)] leading-6"
    >
      <div className="-mb-[var(--kern-space-2)] flex items-center justify-end gap-[var(--kern-space-3)] empty:hidden">
        {state.running ? (
          <span
            data-testid="plan-updating"
            className="mr-auto flex items-center gap-[var(--kern-space-2)] font-[family-name:var(--kern-font-sans)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
          >
            <LoaderCircle aria-hidden size={14} className="animate-spin" />
            {t("plan.sideChat.updating")}
          </span>
        ) : comparedNumber !== undefined ? (
          <span
            data-testid="plan-comparing"
            className="mr-auto flex items-center gap-[var(--kern-space-2)] font-[family-name:var(--kern-font-sans)] text-[length:var(--kern-font-size-sm)]"
          >
            <Badge tone="info">
              {t("plan.compare.with", { version: comparedNumber })}
            </Badge>
            <Button
              size="sm"
              variant="ghost"
              data-testid="plan-compare-stop"
              onClick={() => setCompareWith(null)}
            >
              {t("plan.compare.stop")}
            </Button>
          </span>
        ) : updatedSinceAsk ? (
          <span data-testid="plan-updated" className="mr-auto">
            <Badge tone="info">{t("plan.status.updated")}</Badge>
          </span>
        ) : null}
        <PlanVersionHistory
          versions={state.versions}
          current={backlog}
          comparing={marksFrom?.version ?? null}
          onCompare={setCompareWith}
        />
      </div>
      {phase === "tasks" ? (
        // How the request is classified and delivered is decided for the
        // user; it stays one line until they want to change it.
        <details
          data-testid="plan-options"
          className="group/options rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] text-[length:var(--kern-font-size-sm)]"
        >
          <summary className="kern-focus-ring flex cursor-pointer list-none items-center justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[var(--kern-color-text-muted)] [&::-webkit-details-marker]:hidden">
            <span>
              {t(KIND_KEYS[kind])} · {t(DELIVERY_KEYS[delivery])}
            </span>
            <ChevronDown
              aria-hidden
              size={14}
              strokeWidth={2}
              className="shrink-0 transition-transform group-open/options:rotate-180"
            />
          </summary>
          <div
            data-testid="plan-classify"
            className="flex flex-col gap-[var(--kern-space-1)] px-[var(--kern-space-3)] pb-[var(--kern-space-3)]"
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
                  options={(["task", "set", "stages"] as const).map(
                    (option) => ({
                      value: option,
                      label: t(KIND_KEYS[option]),
                      // Stages are proposed by the orchestrator, never invented here.
                      disabled: option === "stages" && kind !== "stages",
                    }),
                  )}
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
            <div
              data-testid="plan-delivery"
              data-delivery={delivery}
              className="flex flex-wrap items-center gap-[var(--kern-space-2)]"
            >
              <span className="font-semibold">{t("plan.delivery.label")}</span>
              {approved ||
              backlog.items.some((item) => item.featureId != null) ? (
                <Badge tone="neutral">{t(DELIVERY_KEYS[delivery])}</Badge>
              ) : (
                <Select
                  aria-label={t("plan.delivery.aria")}
                  value={delivery}
                  disabled={!editable}
                  options={(["per_task", "combined"] as const).map(
                    (option) => ({
                      value: option,
                      label: t(DELIVERY_KEYS[option]),
                    }),
                  )}
                  onValueChange={(next) => {
                    if (next !== delivery) {
                      void setDelivery(next as DeliveryMode);
                    }
                  }}
                />
              )}
            </div>
            <p className={MUTED}>
              {backlog.deliveryReason ?? t(DELIVERY_HINTS[delivery])}
            </p>
          </div>
        </details>
      ) : null}
      {edit !== null ? (
        <p data-testid="plan-edit" className={MUTED}>
          {edit}
        </p>
      ) : null}
      {backlog.summary != null ? (
        <p
          className={`text-[length:var(--kern-font-size-xl)] leading-relaxed text-[var(--kern-color-text)] ${
            marksFrom !== undefined && marksFrom.summary !== backlog.summary
              ? CHANGED_LINE
              : ""
          }`}
        >
          {backlog.summary}
        </p>
      ) : null}
      {/* The Features Plan stays in every step: the workflow is chosen for
          it, and the Technical Plan is these features with their tasks. */}
      {understanding !== null ? (
        <UnderstandingBlock
          understanding={understanding}
          previous={marksFrom?.understanding}
        />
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
          const changed =
            marksFrom === undefined ? null : changeOf(item, marksFrom);
          const wave = waveOf(item.key);
          return (
            <li
              key={item.key}
              data-testid="backlog-item"
              className="group/item flex flex-col gap-[var(--kern-space-1)] pt-[var(--kern-space-2)]"
            >
              <div className="flex items-start justify-between gap-[var(--kern-space-2)]">
                <span className="min-w-0 font-semibold">
                  {index + 1}. {item.title}{" "}
                  {changed !== null ? (
                    <Badge tone="info">{t(changed)}</Badge>
                  ) : null}
                </span>
                {!approved && item.featureId == null ? (
                  // Secondary: they show when the task is pointed at or focused.
                  <span className="flex shrink-0 gap-[var(--kern-space-1)] opacity-0 transition-opacity group-focus-within/item:opacity-100 group-hover/item:opacity-100">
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
              {devs.length > 0 ? (
                <div
                  data-testid="backlog-item-assignee"
                  className={`flex items-center gap-[var(--kern-space-2)] ${MUTED}`}
                >
                  <span>{t("plan.team.assignee")}</span>
                  {editable && item.featureId == null && devs.length > 1 ? (
                    <Select
                      aria-label={t("plan.team.assigneeAria", {
                        task: item.title,
                      })}
                      className="w-44"
                      value={item.assignee ?? devs[0]?.id ?? ""}
                      options={devs.map((agent) => ({
                        value: agent.id,
                        label:
                          agent.specialty === ""
                            ? agent.name
                            : `${agent.name} · ${agent.specialty}`,
                      }))}
                      onValueChange={(assignee) => {
                        if (assignee !== item.assignee) {
                          void assign(item.key, assignee);
                        }
                      }}
                    />
                  ) : (
                    <span className="text-[var(--kern-color-text)]">
                      {devName(item.assignee)}
                    </span>
                  )}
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
        <WorkingNotice data-testid="backlog-running">
          {t("backlog.running")}
        </WorkingNotice>
      ) : null}
      {failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(failed)}
        </p>
      ) : null}
      {exchange.length > 0 ? (
        <ol
          ref={exchangeRef}
          data-testid="plan-chat-exchange"
          className="flex flex-col gap-[var(--kern-space-3)]  pt-[var(--kern-space-4)] font-[family-name:var(--kern-font-sans)] text-[length:var(--kern-font-size-md)]"
        >
          {exchange.map((message) =>
            message.role === "user" ? (
              <li
                key={message.id}
                data-testid="plan-chat-request"
                className="max-w-[85%] self-end whitespace-pre-wrap rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] px-[var(--kern-space-3)] py-[var(--kern-space-2)]"
              >
                {message.text}
              </li>
            ) : (
              <li
                key={message.id}
                data-testid="plan-chat-reply"
                className="line-clamp-6 whitespace-pre-wrap leading-relaxed text-[var(--kern-color-text-muted)]"
              >
                {message.text}
              </li>
            ),
          )}
        </ol>
      ) : null}
      {fixedFooter ? null : footer}
    </div>
  );
  if (!fixedFooter) {
    return body;
  }
  const sideChat = chatBeside && !approved;
  const sideStatus: PlanSideChatStatus | null = state.running
    ? { kind: "updating" }
    : chat?.running
      ? { kind: "working" }
      : updatedSinceAsk
        ? {
            kind: "updated",
            version: planHistory(state.versions, backlog).number,
          }
        : conversation.at(-1)?.role === "user"
          ? null
          : conversation.length > 0
            ? { kind: "unchanged" }
            : null;
  const plan = (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto p-[var(--kern-space-4)] [overflow-wrap:anywhere]">
        <div className="mx-auto w-full max-w-3xl">{body}</div>
      </div>
      {sideChat ? null : footer}
    </div>
  );
  // One scroller for the whole page, so its bar sits on the right edge of the
  // window; the chat stays in view beside the plan while this one moves.
  return sideChat ? (
    <div className="flex min-h-0 flex-1 overflow-y-auto">
      <div className="min-w-0 flex-1 p-[var(--kern-space-4)] [overflow-wrap:anywhere]">
        <div className="mx-auto w-full max-w-3xl">{body}</div>
      </div>
      <div className="sticky top-0 h-full shrink-0 self-start">
        <PlanSideChat
          messages={conversation}
          disabled={busy}
          running={state.running}
          onSend={askChange}
          actions={actions}
          status={sideStatus}
        />
      </div>
    </div>
  ) : (
    plan
  );
}
