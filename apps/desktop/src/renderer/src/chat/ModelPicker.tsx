import { Check, ChevronDown, Search } from "lucide-react";
import type { ProviderInfo } from "protocol-ts";
import { useState } from "react";
import { Button, Popover } from "ui";
import { useI18n } from "../i18n";
import {
  chooseModel,
  defaultChoice,
  effortLabel,
  type ModelChoice,
} from "./model-choice";
import { ProviderIcon } from "./ProviderIcon";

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
        className="flex w-[26rem] max-w-[calc(100vw-1rem)] flex-col p-0!"
      >
        <label className="flex items-center gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-3)] py-[var(--kern-space-2)]">
          <Search
            aria-hidden
            size={14}
            strokeWidth={1.75}
            className="shrink-0 text-[var(--kern-color-text-muted)]"
          />
          <input
            aria-label={t("composer.model.search")}
            placeholder={t("composer.model.search")}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            className="min-w-0 flex-1 bg-transparent text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text)] outline-none placeholder:text-[var(--kern-color-text-muted)]"
          />
        </label>
        <fieldset
          aria-label={t("composer.provider.label")}
          className="flex items-center gap-[var(--kern-space-1)] px-[var(--kern-space-2)] py-[var(--kern-space-2)]"
        >
          {providers.map((item) => (
            <button
              key={item.id}
              type="button"
              aria-pressed={item.id === value?.provider}
              aria-label={item.name}
              disabled={!item.installed}
              title={
                item.installed
                  ? item.name
                  : t("task.model.notInstalled", { provider: item.name })
              }
              className={`kern-focus-ring flex size-9 cursor-pointer items-center justify-center rounded-[var(--kern-radius-md)] transition-colors hover:bg-[var(--kern-color-surface)] disabled:cursor-not-allowed disabled:opacity-40 ${item.id === value?.provider ? SELECTED : ""}`}
              onClick={() => {
                if (item.id !== value?.provider) {
                  onChange(defaultChoice(item));
                  setQuery("");
                }
              }}
            >
              <ProviderIcon provider={item.id} size={18} />
            </button>
          ))}
        </fieldset>
        <fieldset
          aria-label={t("composer.model.label")}
          className="flex h-56 max-h-[35vh] min-h-0 flex-col overflow-y-auto px-[var(--kern-space-2)]"
        >
          {shown.map((item) => (
            <button
              key={item.id}
              type="button"
              aria-pressed={item.id === value?.model}
              className={`${ROW} shrink-0 py-[var(--kern-space-2)] ${item.id === value?.model ? SELECTED : ""}`}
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
              <ProviderIcon provider={provider?.id ?? ""} size={16} />
              <span className="min-w-0 flex-1 truncate">{item.name}</span>
              {item.id === value?.model ? (
                <Check
                  aria-hidden
                  size={14}
                  strokeWidth={1.75}
                  className="shrink-0 text-[var(--kern-color-text-muted)]"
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
        {value !== null ? (
          <fieldset
            aria-label={t("composer.effort.label")}
            className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
          >
            <div className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]">
              <ProviderIcon provider={value.provider} size={16} />
              <span className="min-w-0 truncate">{modelName}</span>
            </div>
            {efforts.length === 0 ? (
              <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                {t("composer.effort.unavailable")}
              </p>
            ) : (
              <EffortSlider
                stops={[null, ...efforts]}
                value={value.effort}
                onChange={(effort) => onChange({ ...value, effort })}
              />
            )}
          </fieldset>
        ) : null}
      </Popover.Content>
    </Popover.Root>
  );
}

/**
 * Effort as a track with one stop per level. Each stop is a button, so it
 * works with the keyboard and a screen reader like the list of levels it
 * replaces.
 */
function EffortSlider({
  stops,
  value,
  onChange,
}: {
  stops: ReadonlyArray<string | null>;
  value: string | null;
  onChange: (effort: string | null) => void;
}) {
  const { t } = useI18n();
  const index = Math.max(0, stops.indexOf(value));
  const last = Math.max(1, stops.length - 1);
  const inset = 50 / stops.length;
  return (
    <div className="relative">
      <div
        aria-hidden
        className="absolute top-[0.9rem] h-1.5 -translate-y-1/2 rounded-full bg-[var(--kern-color-surface)]"
        style={{ left: `${inset}%`, right: `${inset}%` }}
      >
        <div
          className="h-full rounded-full bg-[var(--kern-color-accent)]"
          style={{ width: `${(index / last) * 100}%` }}
        />
        <div
          className="absolute top-1/2 size-4 -translate-x-1/2 -translate-y-1/2 rounded-full bg-[var(--kern-color-text)] shadow"
          style={{ left: `${(index / last) * 100}%` }}
        />
      </div>
      <div
        className="relative grid"
        style={{
          gridTemplateColumns: `repeat(${stops.length}, minmax(0, 1fr))`,
        }}
      >
        {stops.map((effort) => (
          <button
            key={effort ?? ""}
            type="button"
            aria-pressed={effort === value}
            className="kern-focus-ring flex cursor-pointer flex-col items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] pt-[0.4rem] pb-[var(--kern-space-1)]"
            onClick={() => onChange(effort)}
          >
            <span aria-hidden className="size-2.5" />
            <span
              className={`max-w-full truncate px-0.5 text-[length:var(--kern-font-size-xs)] ${effort === value ? "font-semibold text-[var(--kern-color-text)]" : "text-[var(--kern-color-text-muted)]"}`}
            >
              {effort === null
                ? t("composer.effort.default")
                : effortLabel(effort, t)}
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}
