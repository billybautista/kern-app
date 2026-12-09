import { type ReactNode, useState } from "react";
import { Badge } from "ui";
import { useI18n } from "../i18n";
import { useProviders, useWorkspace } from "../kernd-data";
import { FeatureFollowPanel } from "./FeatureFollowPanel";
import { featureStatusKey, featureStatusTone } from "./feature-status";
import { SetterReview } from "./SetterReview";
import { TaskSizePanel } from "./TaskSizePanel";
import { useFeatureActions } from "./use-feature-actions";
import { useFeatureSession } from "./use-feature-session";
import { WorkflowEditor, workflowExecutionStarted } from "./WorkflowEditor";

/** The brief stays one click away once the workflow runs, but out of the way. */
function CollapsibleBrief({
  initiallyOpen,
  children,
}: {
  initiallyOpen: boolean;
  children: ReactNode;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(initiallyOpen);
  return (
    <details
      data-testid="feature-brief-section"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
      className={`flex flex-col gap-[var(--kern-space-4)] ${
        initiallyOpen
          ? ""
          : "border-t border-[var(--kern-color-border)] pt-[var(--kern-space-4)]"
      }`}
    >
      <summary className="kern-focus-ring cursor-pointer text-[length:var(--kern-font-size-md)] font-medium">
        {t("feature.brief.summary")}
      </summary>
      <div className="mt-[var(--kern-space-4)] flex flex-col gap-[var(--kern-space-6)]">
        {children}
      </div>
    </details>
  );
}

export function FeatureFocusView({
  featureId,
  projectRepoIds = null,
  conversation = null,
  onSplit,
  splitProposal = null,
}: {
  featureId: string;
  /** Asks the session for a backlog that replaces this task. */
  onSplit?: (() => Promise<void>) | undefined;
  /** The tasks proposed to replace this one, for a session that only shows it. */
  splitProposal?: ReactNode;
  /** The task can only choose among these. `null` until the project is known. */
  projectRepoIds?: readonly string[] | null;
  /** The conversation the task came from. */
  conversation?: ReactNode;
}) {
  const { t } = useI18n();
  const session = useFeatureSession(featureId);
  const actions = useFeatureActions({
    featureId,
    onFeature: session.replaceFeature,
    onTaskResult: session.applyTaskResult,
    onTaskModel: session.applyTaskModel,
  });
  const providers = useProviders();
  const workspace = useWorkspace(session.feature?.workspaceId ?? null);

  if (session.missing) {
    return (
      <p className="p-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)]">
        {t("feature.focus.missing")}
      </p>
    );
  }
  if (session.feature === null) {
    if (!session.loading && session.errorKey !== null) {
      return (
        <p
          role="alert"
          className="p-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(session.errorKey)}
        </p>
      );
    }
    return (
      <p className="p-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("feature.focus.loading")}
      </p>
    );
  }

  const feature = session.feature;
  const latest = session.versions.at(-1) ?? null;
  const approved = feature.briefApprovedVersion != null;
  const size = feature.size ?? null;
  // Before the brief is approved the Setter still owns the screen, except while a
  // sized task is planning: its brief is approved with the plan.
  const started =
    (approved || size !== null) && workflowExecutionStarted(feature);
  const waitingOnBrief =
    session.reviewPending ||
    session.mismatch !== null ||
    (latest?.brief.questions.length ?? 0) > 0;
  const repositories = (workspace.data?.repositories ?? []).map((repo) => ({
    id: repo.id,
    name: repo.name,
  }));
  const projectRepositories = repositories.filter(
    (repo) => projectRepoIds?.includes(repo.id) ?? true,
  );

  return (
    <div
      data-testid="feature-focus"
      data-feature-id={feature.id}
      data-feature-status={feature.status}
      className="mx-auto flex w-full max-w-4xl flex-col gap-[var(--kern-space-6)] px-[var(--kern-space-6)] py-[var(--kern-space-7)]"
    >
      <header className="flex items-start justify-between gap-[var(--kern-space-4)]">
        <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium">
          {feature.title}
        </h2>
        {started ? null : (
          <Badge tone={featureStatusTone(feature.status)}>
            {t(featureStatusKey(feature.status))}
          </Badge>
        )}
      </header>
      {conversation}
      {size !== null && latest !== null && !started && !approved ? (
        <TaskSizePanel
          featureId={feature.id}
          size={size}
          briefVersion={latest.version}
          blocked={waitingOnBrief}
          onFeature={session.replaceFeature}
          onSplit={onSplit}
        />
      ) : null}
      {size?.splitRequested === true && !started ? splitProposal : null}
      {started ? (
        <FeatureFollowPanel
          feature={feature}
          syncedAt={session.syncedAt}
          live={session.live}
          tasks={session.tasks}
          actions={actions}
          providers={providers.data ?? []}
          repoNames={Object.fromEntries(
            repositories.map((repo) => [repo.id, repo.name]),
          )}
        />
      ) : null}
      <CollapsibleBrief key={feature.id} initiallyOpen={!started}>
        <SetterReview
          approved={approved}
          planning={started && !approved}
          sized={size !== null}
          workspaceRepoNames={projectRepositories.map((repo) => repo.name)}
          versions={session.versions}
          tasks={session.tasks}
          streamText={session.streamText}
          reviewPending={session.reviewPending}
          pendingRepoNames={session.pendingRepoNames}
          mismatch={session.mismatch}
          viewVersion={session.viewVersion}
          approving={session.approving}
          answering={session.answering}
          errorKey={session.errorKey}
          onViewVersion={session.setViewVersion}
          onAcknowledgeMismatch={session.acknowledgeMismatch}
          onToggleRepo={session.sendRepoSelection}
          onAdjust={session.sendAdjustment}
          onAnswers={session.sendAnswers}
          onApprove={session.approve}
        />
        {approved ? (
          <WorkflowEditor
            key={feature.id}
            feature={feature}
            briefRepos={
              latest?.brief.affectedRepos.map((repo) => repo.repo) ?? []
            }
            repositories={projectRepositories}
            suggestedTemplate={latest?.brief.suggestedTemplate ?? null}
            providers={providers.data ?? []}
            onFeature={session.replaceFeature}
          />
        ) : null}
      </CollapsibleBrief>
    </div>
  );
}
