import type { ProviderInfo } from "protocol-ts";
import { Select } from "ui";
import { useI18n } from "../i18n";

export interface ModelChoice {
  provider: string;
  /** Empty means the provider's default model. */
  model: string;
}

const NO_CHOICE = "__no_choice__";
const DEFAULT_MODEL = "__model_default__";

export interface ProviderModelPickerProps {
  /** `null` is "no choice", only reachable when `noChoiceLabel` is given. */
  value: ModelChoice | null;
  /** Every known provider: only the installed ones can be picked. */
  providers: readonly ProviderInfo[];
  onChange: (value: ModelChoice | null) => void;
  providerAriaLabel: string;
  modelAriaLabel: string;
  /** Adds a first option that clears the choice. */
  noChoiceLabel?: string | undefined;
  disabled?: boolean | undefined;
  /** Smaller selects, for a picker that is a footnote of what it sits in. */
  compact?: boolean | undefined;
}

const COMPACT_CLASS =
  "h-7! text-[length:var(--kern-font-size-xs)]! px-[var(--kern-space-2)]!";

interface PickerOption {
  value: string;
  label: string;
  disabled?: boolean;
}

export function ProviderModelPicker({
  value,
  providers,
  onChange,
  providerAriaLabel,
  modelAriaLabel,
  noChoiceLabel,
  disabled,
  compact,
}: ProviderModelPickerProps) {
  const { t } = useI18n();
  const current =
    value === null
      ? null
      : (providers.find((item) => item.id === value.provider) ?? null);

  const providerOptions: PickerOption[] = [];
  if (noChoiceLabel !== undefined) {
    providerOptions.push({ value: NO_CHOICE, label: noChoiceLabel });
  }
  if (value !== null && current === null) {
    providerOptions.push({
      value: value.provider,
      label: t("workflow.agent.providerUnavailable", {
        provider: value.provider,
      }),
      disabled: true,
    });
  }
  for (const provider of providers) {
    providerOptions.push({
      value: provider.id,
      label: provider.installed
        ? provider.name
        : t("task.model.notInstalled", { provider: provider.name }),
      // The current provider stays selectable so the select can show it.
      disabled: !provider.installed && provider.id !== value?.provider,
    });
  }

  const modelOptions: PickerOption[] = [
    { value: DEFAULT_MODEL, label: t("workflow.agent.modelDefault") },
    ...(current?.models ?? []).map((model) => ({
      value: model.id,
      label: model.name,
    })),
  ];
  if (
    value !== null &&
    value.model.length > 0 &&
    !modelOptions.some((option) => option.value === value.model)
  ) {
    modelOptions.push({
      value: value.model,
      label: value.model,
      disabled: true,
    });
  }

  return (
    <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
      <Select
        aria-label={providerAriaLabel}
        value={value === null ? NO_CHOICE : value.provider}
        options={providerOptions}
        disabled={disabled}
        className={compact === true ? COMPACT_CLASS : undefined}
        onValueChange={(next) => {
          if (next === NO_CHOICE) {
            onChange(null);
          } else if (next !== value?.provider) {
            onChange({ provider: next, model: "" });
          }
        }}
      />
      {value !== null ? (
        <Select
          aria-label={modelAriaLabel}
          value={value.model.length > 0 ? value.model : DEFAULT_MODEL}
          options={modelOptions}
          disabled={disabled === true || current === null}
          className={compact === true ? COMPACT_CLASS : undefined}
          onValueChange={(next) =>
            onChange({
              provider: value.provider,
              model: next === DEFAULT_MODEL ? "" : next,
            })
          }
        />
      ) : null}
    </div>
  );
}
