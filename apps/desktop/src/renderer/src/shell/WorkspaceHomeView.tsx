import type { HumanTaskItem, WorkspaceSummary } from "protocol-ts";
import { Button } from "ui";
import { FeatureListSection } from "../features/FeatureListSection";
import { useI18n } from "../i18n";

export interface WorkspaceHomeViewProps {
  workspace: WorkspaceSummary | null;
  onOpenSettings: () => void;
  onCreateWorkspace: () => void;
  inboxTasks: readonly HumanTaskItem[];
  onOpenFeature: (featureId: string) => void;
}

export function WorkspaceHomeView({
  workspace,
  onOpenSettings,
  onCreateWorkspace,
  inboxTasks,
  onOpenFeature,
}: WorkspaceHomeViewProps) {
  const { t } = useI18n();

  if (workspace === null) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-[var(--kern-space-4)] p-[var(--kern-space-6)] text-center">
        <p className="text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)]">
          {t("shell.workspaceHome.noWorkspace")}
        </p>
        <Button variant="primary" onClick={onCreateWorkspace}>
          {t("onboarding.actions.createWorkspace")}
        </Button>
      </div>
    );
  }

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-7)] px-[var(--kern-space-6)] py-[var(--kern-space-7)]">
      <header className="flex items-start justify-between gap-[var(--kern-space-4)]">
        <div className="flex min-w-0 flex-col gap-[var(--kern-space-1)]">
          <h2
            data-testid="workspace-home-heading"
            className="truncate text-[length:var(--kern-font-size-2xl)] font-medium text-[var(--kern-color-text)]"
          >
            {workspace.name}
          </h2>
          <p className="truncate text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("shell.workspaceHome.reposCount", {
              count: workspace.repositoryCount,
            })}
            {workspace.rootPath != null ? ` · ${workspace.rootPath}` : null}
          </p>
        </div>
        <Button size="sm" variant="secondary" onClick={onOpenSettings}>
          {t("shell.workspaceHome.openSettings")}
        </Button>
      </header>
      <FeatureListSection
        workspaceId={workspace.id}
        inboxTasks={inboxTasks}
        onOpenFeature={onOpenFeature}
      />
    </div>
  );
}
