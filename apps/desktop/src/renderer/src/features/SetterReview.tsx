import type { Brief, BriefVersion, HumanTaskItem } from "protocol-ts";
import { useState } from "react";
import { Button, Input } from "ui";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import {
  catalogRepos,
  diffBriefs,
  formatAnswers,
  orderedRepoSelection,
  toggleRepoSelection,
} from "./brief-model";
import type { RepoMismatch } from "./use-feature-session";

export interface SetterReviewProps {
  approved: boolean;
  /** The task started and its brief is approved together with the plan. */
  planning?: boolean;
  /** A sized task starts from its size panel; approving only picks a workflow. */
  sized?: boolean;
  workspaceRepoNames: readonly string[];
  versions: readonly BriefVersion[];
  tasks: readonly HumanTaskItem[];
  streamText: string;
  reviewPending: boolean;
  pendingRepoNames: readonly string[] | null;
  mismatch: RepoMismatch | null;
  viewVersion: number | null;
  approving: boolean;
  answering: boolean;
  errorKey: I18nKey | null;
  onViewVersion: (version: number | null) => void;
  onAcknowledgeMismatch: () => void;
  onToggleRepo: (names: readonly string[]) => Promise<boolean>;
  onAdjust: (text: string) => Promise<boolean>;
  onAnswers: (text: string) => Promise<boolean>;
  onApprove: () => Promise<void>;
}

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

export function SetterReview({
  approved,
  planning = false,
  sized = false,
  workspaceRepoNames,
  versions,
  tasks,
  streamText,
  reviewPending,
  pendingRepoNames,
  mismatch,
  viewVersion,
  approving,
  answering,
  errorKey,
  onViewVersion,
  onAcknowledgeMismatch,
  onToggleRepo,
  onAdjust,
  onAnswers,
  onApprove,
}: SetterReviewProps) {
  const { t } = useI18n();
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [adjustText, setAdjustText] = useState("");
  const [repoError, setRepoError] = useState(false);
  const latest = versions.at(-1) ?? null;
  const viewed =
    versions.find(
      (version) => version.version === (viewVersion ?? latest?.version),
    ) ?? latest;
  const viewingHistory =
    latest !== null && viewed !== null && viewed.version !== latest.version;
  const questionTask = tasks.find(
    (task) => task.status === "pending" && task.step === "brief_questions",
  );
  const questionsBlocking =
    latest !== null &&
    latest.brief.questions.length > 0 &&
    questionTask !== undefined;
  const readyDisabled =
    approved ||
    latest === null ||
    questionsBlocking ||
    reviewPending ||
    viewingHistory ||
    mismatch !== null ||
    approving ||
    (workspaceRepoNames.length > 0 &&
      (pendingRepoNames ?? latest.brief.affectedRepos.map((repo) => repo.repo))
        .length === 0);

  const previous =
    viewed === null
      ? null
      : (versions
          .filter((version) => version.version < viewed.version)
          .at(-1) ?? null);
  const changes =
    viewed !== null && previous !== null
      ? diffBriefs(previous.brief, viewed.brief)
      : [];

  const confirmedNames =
    latest?.brief.affectedRepos.map((repo) => repo.repo) ?? [];
  const catalog = catalogRepos(workspaceRepoNames, confirmedNames);
  const selected = pendingRepoNames ?? confirmedNames;

  async function toggle(repo: string): Promise<void> {
    if (approved || viewingHistory || reviewPending) {
      return;
    }
    const next = toggleRepoSelection(
      catalog,
      selected,
      repo,
      workspaceRepoNames.length > 0,
    );
    if (next === null) {
      setRepoError(true);
      return;
    }
    setRepoError(false);
    await onToggleRepo(next);
  }

  async function submitAnswers(brief: Brief): Promise<void> {
    const text = formatAnswers(brief.questions, answers);
    if (text === null) {
      return;
    }
    const accepted = await onAnswers(text);
    if (accepted) {
      setAnswers({});
    }
  }

  async function submitAdjust(): Promise<void> {
    const text = adjustText.trim();
    if (text.length === 0 || reviewPending) {
      return;
    }
    const accepted = await onAdjust(text);
    if (accepted) {
      setAdjustText("");
    }
  }

  return (
    <div
      className="flex flex-col gap-[var(--kern-space-4)]"
      data-testid="setter-review"
    >
      {errorKey !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(errorKey)}
        </p>
      ) : null}

      <section
        aria-label={t("setter.stream.label")}
        data-testid="setter-stream"
        className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
      >
        <h3 className="mb-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium">
          {t("setter.stream.label")}
        </h3>
        {streamText.length > 0 ? (
          <p className="whitespace-pre-wrap text-[length:var(--kern-font-size-sm)]">
            {streamText}
          </p>
        ) : (
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {latest === null
              ? t("setter.stream.waiting")
              : t("setter.stream.idle")}
          </p>
        )}
      </section>

      {viewed === null ? null : (
        <BriefBody
          brief={viewed.brief}
          version={viewed.version}
          catalog={catalog}
          selected={orderedRepoSelection(catalog, selected)}
          pending={pendingRepoNames !== null}
          locked={approved || viewingHistory || reviewPending}
          repoError={repoError}
          onToggle={(repo) => void toggle(repo)}
        />
      )}

      {mismatch !== null ? (
        <div
          role="status"
          data-testid="setter-repo-mismatch"
          className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] p-[var(--kern-space-3)]"
        >
          <p className="text-[length:var(--kern-font-size-sm)]">
            {t("setter.repos.mismatch")}
          </p>
          <p className="text-[length:var(--kern-font-size-sm)]">
            {t("setter.repos.requested", {
              names: mismatch.requested.join(", "),
            })}
          </p>
          <p className="text-[length:var(--kern-font-size-sm)]">
            {t("setter.repos.confirmed", {
              names: mismatch.confirmed.join(", "),
            })}
          </p>
          <p className="text-[length:var(--kern-font-size-sm)]">
            {t("setter.repos.missing", {
              names: mismatch.missing.join(", ") || "—",
            })}
          </p>
          <p className="text-[length:var(--kern-font-size-sm)]">
            {t("setter.repos.extra", {
              names: mismatch.extra.join(", ") || "—",
            })}
          </p>
          <Button size="sm" variant="secondary" onClick={onAcknowledgeMismatch}>
            {t("setter.repos.accept")}
          </Button>
        </div>
      ) : null}

      {latest !== null && latest.brief.questions.length > 0 && !approved ? (
        <section
          className="flex flex-col gap-[var(--kern-space-2)]"
          data-testid="setter-questions"
        >
          <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
            {t("setter.questions")}
          </h3>
          {latest.brief.questions.map((question) => (
            <div
              key={question.id}
              className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]"
            >
              <label htmlFor={`setter-question-${question.id}`}>
                {question.question}
              </label>
              <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                {question.why}
              </span>
              <Input
                id={`setter-question-${question.id}`}
                aria-label={question.question}
                value={answers[question.id] ?? ""}
                disabled={answering || questionTask === undefined}
                placeholder={t("setter.questions.placeholder")}
                onChange={(event) =>
                  setAnswers((current) => ({
                    ...current,
                    [question.id]: event.target.value,
                  }))
                }
              />
            </div>
          ))}
          <Button
            size="sm"
            variant="secondary"
            disabled={answering || questionTask === undefined}
            onClick={() => void submitAnswers(latest.brief)}
          >
            {answering
              ? t("setter.questions.submitting")
              : t("setter.questions.submit")}
          </Button>
        </section>
      ) : null}

      {approved ? (
        <p
          className="text-[length:var(--kern-font-size-sm)]"
          data-testid="setter-approved"
        >
          {t("setter.approved")}
        </p>
      ) : latest === null ? null : (
        <section className="flex flex-col gap-[var(--kern-space-2)]">
          <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
            <label htmlFor="setter-adjust">{t("setter.adjust.label")}</label>
            <Input
              id="setter-adjust"
              aria-label={t("setter.adjust.label")}
              data-testid="setter-adjust-input"
              value={adjustText}
              disabled={reviewPending || latest === null}
              placeholder={t("setter.adjust.placeholder")}
              onChange={(event) => setAdjustText(event.target.value)}
            />
          </div>
          <div className="flex flex-wrap gap-[var(--kern-space-2)]">
            <Button
              size="sm"
              variant="secondary"
              disabled={
                reviewPending ||
                latest === null ||
                adjustText.trim().length === 0
              }
              onClick={() => void submitAdjust()}
            >
              {reviewPending
                ? t("setter.adjust.pending")
                : t("setter.adjust.submit")}
            </Button>
            {planning ? null : (
              <Button
                variant={sized ? "ghost" : "primary"}
                data-testid="setter-ready"
                disabled={readyDisabled}
                onClick={() => void onApprove()}
              >
                {approving
                  ? t("setter.ready.pending")
                  : t(sized ? "setter.otherWorkflow" : "setter.ready")}
              </Button>
            )}
          </div>
        </section>
      )}

      {versions.length > 0 ? (
        <details data-testid="setter-history">
          <summary className="kern-focus-ring cursor-pointer text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("setter.versions")}
          </summary>
          <div className="mt-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-2)]">
            <ul className="flex list-none flex-wrap gap-[var(--kern-space-2)] p-0">
              <li>
                <Button
                  size="sm"
                  variant={viewVersion === null ? "primary" : "secondary"}
                  onClick={() => onViewVersion(null)}
                >
                  {t("setter.versions.current")}
                </Button>
              </li>
              {versions.map((version) => (
                <li key={version.version}>
                  <Button
                    size="sm"
                    variant={
                      viewVersion === version.version ? "primary" : "ghost"
                    }
                    data-testid={`setter-version-${version.version}`}
                    onClick={() => onViewVersion(version.version)}
                  >
                    {t("setter.versions.open", { version: version.version })}
                  </Button>
                </li>
              ))}
            </ul>
            <div
              data-testid="setter-diff"
              className="text-[length:var(--kern-font-size-sm)]"
            >
              <h4 className="font-medium">{t("setter.diff.title")}</h4>
              {changes.length === 0 ? (
                <p className="text-[var(--kern-color-text-muted)]">
                  {t("setter.diff.empty")}
                </p>
              ) : (
                <ul className="flex flex-col gap-[var(--kern-space-1)]">
                  {changes.map((change) => (
                    <li key={change.field}>
                      <span className="font-medium">{change.field}</span>
                      {": "}
                      {change.detail}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>
        </details>
      ) : null}
    </div>
  );
}

function BriefBody({
  brief,
  version,
  catalog,
  selected,
  pending,
  locked,
  repoError,
  onToggle,
}: {
  brief: Brief;
  version: number;
  catalog: readonly string[];
  selected: readonly string[];
  pending: boolean;
  locked: boolean;
  repoError: boolean;
  onToggle: (repo: string) => void;
}) {
  const { t } = useI18n();
  const edgeCases = brief.useCases.filter((useCase) => useCase.edgeCase);
  const mainCases = brief.useCases.filter((useCase) => !useCase.edgeCase);
  return (
    <article
      data-testid="setter-brief"
      data-brief-version={version}
      className="flex flex-col gap-[var(--kern-space-4)]"
    >
      <section>
        <h3 className="mb-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-medium">
          {t("setter.summary")}
        </h3>
        <MarkdownMessage text={brief.summary} />
      </section>
      <section>
        <h3 className="mb-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-medium">
          {t("setter.repos.title")}
          {pending ? ` · ${t("setter.repos.pending")}` : ""}
        </h3>
        <ul
          className="flex flex-col gap-[var(--kern-space-2)]"
          aria-label={t("setter.repos.title")}
        >
          {catalog.map((name) => {
            const info = brief.affectedRepos.find((repo) => repo.repo === name);
            return (
              <li
                key={name}
                className="flex flex-col gap-[var(--kern-space-1)]"
              >
                <label className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]">
                  <input
                    type="checkbox"
                    checked={selected.includes(name)}
                    disabled={locked}
                    aria-label={name}
                    onChange={() => onToggle(name)}
                  />
                  <span className="font-medium">{name}</span>
                </label>
                {info !== undefined ? (
                  <p className="pl-[var(--kern-space-5)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                    {info.reason}
                    {info.changes.length > 0
                      ? ` · ${t("setter.repos.changes")}: ${info.changes.join(", ")}`
                      : ""}
                  </p>
                ) : null}
              </li>
            );
          })}
        </ul>
        {repoError ? (
          <p
            role="alert"
            className="mt-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t("setter.repos.last")}
          </p>
        ) : null}
      </section>
      <section>
        <h3 className="mb-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-medium">
          {t("setter.useCases")}
        </h3>
        <ul className="flex flex-col gap-[var(--kern-space-2)]">
          {mainCases.map((useCase) => (
            <li key={`${useCase.title}-${useCase.description}`}>
              <p className="text-[length:var(--kern-font-size-sm)] font-medium">
                {useCase.title}
              </p>
              <p className="text-[length:var(--kern-font-size-sm)]">
                {useCase.description}
              </p>
            </li>
          ))}
        </ul>
      </section>
      {edgeCases.length > 0 ? (
        <section>
          <h3 className="mb-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-medium">
            {t("setter.useCases.edge")}
          </h3>
          <ul className="flex flex-col gap-[var(--kern-space-2)]">
            {edgeCases.map((useCase) => (
              <li key={`${useCase.title}-${useCase.description}`}>
                <p className="text-[length:var(--kern-font-size-sm)] font-medium">
                  {useCase.title}
                </p>
                <p className="text-[length:var(--kern-font-size-sm)]">
                  {useCase.description}
                </p>
              </li>
            ))}
          </ul>
        </section>
      ) : null}
      <section>
        <h3 className="mb-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-medium">
          {t("setter.criteria")}
        </h3>
        <ul className="flex flex-col gap-[var(--kern-space-2)]">
          {brief.acceptanceCriteria.map((criterion) => (
            <li
              key={criterion.id}
              className="text-[length:var(--kern-font-size-sm)]"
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
    </article>
  );
}
