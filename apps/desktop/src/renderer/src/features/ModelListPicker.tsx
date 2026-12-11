import { Check, ChevronDown, ChevronUp, Search } from "lucide-react";
import type { ProviderInfo } from "protocol-ts";
import { useState } from "react";
import { ProviderIcon } from "../chat/ProviderIcon";
import { useI18n } from "../i18n";
import type { ModelChoice } from "./ProviderModelPicker";

/**
 * Provider and model in plain sight: the providers as icons on top, the models
 * of the chosen one below, each with its icon and a check on the current one.
 */
export function ModelListPicker({
  value,
  providers,
  onChange,
  providerAriaLabel,
  modelAriaLabel,
  disabled = false,
}: {
  value: ModelChoice;
  providers: readonly ProviderInfo[];
  onChange: (value: ModelChoice) => void;
  providerAriaLabel: string;
  modelAriaLabel: string;
  disabled?: boolean;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  // The provider whose models are listed. Choosing another one only changes
  // the list: nothing is saved until a model of it is picked.
  const [browsed, setBrowsed] = useState(value.provider);
  const saved = providers.find((item) => item.id === value.provider) ?? null;
  const current = providers.find((item) => item.id === browsed) ?? null;
  const models = current?.models ?? [];
  const unknownModel =
    browsed === value.provider &&
    value.model.length > 0 &&
    !models.some((model) => model.id === value.model);
  const allRows = [
    { id: "", name: t("workflow.agent.modelDefault") },
    ...models.map((model) => ({ id: model.id, name: model.name })),
    ...(unknownModel ? [{ id: value.model, name: value.model }] : []),
  ];
  const savedRows = saved?.models ?? [];
  const needle = query.trim().toLowerCase();
  const rows =
    needle === ""
      ? allRows
      : allRows.filter(
          (row) =>
            row.name.toLowerCase().includes(needle) ||
            row.id.toLowerCase().includes(needle),
        );

  const currentName =
    value.model === ""
      ? t("workflow.agent.modelDefault")
      : (savedRows.find((model) => model.id === value.model)?.name ??
        value.model);

  // Closed: what it runs on, in one row. Open: every provider and model.
  if (!open) {
    return (
      <button
        type="button"
        aria-expanded={false}
        aria-label={modelAriaLabel}
        disabled={disabled}
        onClick={() => {
          setBrowsed(value.provider);
          setOpen(true);
        }}
        className="kern-focus-ring flex h-10 w-full cursor-pointer items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] text-left text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text)] disabled:cursor-not-allowed"
      >
        <ProviderIcon provider={value.provider} size={18} />
        <span className="min-w-0 flex-1 truncate">
          {saved?.name ?? value.provider}
          <span className="text-[var(--kern-color-text-muted)]">
            {" · "}
            {currentName}
          </span>
        </span>
        <ChevronDown
          aria-hidden
          size={16}
          strokeWidth={1.75}
          className="shrink-0 text-[var(--kern-color-text-muted)]"
        />
      </button>
    );
  }

  return (
    <div className="flex flex-col gap-[var(--kern-space-3)]">
      <label className="flex h-10 items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-bg)] pr-[var(--kern-space-1)] pl-[var(--kern-space-3)] text-[var(--kern-color-text-muted)] ring-1 ring-transparent transition-shadow focus-within:text-[var(--kern-color-text)] focus-within:ring-[var(--kern-color-accent-text)]">
        <Search aria-hidden size={16} strokeWidth={1.75} />
        <input
          type="search"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder={t("modelChain.search")}
          aria-label={t("modelChain.search")}
          disabled={disabled || current === null}
          className="min-w-0 flex-1 bg-transparent text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text)] outline-none placeholder:text-[var(--kern-color-text-muted)]"
        />
        <button
          type="button"
          aria-expanded
          aria-label={modelAriaLabel}
          onClick={() => {
            setQuery("");
            setOpen(false);
          }}
          className="kern-focus-ring flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-[var(--kern-radius-md)] hover:text-[var(--kern-color-text)]"
        >
          <ChevronUp aria-hidden size={16} strokeWidth={1.75} />
        </button>
      </label>
      <fieldset
        aria-label={providerAriaLabel}
        className="m-0 flex min-w-0 flex-wrap items-center gap-[var(--kern-space-2)] border-0 p-0"
      >
        {providers.map((provider) => {
          const selected = provider.id === browsed;
          return (
            <button
              key={provider.id}
              type="button"
              aria-pressed={selected}
              aria-label={provider.name}
              title={
                provider.installed
                  ? provider.name
                  : t("task.model.notInstalled", { provider: provider.name })
              }
              disabled={disabled || (!provider.installed && !selected)}
              onClick={() => {
                setQuery("");
                setBrowsed(provider.id);
              }}
              className={`kern-focus-ring flex size-10 cursor-pointer items-center justify-center rounded-[var(--kern-radius-lg)] transition-colors disabled:cursor-not-allowed disabled:opacity-40 ${
                selected
                  ? "bg-[color-mix(in_srgb,var(--kern-color-accent-text)_22%,transparent)]"
                  : "hover:bg-[var(--kern-color-border)]"
              }`}
            >
              <ProviderIcon provider={provider.id} size={20} />
            </button>
          );
        })}
      </fieldset>
      <ul
        aria-label={modelAriaLabel}
        className="flex max-h-60 flex-col overflow-y-auto"
      >
        {rows.length === 0 ? (
          <li className="px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("modelChain.searchEmpty")}
          </li>
        ) : null}
        {rows.map((row) => {
          const selected = browsed === value.provider && row.id === value.model;
          return (
            <li key={row.id === "" ? "default" : row.id}>
              <button
                type="button"
                aria-pressed={selected}
                disabled={disabled || current === null}
                onClick={() => {
                  onChange({ provider: browsed, model: row.id });
                  setQuery("");
                  setOpen(false);
                }}
                className={`kern-focus-ring flex h-10 w-full cursor-pointer items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] px-[var(--kern-space-3)] text-left text-[length:var(--kern-font-size-md)] transition-colors disabled:cursor-not-allowed ${
                  selected
                    ? "text-[var(--kern-color-text)]"
                    : "text-[var(--kern-color-text)] hover:bg-[var(--kern-color-border)]"
                }`}
              >
                <ProviderIcon provider={browsed} size={16} />
                <span className="min-w-0 truncate">{row.name}</span>
                {selected ? (
                  <Check
                    aria-hidden
                    size={14}
                    strokeWidth={2}
                    className="shrink-0 text-[var(--kern-color-text-muted)]"
                  />
                ) : null}
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
