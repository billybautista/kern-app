import { Badge, Button } from "ui";
import { useI18n } from "../i18n";
import { useProviders } from "../kernd-data";
import { describeProviderStatus } from "./provider-guidance";

export interface WelcomeViewProps {
  onCreateWorkspace: () => void;
  onSkip: () => void;
}

export function WelcomeView({ onCreateWorkspace, onSkip }: WelcomeViewProps) {
  const { t } = useI18n();
  const {
    data: providers,
    loading,
    refreshing,
    error,
    reload,
    refresh,
  } = useProviders();

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-6)] p-[var(--kern-space-6)]">
      <header className="flex flex-col gap-[var(--kern-space-2)]">
        <h2 className="text-[length:var(--kern-font-size-2xl)] font-semibold tracking-tight text-[var(--kern-color-text)]">
          {t("onboarding.title")}
        </h2>
        <p className="text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)]">
          {t("onboarding.subtitle")}
        </p>
      </header>

      <section
        aria-labelledby="onboarding-providers-heading"
        className="flex flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-4)]"
      >
        <div className="flex items-center justify-between gap-[var(--kern-space-3)]">
          <h3
            id="onboarding-providers-heading"
            className="text-[length:var(--kern-font-size-lg)] font-semibold text-[var(--kern-color-text)]"
          >
            {t("onboarding.providersHeading")}
          </h3>
          <Button
            size="sm"
            variant="secondary"
            disabled={loading || refreshing}
            onClick={() => {
              void refresh();
            }}
          >
            {refreshing ? t("onboarding.rechecking") : t("onboarding.recheck")}
          </Button>
        </div>

        {loading && providers === null ? (
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("onboarding.loading")}
          </p>
        ) : null}

        {error !== null ? (
          <div
            role="alert"
            className="flex items-center justify-between gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-danger)] bg-[color-mix(in_srgb,var(--kern-color-danger)_12%,transparent)] p-[var(--kern-space-3)]"
          >
            <div className="flex flex-col gap-[var(--kern-space-1)]">
              <p className="text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-danger)]">
                {t("onboarding.error")}
              </p>
              <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                {t(error)}
              </p>
            </div>
            <Button size="sm" variant="secondary" onClick={reload}>
              {t("onboarding.retry")}
            </Button>
          </div>
        ) : null}

        {providers !== null && providers.length > 0 ? (
          <ul className="flex flex-col gap-[var(--kern-space-2)]">
            {providers.map((provider) => {
              const info = describeProviderStatus(provider);
              return (
                <li
                  key={provider.id}
                  data-testid={`provider-row-${provider.id}`}
                  className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] p-[var(--kern-space-3)]"
                >
                  <div className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)]">
                    <div className="flex items-center gap-[var(--kern-space-2)]">
                      <span className="text-[length:var(--kern-font-size-md)] font-medium text-[var(--kern-color-text)]">
                        {provider.name}
                      </span>
                      {provider.version !== undefined &&
                      provider.version !== null ? (
                        <span className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                          {t("onboarding.version", {
                            version: provider.version,
                          })}
                        </span>
                      ) : null}
                    </div>
                    <div className="flex items-center gap-[var(--kern-space-2)]">
                      <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                        {t(info.installedKey)}
                      </span>
                      <Badge tone={info.badgeTone}>{t(info.badgeKey)}</Badge>
                    </div>
                  </div>
                  {info.guidanceKey !== null ? (
                    <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                      {t(info.guidanceKey)}
                    </p>
                  ) : null}
                </li>
              );
            })}
          </ul>
        ) : null}
      </section>

      <section
        aria-labelledby="onboarding-tools-heading"
        className="flex flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-4)]"
      >
        <h3
          id="onboarding-tools-heading"
          className="text-[length:var(--kern-font-size-lg)] font-semibold text-[var(--kern-color-text)]"
        >
          {t("onboarding.toolsHeading")}
        </h3>
        <ul className="flex flex-col gap-[var(--kern-space-2)]">
          <li className="flex flex-col gap-[var(--kern-space-1)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] p-[var(--kern-space-3)]">
            <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
              <span className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text)]">
                {t("onboarding.tools.git.name")}
              </span>
              <Badge tone="info">{t("onboarding.toolsUnverified")}</Badge>
            </div>
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("onboarding.tools.git.guide")}
            </p>
          </li>
          <li className="flex flex-col gap-[var(--kern-space-1)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] p-[var(--kern-space-3)]">
            <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
              <span className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text)]">
                {t("onboarding.tools.gh.name")}
              </span>
              <Badge tone="info">{t("onboarding.toolsUnverified")}</Badge>
            </div>
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("onboarding.tools.gh.guide")}
            </p>
          </li>
        </ul>
      </section>

      <div className="flex items-center gap-[var(--kern-space-3)]">
        <Button variant="primary" onClick={onCreateWorkspace}>
          {t("onboarding.actions.createWorkspace")}
        </Button>
        <Button variant="ghost" onClick={onSkip}>
          {t("onboarding.actions.skip")}
        </Button>
      </div>
    </div>
  );
}
