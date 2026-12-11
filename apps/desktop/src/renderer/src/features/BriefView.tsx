import type { Brief } from "protocol-ts";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";

function verificationKey(method: string): I18nKey {
  switch (method) {
    case "unit":
      return "setter.verification.unit";
    case "integration":
      return "setter.verification.integration";
    case "e2e":
      return "setter.verification.e2e";
    case "playwright":
      return "setter.verification.playwright";
    case "maestro":
      return "setter.verification.maestro";
    default:
      return "setter.verification.manual";
  }
}

function UseCases({
  title,
  cases,
}: {
  title: string;
  cases: Brief["useCases"];
}) {
  return (
    <section>
      <h3 className="mb-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] font-medium uppercase tracking-wide text-[var(--kern-color-text-muted)]">
        {title}
      </h3>
      <ul className="flex flex-col gap-[var(--kern-space-3)]">
        {cases.map((useCase) => (
          <li
            key={`${useCase.title}-${useCase.description}`}
            className="flex flex-col gap-[var(--kern-space-1)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] p-[var(--kern-space-4)]"
          >
            <p className="text-[length:var(--kern-font-size-sm)] font-medium">
              {useCase.title}
            </p>
            <p className="text-[length:var(--kern-font-size-sm)] leading-relaxed text-[var(--kern-color-text-muted)]">
              {useCase.description}
            </p>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The brief a task works on, as the confirmed plan left it. Read only. */
export function BriefView({
  brief,
  version,
}: {
  brief: Brief;
  version: number;
}) {
  const { t } = useI18n();
  const edgeCases = brief.useCases.filter((useCase) => useCase.edgeCase);
  const mainCases = brief.useCases.filter((useCase) => !useCase.edgeCase);
  return (
    <article
      data-testid="feature-brief"
      data-brief-version={version}
      className="flex flex-col gap-[var(--kern-space-8)]"
    >
      <section>
        <h3 className="mb-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] font-medium uppercase tracking-wide text-[var(--kern-color-text-muted)]">
          {t("setter.summary")}
        </h3>
        <MarkdownMessage text={brief.summary} />
      </section>
      {brief.affectedRepos.length > 0 ? (
        <section>
          <h3 className="mb-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] font-medium uppercase tracking-wide text-[var(--kern-color-text-muted)]">
            {t("setter.repos.title")}
          </h3>
          <ul className="flex flex-col gap-[var(--kern-space-3)]">
            {brief.affectedRepos.map((info) => (
              <li
                key={info.repo}
                className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] p-[var(--kern-space-4)]"
              >
                <span className="text-[length:var(--kern-font-size-sm)] font-medium">
                  {info.repo}
                </span>
                <p className="text-[length:var(--kern-font-size-sm)] leading-relaxed text-[var(--kern-color-text-muted)]">
                  {info.reason}
                  {info.changes.length > 0
                    ? ` · ${t("setter.repos.changes")}: ${info.changes.join(", ")}`
                    : ""}
                </p>
              </li>
            ))}
          </ul>
        </section>
      ) : null}
      {mainCases.length > 0 ? (
        <UseCases title={t("setter.useCases")} cases={mainCases} />
      ) : null}
      {edgeCases.length > 0 ? (
        <UseCases title={t("setter.useCases.edge")} cases={edgeCases} />
      ) : null}
      {brief.acceptanceCriteria.length > 0 ? (
        <section>
          <h3 className="mb-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] font-medium uppercase tracking-wide text-[var(--kern-color-text-muted)]">
            {t("setter.criteria")}
          </h3>
          <ul className="flex flex-col gap-[var(--kern-space-3)]">
            {brief.acceptanceCriteria.map((criterion) => (
              <li
                key={criterion.id}
                className="rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] p-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] leading-relaxed"
              >
                <span className="font-medium">{criterion.id}</span>
                {": "}
                {criterion.statement}
                {" · "}
                {t(verificationKey(criterion.verification))}
              </li>
            ))}
          </ul>
        </section>
      ) : null}
    </article>
  );
}
