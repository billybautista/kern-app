import type { BoardCard, BoardCrewState } from "protocol-ts";
import { type I18nKey, useI18n } from "../i18n";
import { useProviders } from "../kernd-data";
import { RoleAvatar, type WorkflowNodeState } from "../workflow/WorkflowGraph";
import { roleOfStep } from "../workflow/workflow-roles";
import { agentRunnerLabel } from "./agent-runner-label";

const STATE_KEYS: Record<BoardCrewState, I18nKey> = {
  waiting: "board.crew.waiting",
  working: "board.crew.working",
  done: "board.crew.done",
  stuck: "board.crew.stuck",
};

const AVATAR_STATES: Record<BoardCrewState, WorkflowNodeState> = {
  waiting: "pending",
  working: "running",
  done: "done",
  stuck: "failed",
};

/**
 * The agents of a task, Tech Lead to reviewer, as their avatars: the one at
 * work pulses, the ones that finished carry a check, a stuck one a cross, and
 * the ones whose turn has not come are dimmed. Who works and on what is said
 * in words below, by the card's agents.
 */
export function BoardCardCrew({ card }: { card: BoardCard }) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const crew = card.crew ?? [];
  if (crew.length === 0) {
    return null;
  }
  return (
    <span
      data-testid="board-card-crew"
      className="flex min-w-0 items-center gap-[var(--kern-space-2)]"
    >
      <ul aria-label={t("board.crew")} className="flex items-center gap-1">
        {crew.map((member) => {
          const label = t("board.crew.member", {
            name: member.name,
            runner: agentRunnerLabel(member.provider, member.model, providers),
            state: t(STATE_KEYS[member.state]),
          });
          return (
            <li
              key={member.stepId}
              data-testid="board-card-crew-member"
              data-step={member.stepId}
              data-state={member.state}
              title={label}
              className={member.state === "waiting" ? "opacity-40" : undefined}
            >
              <RoleAvatar
                role={roleOfStep(member.stepId, member.name, member.provider)}
                state={AVATAR_STATES[member.state]}
                size="sm"
              />
              <span className="sr-only">{label}</span>
            </li>
          );
        })}
      </ul>
    </span>
  );
}
