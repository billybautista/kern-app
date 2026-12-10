import { ArrowDown, ArrowUp, Plus, X } from "lucide-react";
import type { ModelRef, ProviderInfo } from "protocol-ts";
import { Button } from "ui";
import { useI18n } from "../i18n";
import { type ModelChoice, ProviderModelPicker } from "./ProviderModelPicker";

/** At most this many models in a chain: the primary and its fallbacks. */
export const MAX_CHAIN = 5;

function choiceOf(model: ModelRef | undefined): ModelChoice {
  return { provider: model?.providerId ?? "", model: model?.modelId ?? "" };
}

function refOf(choice: ModelChoice): ModelRef {
  return {
    providerId: choice.provider,
    ...(choice.model.length > 0 ? { modelId: choice.model } : {}),
  };
}

/**
 * An agent's models in order: the primary, then the ones it goes on with when
 * the one before cannot run (out of tokens, not logged in).
 */
export function ModelChainEditor({
  chain,
  providers,
  label,
  disabled = false,
  onChange,
}: {
  chain: readonly ModelRef[];
  providers: readonly ProviderInfo[];
  /** Who the models are for, read by screen readers. */
  label: string;
  disabled?: boolean;
  onChange: (chain: ModelRef[]) => void;
}) {
  const { t } = useI18n();
  const rows = chain.length > 0 ? chain : [refOf({ provider: "", model: "" })];
  const firstInstalled =
    providers.find((provider) => provider.installed)?.id ?? "";

  function move(index: number, by: -1 | 1) {
    const next = [...rows];
    const target = index + by;
    const [moved] = next.splice(index, 1);
    if (moved === undefined || target < 0 || target > next.length) {
      return;
    }
    next.splice(target, 0, moved);
    onChange(next);
  }

  return (
    <div className="flex flex-col gap-[var(--kern-space-2)]">
      {rows.map((model, index) => {
        const name =
          index === 0
            ? t("modelChain.primary")
            : t("modelChain.fallback", { position: index });
        return (
          <div
            // Rows have no id of their own and move as a whole.
            // biome-ignore lint/suspicious/noArrayIndexKey: the position is the identity
            key={index}
            className="flex flex-wrap items-center gap-[var(--kern-space-2)]"
            data-testid="model-chain-row"
          >
            <span className="w-20 shrink-0 text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {name}
            </span>
            <div className="min-w-0 flex-1">
              <ProviderModelPicker
                value={choiceOf(model)}
                providers={providers}
                disabled={disabled}
                compact
                providerAriaLabel={`${label} ${name} ${t("settings.team.provider")}`}
                modelAriaLabel={`${label} ${name} ${t("settings.team.model")}`}
                onChange={(choice) => {
                  if (choice === null) {
                    return;
                  }
                  onChange(
                    rows.map((item, at) =>
                      at === index ? refOf(choice) : item,
                    ),
                  );
                }}
              />
            </div>
            {rows.length > 1 && !disabled ? (
              <div className="flex shrink-0 gap-[var(--kern-space-1)]">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={index === 0}
                  aria-label={`${t("modelChain.up")} ${name}`}
                  onClick={() => move(index, -1)}
                >
                  <ArrowUp size={14} aria-hidden />
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={index === rows.length - 1}
                  aria-label={`${t("modelChain.down")} ${name}`}
                  onClick={() => move(index, 1)}
                >
                  <ArrowDown size={14} aria-hidden />
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`${t("modelChain.remove")} ${name}`}
                  onClick={() => onChange(rows.filter((_, at) => at !== index))}
                >
                  <X size={14} aria-hidden />
                </Button>
              </div>
            ) : null}
          </div>
        );
      })}
      {!disabled && rows.length < MAX_CHAIN ? (
        <div>
          <Button
            size="sm"
            variant="ghost"
            data-testid="model-chain-add"
            onClick={() =>
              onChange([
                ...rows,
                refOf({ provider: firstInstalled, model: "" }),
              ])
            }
          >
            <Plus size={14} aria-hidden />
            {t("modelChain.add")}
          </Button>
        </div>
      ) : null}
      {rows.length > 1 ? (
        <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("modelChain.help")}
        </p>
      ) : null}
    </div>
  );
}
