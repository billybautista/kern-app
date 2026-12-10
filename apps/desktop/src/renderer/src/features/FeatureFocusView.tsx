import { type ReactNode, useState } from "react";
import { Badge } from "ui";
import { useI18n } from "../i18n";
import { useProviders, useWorkspace } from "../kernd-data";
import { FeatureFollowPanel } from "./FeatureFollowPanel";
import { FeaturePlanQueueNote } from "./FeaturePlanQueueNote";
import { FeatureStartPanel } from "./FeatureStartPanel";
import { featureStatusKey, featureStatusTone } from "./feature-status";
import { SetterReview } from "./SetterReview";
import { TaskChanges } from "./TaskChanges";
import { TaskSizePanel } from "./TaskSizePanel";
import { useFeatureActions } from "./use-feature-actions";
import { useFeatureSession } from "./use-feature-session";
import { workflowExecutionStarted } from "./WorkflowEditor";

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
        {t("feature.brief.title")}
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
  renderLayout = (content) => content,
  onSplit,
}: {
  featureId: string;
  /** Asks the session for a backlog that replaces this task. */
  onSplit?: (() => Promise<void>) | undefined;
  /** The task can only choose among these. `null` until the project is known. */
  projectRepoIds?: readonly string[] | null;
  renderLayout?: (content: ReactNode, compact: boolean) => ReactNode;
  inSessionPanel?: boolean;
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

  if (session.feature === null || session.missing) {
    const error = session.loading ? null : session.errorKey;
    return renderLayout(
      <p
        role={error !== null && !session.missing ? "alert" : undefined}
        className="p-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
      >
        {t(
          session.missing
            ? "feature.focus.missing"
            : (error ?? "feature.focus.loading"),
        )}
      </p>,
      false,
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
  const compact = size?.effective === "small";
  // A task of a confirmed plan that has not started: Kern starts it by itself.
  const planQueue = started ? null : (feature.planQueue ?? null);
  const showBrief = !compact || (!started && waitingOnBrief);
  const repositories = (workspace.data?.repositories ?? []).map((repo) => ({
    id: repo.id,
    name: repo.name,
  }));
  const projectRepositories = repositories.filter(
    (repo) => projectRepoIds?.includes(repo.id) ?? true,
  );

  return renderLayout(
    <div
      data-testid="feature-focus"
      data-feature-id={feature.id}
      data-feature-status={feature.status}
      className={
        compact
          ? "mx-auto my-[var(--kern-space-2)] flex w-full max-w-3xl flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-4)] [overflow-wrap:anywhere]"
          : "mx-auto flex w-full max-w-4xl flex-col gap-[var(--kern-space-5)] p-[var(--kern-space-5)]"
      }
    >
      <header className="flex items-start justify-between gap-[var(--kern-space-4)]">
        <h2 className="min-w-0 break-words text-[length:var(--kern-font-size-lg)] font-medium">
          {feature.title}
        </h2>
        {started ? null : planQueue !== null ? (
          <Badge tone="neutral">{t("board.column.todo")}</Badge>
        ) : (
          <Badge tone={featureStatusTone(feature.status)}>
            {t(featureStatusKey(feature.status))}
          </Badge>
        )}
      </header>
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
      {started ? (
        <FeatureFollowPanel
          feature={feature}
          syncedAt={session.syncedAt}
          compact={compact}
          live={session.live}
          tasks={session.tasks}
          actions={actions}
          providers={providers.data ?? []}
          repoNames={Object.fromEntries(
            repositories.map((repo) => [repo.id, repo.name]),
          )}
        />
      ) : null}
      {started ? (
        <TaskChanges
          workspaceId={feature.workspaceId}
          featureId={feature.id}
          live={feature.status === "running"}
        />
      ) : null}
      {planQueue !== null ? <FeaturePlanQueueNote reason={planQueue} /> : null}
      {approved && size === null && !started && planQueue === null ? (
        <FeatureStartPanel
          featureId={feature.id}
          onFeature={session.replaceFeature}
        />
      ) : null}
      {showBrief ? (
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
        </CollapsibleBrief>
      ) : null}
    </div>,
    compact,
  );
}
