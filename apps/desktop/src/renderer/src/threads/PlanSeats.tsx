import { Plus, X } from "lucide-react";
import type { Backlog, ModelRef, PlanSeat, SeatChange } from "protocol-ts";
import { useState } from "react";
import { Button, Select } from "ui";
import { ProviderIcon } from "../chat/ProviderIcon";
import {
  type ModelChoice,
  ProviderModelPicker,
} from "../features/ProviderModelPicker";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { backlogChanged } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { useProviders } from "../kernd-data/use-providers";
import { TEAM_ROLE_AVATARS } from "../workflow/PlanWorkflow";
import { RoleAvatar } from "../workflow/WorkflowGraph";
import { agentModelName, agentRunnerLabel } from "./agent-runner-label";

/** How many devs a plan may have at once; the engine refuses more. */
const MAX_DEV_SEATS = 4;

/**
 * Who works on a plan, one seat each: the Coordinator of a large request,
 * the Tech Lead and the devs. Before it is approved a dev can join or leave
 * and a seat can work with other models.
 */
export function PlanSeats({
  backlog,
  threadId,
  editable,
  onChanged,
}: {
  backlog: Backlog;
  threadId: string;
  editable: boolean;
  onChanged: () => Promise<void>;
}) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  const [picking, setPicking] = useState<string | null>(null);
  const team = backlog.team ?? [];
  const seats = backlog.seats ?? [];
  const devSeats = seats.filter((seat) => seat.role === "dev").length;
  const devAgents = team.filter((agent) => agent.role === "dev");
  const coordinator =
    backlog.level === "large"
      ? team.find((agent) => agent.role === "pm")
      : undefined;

  const change = async (next: SeatChange) => {
    setBusy(true);
    setFailed(null);
    try {
      await getKerndClient().request("thread.plan_seat", {
        threadId,
        version: backlog.version,
        change: next,
      });
    } catch (err: unknown) {
      setFailed(mapKerndErrorToI18nKey(err));
    }
    await onChanged();
    backlogChanged(threadId);
    setBusy(false);
  };
  const chainOf = (seat: PlanSeat): ModelRef[] =>
    seat.modelChain !== undefined && seat.modelChain.length > 0
      ? seat.modelChain
      : (team.find((agent) => agent.id === seat.agentId)?.modelChain ?? []);
  const setModel = (seat: PlanSeat, choice: ModelChoice | null) =>
    void change({
      type: "models",
      seatId: seat.id,
      modelChain:
        choice === null
          ? []
          : [
              {
                providerId: choice.provider,
                ...(choice.model === "" ? {} : { modelId: choice.model }),
              },
            ],
    });

  const runner = (chain: readonly ModelRef[]) => {
    const primary = chain[0];
    if (primary === undefined) {
      return null;
    }
    return (
      <span
        title={agentRunnerLabel(primary.providerId, primary.modelId, providers)}
        className="flex min-w-0 items-center gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
      >
        <ProviderIcon provider={primary.providerId} size={14} />
        <span className="truncate">
          {agentModelName(primary.providerId, primary.modelId, providers)}
        </span>
      </span>
    );
  };
  const frame =
    "flex min-w-0 items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg)] py-[var(--kern-space-2)] pr-[var(--kern-space-3)] pl-[var(--kern-space-2)]";

  return (
    <div className="flex flex-col gap-[var(--kern-space-2)]">
      <ol
        aria-label={t("plan.team.title")}
        data-testid="plan-seats"
        className="flex flex-wrap items-stretch gap-[var(--kern-space-2)]"
      >
        {coordinator !== undefined ? (
          <li data-testid="plan-seat" data-seat="coordinator" className={frame}>
            <RoleAvatar role={TEAM_ROLE_AVATARS.pm} size="md" solid />
            <span className="flex min-w-0 flex-col text-left">
              <span className="truncate text-[length:var(--kern-font-size-md)] font-medium">
                {coordinator.name}
              </span>
              {runner(coordinator.modelChain)}
            </span>
          </li>
        ) : null}
        {seats.map((seat) => (
          <li
            key={seat.id}
            data-testid="plan-seat"
            data-seat={seat.id}
            className={frame}
          >
            <RoleAvatar role={TEAM_ROLE_AVATARS[seat.role]} size="md" solid />
            <span className="flex min-w-0 flex-col text-left">
              <span className="truncate text-[length:var(--kern-font-size-md)] font-medium">
                {seat.label}
              </span>
              {picking === seat.id ? (
                <span className="flex items-center gap-[var(--kern-space-1)]">
                  <ProviderModelPicker
                    compact
                    value={(() => {
                      const own = seat.modelChain?.[0];
                      return own === undefined
                        ? null
                        : {
                            provider: own.providerId,
                            model: own.modelId ?? "",
                          };
                    })()}
                    providers={providers}
                    noChoiceLabel={t("plan.seats.agentModel")}
                    providerAriaLabel={t("plan.seats.provider", {
                      seat: seat.label,
                    })}
                    modelAriaLabel={t("plan.seats.modelOf", {
                      seat: seat.label,
                    })}
                    disabled={busy}
                    onChange={(choice) => setModel(seat, choice)}
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => setPicking(null)}
                  >
                    {t("plan.seats.modelDone")}
                  </Button>
                </span>
              ) : editable ? (
                <button
                  type="button"
                  data-testid="plan-seat-model"
                  className="kern-focus-ring cursor-pointer rounded-[var(--kern-radius-sm)] text-left hover:text-[var(--kern-color-accent-text)]"
                  aria-label={`${t("plan.seats.model")}: ${seat.label}`}
                  onClick={() => setPicking(seat.id)}
                >
                  {runner(chainOf(seat))}
                </button>
              ) : (
                runner(chainOf(seat))
              )}
            </span>
            {editable && seat.role === "dev" && devSeats > 1 ? (
              <button
                type="button"
                data-testid="plan-seat-remove"
                aria-label={t("plan.seats.remove", { seat: seat.label })}
                disabled={busy}
                className="kern-focus-ring ml-[var(--kern-space-1)] cursor-pointer rounded-[var(--kern-radius-sm)] text-[var(--kern-color-text-muted)] hover:text-[var(--kern-color-danger)]"
                onClick={() => void change({ type: "remove", seatId: seat.id })}
              >
                <X aria-hidden size={14} strokeWidth={2} />
              </button>
            ) : null}
          </li>
        ))}
      </ol>
      {editable && devSeats < MAX_DEV_SEATS && devAgents.length > 0 ? (
        devAgents.length === 1 ? (
          <div>
            <Button
              size="sm"
              variant="ghost"
              data-testid="plan-seat-add"
              disabled={busy}
              onClick={() =>
                void change({
                  type: "add",
                  agentId: devAgents[0]?.id ?? "",
                })
              }
            >
              <Plus aria-hidden size={14} strokeWidth={2} />
              {t("plan.seats.add")}
            </Button>
          </div>
        ) : (
          <div data-testid="plan-seat-add">
            <Select
              aria-label={t("plan.seats.addAria")}
              className="w-44"
              value=""
              placeholder={t("plan.seats.add")}
              disabled={busy}
              options={devAgents.map((agent) => ({
                value: agent.id,
                label:
                  agent.specialty === ""
                    ? agent.name
                    : `${agent.name} · ${agent.specialty}`,
              }))}
              onValueChange={(agentId) => void change({ type: "add", agentId })}
            />
          </div>
        )
      ) : null}
      {failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(failed)}
        </p>
      ) : null}
    </div>
  );
}
