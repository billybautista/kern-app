import { Check, ChevronDown } from "lucide-react";
import type { ProviderInfo } from "protocol-ts";
import { useState } from "react";
import { Button, Input, Popover } from "ui";
import { useI18n } from "../i18n";
import {
  chooseModel,
  defaultChoice,
  effortLabel,
  type ModelChoice,
} from "./model-choice";
import { ProviderIcon } from "./ProviderIcon";

/** Above this many models the list gets a search box. */
const SEARCH_FROM = 10;
const ROW =
  "kern-focus-ring flex w-full cursor-pointer items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-left text-[length:var(--kern-font-size-sm)] transition-colors hover:bg-[var(--kern-color-surface)] disabled:cursor-not-allowed disabled:opacity-50";
const SELECTED = "bg-[var(--kern-color-surface)]";

/** Provider, model and effort of a new thread, behind a single button. */
export function ModelPicker({
  providers,
  value,
  onChange,
}: {
  providers: readonly ProviderInfo[];
  value: ModelChoice | null;
  onChange: (value: ModelChoice) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");

  const provider = providers.find((item) => item.id === value?.provider);
  const models = provider?.models ?? [];
  const model = models.find((item) => item.id === value?.model);
  const efforts = model?.efforts ?? [];
  const wanted = query.trim().toLowerCase();
  const shown = models.filter((item) =>
    `${item.name} ${item.id}`.toLowerCase().includes(wanted),
  );
  const modelName =
    value === null
      ? t("composer.provider.empty")
      : (model?.name ?? value.model ?? t("composer.model.default"));

  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        setQuery("");
      }}
    >
      <Popover.Trigger asChild>
        <Button
          size="sm"
          variant="ghost"
          data-testid="composer-model"
          className="min-w-0 shrink! gap-[var(--kern-space-2)]!"
          title={t("composer.model.pick")}
        >
          <span className="sr-only">{t("composer.model.pick")}: </span>
          {value !== null ? (
            <>
              <ProviderIcon provider={value.provider} />
              <span className="sr-only">{provider?.name}</span>
            </>
          ) : null}
          <span className="min-w-0 truncate text-[var(--kern-color-text)]">
            {modelName}
          </span>
          {value !== null && value.effort !== null ? (
            <span className="shrink-0 font-normal">
              {effortLabel(value.effort, t)}
            </span>
          ) : null}
          <ChevronDown
            aria-hidden
            size={14}
            strokeWidth={1.75}
            className="shrink-0"
          />
        </Button>
      </Popover.Trigger>
      <Popover.Content
        align="end"
        aria-label={t("composer.model.pick")}
        className="flex w-[28rem] max-w-[calc(100vw-1rem)] flex-col"
      >
        <div className="flex h-72 max-h-[40vh] min-h-0">
          <fieldset
            aria-label={t("composer.provider.label")}
            className="flex w-40 shrink-0 flex-col gap-[var(--kern-space-1)] border-r border-[var(--kern-color-border)] p-[var(--kern-space-2)]"
          >
            {providers.map((item) => (
              <button
                key={item.id}
                type="button"
                aria-pressed={item.id === value?.provider}
                disabled={!item.installed}
                title={
                  item.installed
                    ? undefined
                    : t("task.model.notInstalled", { provider: item.name })
                }
                className={`${ROW} ${item.id === value?.provider ? SELECTED : ""}`}
                onClick={() => {
                  if (item.id !== value?.provider) {
                    onChange(defaultChoice(item));
                    setQuery("");
                  }
                }}
              >
                <ProviderIcon provider={item.id} size={16} tile />
                <span className="min-w-0 truncate">{item.name}</span>
              </button>
            ))}
          </fieldset>
          <div className="flex min-w-0 flex-1 flex-col gap-[var(--kern-space-2)] p-[var(--kern-space-2)]">
            {models.length >= SEARCH_FROM ? (
              <Input
                aria-label={t("composer.model.search")}
                placeholder={t("composer.model.search")}
                value={query}
                onChange={(event) => setQuery(event.target.value)}
              />
            ) : null}
            <fieldset
              aria-label={t("composer.model.label")}
              className="flex min-h-0 flex-1 flex-col overflow-y-auto"
            >
              {shown.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  aria-pressed={item.id === value?.model}
                  className={`${ROW} shrink-0 justify-between ${item.id === value?.model ? SELECTED : ""}`}
                  onClick={() => {
                    if (provider === undefined) {
                      return;
                    }
                    onChange(chooseModel(value, provider.id, item));
                    if (item.efforts.length === 0) {
                      setOpen(false);
                    }
                  }}
                >
                  <span className="min-w-0 truncate">{item.name}</span>
                  {item.id === value?.model ? (
                    <Check
                      aria-hidden
                      size={14}
                      strokeWidth={1.75}
                      className="shrink-0 text-[var(--kern-color-accent-text)]"
                    />
                  ) : null}
                </button>
              ))}
              {shown.length === 0 ? (
                <p className="p-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                  {t(
                    models.length === 0
                      ? "composer.model.default"
                      : "composer.model.noMatch",
                  )}
                </p>
              ) : null}
            </fieldset>
          </div>
        </div>
        {value !== null ? (
          <fieldset
            aria-label={t("composer.effort.label")}
            className="flex flex-wrap items-center gap-[var(--kern-space-1)] border-t border-[var(--kern-color-border)] p-[var(--kern-space-2)]"
          >
            <span
              aria-hidden
              className="w-full px-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
            >
              {t("composer.effort.label")}
            </span>
            {efforts.length === 0 ? (
              <p className="px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                {t("composer.effort.unavailable")}
              </p>
            ) : null}
            {(efforts.length === 0 ? [] : [null, ...efforts]).map((effort) => (
              <button
                key={effort ?? ""}
                type="button"
                aria-pressed={effort === value.effort}
                className={`${ROW} w-auto! ${effort === value.effort ? SELECTED : "text-[var(--kern-color-text-muted)]"}`}
                onClick={() => onChange({ ...value, effort })}
              >
                {effort === null
                  ? t("composer.effort.default")
                  : effortLabel(effort, t)}
              </button>
            ))}
          </fieldset>
        ) : null}
      </Popover.Content>
    </Popover.Root>
  );
}
