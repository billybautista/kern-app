import { Bug, FlaskConical, GitCompare, Map as MapIcon } from "lucide-react";
import { type I18nKey, useI18n } from "../i18n";
import { seedComposerDraft } from "../state/composer-draft-seed";

const SUGGESTIONS: readonly {
  id: string;
  label: I18nKey;
  prompt: I18nKey;
  Icon: typeof Bug;
}[] = [
  {
    id: "explain",
    label: "home.suggestion.explain",
    prompt: "home.suggestion.explain.prompt",
    Icon: MapIcon,
  },
  {
    id: "bug",
    label: "home.suggestion.bug",
    prompt: "home.suggestion.bug.prompt",
    Icon: Bug,
  },
  {
    id: "tests",
    label: "home.suggestion.tests",
    prompt: "home.suggestion.tests.prompt",
    Icon: FlaskConical,
  },
  {
    id: "changes",
    label: "home.suggestion.changes",
    prompt: "home.suggestion.changes.prompt",
    Icon: GitCompare,
  },
];

/** Requests to start from in an empty session; picking one fills the composer. */
export function StarterSuggestions() {
  const { t } = useI18n();
  return (
    <ul
      data-testid="starter-suggestions"
      className="mt-[var(--kern-space-5)] grid w-full grid-cols-2 gap-[var(--kern-space-3)] text-left"
    >
      {SUGGESTIONS.map(({ id, label, prompt, Icon }) => (
        <li key={id}>
          <button
            type="button"
            data-testid={`starter-${id}`}
            className="kern-focus-ring flex w-full items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] px-[var(--kern-space-4)] py-[var(--kern-space-3)] text-[length:var(--kern-font-size-md)] transition-colors hover:bg-[var(--kern-color-surface)]"
            onClick={() => seedComposerDraft(t(prompt))}
          >
            <span className="flex size-8 shrink-0 items-center justify-center rounded-[var(--kern-radius-full)] bg-[var(--kern-color-bg-sunken)] text-[var(--kern-color-text-muted)]">
              <Icon aria-hidden size={16} strokeWidth={1.75} />
            </span>
            {t(label)}
          </button>
        </li>
      ))}
    </ul>
  );
}
