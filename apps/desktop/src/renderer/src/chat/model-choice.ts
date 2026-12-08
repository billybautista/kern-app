import type { ProviderInfo, ProviderModelInfo } from "protocol-ts";
import type { I18nKey } from "../i18n";

export interface ModelChoice {
  provider: string;
  /** `null` leaves the model to the provider. */
  model: string | null;
  /** `null` leaves the effort to the provider. */
  effort: string | null;
}

const EFFORT_KEYS: Record<string, I18nKey> = {
  minimal: "composer.effort.minimal",
  low: "composer.effort.low",
  medium: "composer.effort.medium",
  high: "composer.effort.high",
  xhigh: "composer.effort.xhigh",
  max: "composer.effort.max",
  ultra: "composer.effort.ultra",
};

/** A level a newer CLI adds shows with its own name. */
export function effortLabel(
  effort: string,
  t: (key: I18nKey) => string,
): string {
  const key = EFFORT_KEYS[effort];
  return key === undefined ? effort : t(key);
}

/** The model the provider marks as its default, or whatever it uses. */
export function defaultChoice(provider: ProviderInfo): ModelChoice {
  return {
    provider: provider.id,
    model: provider.models.find((model) => model.isDefault)?.id ?? null,
    effort: null,
  };
}

/**
 * What a new thread uses: the last pick while the provider still offers it,
 * or the default of the first installed provider.
 */
export function currentChoice(
  picked: ModelChoice | null,
  providers: readonly ProviderInfo[],
): ModelChoice | null {
  const installed = providers.filter((provider) => provider.installed);
  const provider = installed.find((item) => item.id === picked?.provider);
  if (picked === null || provider === undefined) {
    return installed[0] === undefined ? null : defaultChoice(installed[0]);
  }
  const model = provider.models.find((item) => item.id === picked.model);
  return model === undefined
    ? defaultChoice(provider)
    : chooseModel(picked, provider.id, model);
}

/** The effort stays only if the new model takes it. */
export function chooseModel(
  choice: ModelChoice | null,
  provider: string,
  model: ProviderModelInfo,
): ModelChoice {
  const effort = choice?.effort ?? null;
  return {
    provider,
    model: model.id,
    effort: effort !== null && model.efforts.includes(effort) ? effort : null,
  };
}
