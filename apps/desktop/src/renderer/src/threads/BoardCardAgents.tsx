import type { BoardCard } from "protocol-ts";
import { useI18n } from "../i18n";
import { useProviders } from "../kernd-data";
import { agentRunnerLabel } from "./agent-runner-label";

/**
 * The agents at work on a card, with the AI and model each one uses, and the
 * last thing they did. Nothing while the task waits or once it is done.
 */
export function BoardCardAgents({ card }: { card: BoardCard }) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const agents = card.agents ?? [];
  if (agents.length === 0) {
    return null;
  }
  return (
    <span
      data-testid="board-card-agents"
      className="flex w-full min-w-0 flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]"
    >
      <ul aria-label={t("board.agents")} className="flex flex-col gap-0.5">
        {agents.map((agent) => (
          <li
            // Parallel developers differ by the part they do.
            key={`${agent.role}:${agent.task ?? ""}:${agent.provider}:${agent.model ?? ""}`}
            data-testid="board-card-agent"
            className="flex min-w-0 items-center gap-[var(--kern-space-2)]"
          >
            <span
              aria-hidden
              className="size-2 shrink-0 rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent-text)]"
            />
            <span className="min-w-0 truncate">
              <span className="font-medium">{agent.role}</span>
              <span className="text-[var(--kern-color-text-muted)]">
                {" · "}
                {agentRunnerLabel(agent.provider, agent.model, providers)}
                {agent.task != null ? ` · ${agent.task}` : null}
              </span>
            </span>
          </li>
        ))}
      </ul>
      {card.activity != null ? (
        <span
          data-testid="board-card-activity"
          className="min-w-0 truncate font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
        >
          {card.activity}
        </span>
      ) : null}
    </span>
  );
}
