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
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-4)] p-[var(--kern-space-6)]">
      <h2 className="text-[length:var(--kern-font-size-xl)] font-semibold text-[var(--kern-color-text)]">
        {t("shell.workspaceHome.heading", { name: workspace.name })}
      </h2>
      <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("shell.workspaceHome.reposCount", {
          count: workspace.repositoryCount,
        })}
      </p>
      {workspace.rootPath !== undefined && workspace.rootPath !== null ? (
        <p className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {workspace.rootPath}
        </p>
      ) : null}
      <div>
        <Button variant="secondary" onClick={onOpenSettings}>
          {t("shell.workspaceHome.openSettings")}
        </Button>
      </div>
      <FeatureListSection
        workspaceId={workspace.id}
        inboxTasks={inboxTasks}
        onOpenFeature={onOpenFeature}
      />
    </div>
  );
}
