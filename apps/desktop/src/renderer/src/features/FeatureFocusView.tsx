import { ChevronRight } from "lucide-react";
import { type ReactNode, useState } from "react";
import { Badge } from "ui";
import { useI18n } from "../i18n";
import { useProviders, useWorkspace } from "../kernd-data";
import { BriefView } from "./BriefView";
import { FeatureFollowPanel } from "./FeatureFollowPanel";
import { FeaturePlanQueueNote } from "./FeaturePlanQueueNote";
import { FeatureStartPanel } from "./FeatureStartPanel";
import {
  featureStatusKey,
  featureStatusTone,
  workflowExecutionStarted,
} from "./feature-status";
import { TaskChanges } from "./TaskChanges";
import { TaskSizePanel } from "./TaskSizePanel";
import { useFeatureActions } from "./use-feature-actions";
import { useFeatureSession } from "./use-feature-session";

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
      className="group flex flex-col gap-[var(--kern-space-4)]"
    >
      <summary className="kern-focus-ring flex cursor-pointer list-none items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] px-[var(--kern-space-4)] py-[var(--kern-space-3)] text-[length:var(--kern-font-size-md)] font-medium transition-colors hover:bg-[var(--kern-color-border)] [&::-webkit-details-marker]:hidden">
        <ChevronRight
          aria-hidden
          size={16}
          strokeWidth={1.75}
          className="shrink-0 text-[var(--kern-color-text-muted)] transition-transform group-open:rotate-90"
        />
        {t("feature.brief.title")}
      </summary>
      <div className="flex flex-col gap-[var(--kern-space-6)] px-[var(--kern-space-1)] pt-[var(--kern-space-2)]">
        {children}
      </div>
    </details>
  );
}

export function FeatureFocusView({
  featureId,
  renderLayout = (content) => content,
  onSplit,
}: {
  featureId: string;
  /** Asks the session for a backlog that replaces this task. */
  onSplit?: (() => Promise<void>) | undefined;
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
  const brief = session.brief;
  const approved = feature.briefApprovedVersion != null;
  const size = feature.size ?? null;
  const started = workflowExecutionStarted(feature);
  const compact = size?.effective === "small";
  // A task of a confirmed plan that has not started: Kern starts it by itself.
  const planQueue = started ? null : (feature.planQueue ?? null);
  const repositories = (workspace.data?.repositories ?? []).map((repo) => ({
    id: repo.id,
    name: repo.name,
  }));

  return renderLayout(
    <div
      data-testid="feature-focus"
      data-feature-id={feature.id}
      data-feature-status={feature.status}
      className={
        compact
          ? "mx-auto my-[var(--kern-space-2)] flex w-full max-w-3xl flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-4)] [overflow-wrap:anywhere]"
          : "mx-auto flex w-full max-w-4xl flex-col gap-[var(--kern-space-6)] p-[var(--kern-space-6)]"
      }
    >
      <header className="flex items-start justify-between gap-[var(--kern-space-4)]">
        <h2 className="min-w-0 break-words text-[length:var(--kern-font-size-xl)] font-semibold leading-snug tracking-tight">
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
      {size !== null && brief !== null && !started && !approved ? (
        <TaskSizePanel
          featureId={feature.id}
          size={size}
          briefVersion={brief.version}
          blocked={false}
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
      {brief !== null && !compact ? (
        <CollapsibleBrief key={feature.id} initiallyOpen={!started}>
          <BriefView brief={brief.brief} version={brief.version} />
        </CollapsibleBrief>
      ) : null}
    </div>,
    compact,
  );
}
