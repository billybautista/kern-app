import type { FeatureStatus } from "protocol-ts";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { useProviders, useWorkspace } from "../kernd-data";
import { SetterReview } from "./SetterReview";
import { useFeatureSession } from "./use-feature-session";
import { WorkflowEditor } from "./WorkflowEditor";

function statusKey(status: FeatureStatus): I18nKey {
  switch (status) {
    case "running":
      return "feature.status.running";
    case "waiting_for_user":
      return "feature.status.waiting";
    case "paused":
      return "feature.status.paused";
    case "blocked":
      return "feature.status.blocked";
    case "interrupted":
      return "feature.status.interrupted";
    case "completed":
      return "feature.status.completed";
    case "failed":
      return "feature.status.failed";
    case "cancelled":
      return "feature.status.cancelled";
  }
}

export function FeatureFocusView({ featureId }: { featureId: string }) {
  const { t } = useI18n();
  const session = useFeatureSession(featureId);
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
  const repositories = (workspace.data?.repositories ?? []).map((repo) => ({
    id: repo.id,
    name: repo.name,
  }));

  return (
    <div
      data-testid="feature-focus"
      data-feature-id={feature.id}
      data-feature-status={feature.status}
      className="flex flex-col gap-[var(--kern-space-6)] p-[var(--kern-space-6)]"
    >
      <SetterReview
        featureTitle={feature.title}
        readableId={feature.readableId}
        statusLabel={t(statusKey(feature.status))}
        approved={approved}
        workspaceRepoNames={repositories.map((repo) => repo.name)}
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
          repositories={repositories}
          suggestedTemplate={latest?.brief.suggestedTemplate ?? null}
          providers={providers.data ?? []}
          onFeature={session.replaceFeature}
        />
      ) : null}
    </div>
  );
}
