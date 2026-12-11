import type { ProviderInfo } from "protocol-ts";

/**
 * Who runs an agent, by the names the user knows: "Claude · Opus". The plan
 * shows who will run each step and the board who runs it now, both alike.
 * Without a model the provider's default is named, not left out.
 */
export function agentModelName(
  provider: string,
  model: string | null | undefined,
  providers: readonly ProviderInfo[],
): string | null {
  const known = providers.find((entry) => entry.id === provider);
  return model == null
    ? (known?.models.find((entry) => entry.isDefault)?.name ?? null)
    : (known?.models.find((entry) => entry.id === model)?.name ?? model);
}

export function agentRunnerLabel(
  provider: string,
  model: string | null | undefined,
  providers: readonly ProviderInfo[],
): string {
  const known = providers.find((entry) => entry.id === provider);
  const modelName = agentModelName(provider, model, providers);
  return [known?.name ?? provider, modelName]
    .filter((part) => part != null && part !== "")
    .join(" · ");
}
