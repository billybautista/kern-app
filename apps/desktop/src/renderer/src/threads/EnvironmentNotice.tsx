import type { EnvironmentIssue, ProviderInfo } from "protocol-ts";
import { Button } from "ui";
import { providerName } from "../features/task-models";
import { type I18nKey, useI18n } from "../i18n";
import {
  type UseEnvironmentResult,
  useEnvironment,
} from "../kernd-data/use-environment";
import { useProviders } from "../kernd-data/use-providers";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

const TEXT: Record<EnvironmentIssue["kind"], { what: I18nKey; fix: I18nKey }> =
  {
    provider_missing: {
      what: "environment.providerMissing",
      fix: "environment.providerMissing.fix",
    },
    provider_logged_out: {
      what: "environment.providerLoggedOut",
      fix: "environment.providerLoggedOut.fix",
    },
    git_missing: {
      what: "environment.gitMissing",
      fix: "environment.gitMissing.fix",
    },
    gh_missing: {
      what: "environment.ghMissing",
      fix: "environment.ghMissing.fix",
    },
    gh_logged_out: {
      what: "environment.ghLoggedOut",
      fix: "environment.ghLoggedOut.fix",
    },
    tool_missing: {
      what: "environment.toolMissing",
      fix: "environment.toolMissing.fix",
    },
  };

/**
 * What the machine lacks for the plan's tasks to run, shown over the button
 * that confirms them so the user hears about it before the tasks exist. It
 * only warns: the user may confirm anyway.
 */
export function EnvironmentNotice({
  threadId,
  enabled,
}: {
  threadId: string;
  enabled: boolean;
}) {
  const environment = useEnvironment(threadId, enabled);
  if ((environment.issues ?? []).length === 0) {
    return null;
  }
  return <WithProviderNames environment={environment} />;
}

/** Asks for the providers only when there is something to name. */
function WithProviderNames({
  environment,
}: {
  environment: UseEnvironmentResult;
}) {
  const providers = useProviders();
  return (
    <EnvironmentIssues
      environment={environment}
      providers={providers.data ?? []}
    />
  );
}

export function EnvironmentIssues({
  environment,
  providers,
}: {
  environment: UseEnvironmentResult;
  providers: readonly ProviderInfo[];
}) {
  const { t } = useI18n();
  const issues = environment.issues ?? [];
  if (issues.length === 0) {
    return null;
  }
  const stops = issues.some((issue) => !issue.covered);
  return (
    <div
      role="status"
      data-testid="environment"
      className={`flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] border-l-4 p-[var(--kern-space-3)] font-[family-name:var(--kern-font-sans)] ${
        stops
          ? "border-l-[var(--kern-color-warning)]"
          : "border-l-[var(--kern-color-border)]"
      }`}
    >
      <p className="text-[length:var(--kern-font-size-sm)] font-medium">
        {t(stops ? "environment.title" : "environment.titleCovered")}
      </p>
      <ul className="flex flex-col gap-[var(--kern-space-2)]">
        {issues.map((issue) => {
          const values = {
            provider: providerName(providers, issue.subject ?? ""),
            tool: issue.subject ?? "",
            agents: (issue.agents ?? []).join(", "),
            repos: (issue.repos ?? []).join(", "),
          };
          const text = TEXT[issue.kind];
          return (
            <li
              key={`${issue.kind}:${issue.subject ?? ""}`}
              data-testid="environment-issue"
              className="flex flex-col"
            >
              <span className="text-[length:var(--kern-font-size-sm)]">
                {t(text.what, values)}
              </span>
              <span className={MUTED}>
                {issue.covered ? t("environment.covered") : t(text.fix, values)}
              </span>
            </li>
          );
        })}
      </ul>
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="ghost"
          data-testid="environment-recheck"
          disabled={environment.checking}
          onClick={() => void environment.recheck()}
        >
          {environment.checking
            ? t("environment.checking")
            : t("environment.recheck")}
        </Button>
      </div>
    </div>
  );
}
