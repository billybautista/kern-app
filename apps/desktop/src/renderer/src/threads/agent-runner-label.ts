import type { ProviderInfo } from "protocol-ts";

/**
 * Who runs an agent, by the names the user knows: "Claude · Opus". The plan
 * shows who will run each step and the board who runs it now, both alike.
 */
export function agentRunnerLabel(
  provider: string,
  model: string | null | undefined,
  providers: readonly ProviderInfo[],
): string {
  const known = providers.find((entry) => entry.id === provider);
  const modelName =
    model == null
      ? null
      : (known?.models.find((entry) => entry.id === model)?.name ?? model);
  return [known?.name ?? provider, modelName]
    .filter((part) => part != null && part !== "")
    .join(" · ");
}
