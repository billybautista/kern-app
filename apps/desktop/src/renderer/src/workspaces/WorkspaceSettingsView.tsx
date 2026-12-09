import type { RepositoryUpdate, WorkspaceUpdateParams } from "protocol-ts";
import { type FormEvent, useEffect, useState } from "react";
import { Button, Input, useToast } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  mapKerndErrorToI18nKey,
  notifyWorkspacesChanged,
  useWorkspace,
} from "../kernd-data";
import { CliInstallSection } from "./CliInstallSection";
import { DiagnosticsSection } from "./DiagnosticsSection";
import { QueueLimitsSection } from "./QueueLimitsSection";
import { RepoFormCard } from "./RepoFormCard";
import {
  diffRepositoryUpdate,
  draftFromConfig,
  type RepoFormDraft,
  validatePort,
} from "./repo-form";
import { WorkspacePreferences } from "./WorkspacePreferences";
import { WorktreesSection } from "./WorktreesSection";

/** The silence warning comes at this point, so a limit has to be above it. */
const IDLE_WARNING_SECONDS = 120;

export interface WorkspaceSettingsViewProps {
  workspaceId: string;
  onOpenShortcuts: () => void;
}

export function WorkspaceSettingsView({
  workspaceId,
  onOpenShortcuts,
}: WorkspaceSettingsViewProps) {
  const { t } = useI18n();
  const toast = useToast();
  const {
    data: workspace,
    loading,
    error: loadError,
  } = useWorkspace(workspaceId);

  const [name, setName] = useState("");
  const [repos, setRepos] = useState<RepoFormDraft[]>([]);
  const [idleText, setIdleText] = useState("");
  const [saving, setSaving] = useState(false);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);

  useEffect(() => {
    if (workspace !== null) {
      setName(workspace.name);
      setIdleText(String(workspace.agentIdleTimeoutSeconds));
      setRepos(workspace.repositories.map(draftFromConfig));
      setErrorKey(null);
    }
  }, [workspace]);

  async function handleSubmit(
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> {
    event.preventDefault();
    if (workspace === null) {
      return;
    }

    const trimmedName = name.trim();
    if (trimmedName.length === 0) {
      setErrorKey("workspace.create.nameRequired");
      return;
    }

    const idleSeconds = Number(idleText);
    if (!Number.isInteger(idleSeconds) || idleSeconds <= IDLE_WARNING_SECONDS) {
      setErrorKey("workspace.settings.idleTimeoutInvalid");
      return;
    }

    const repoUpdates: RepositoryUpdate[] = [];
    for (let index = 0; index < repos.length; index += 1) {
      const draft = repos[index];
      const original = workspace.repositories[index];
      if (draft === undefined || original === undefined) {
        continue;
      }
      const portCheck = validatePort(draft.portText);
      if (!portCheck.valid) {
        setErrorKey("workspace.repo.portInvalid");
        return;
      }
      const patch = diffRepositoryUpdate(original, draft, portCheck.value);
      if (patch !== null) {
        repoUpdates.push(patch);
      }
    }

    const nameChanged = trimmedName !== workspace.name;
    const idleChanged = idleSeconds !== workspace.agentIdleTimeoutSeconds;
    if (!nameChanged && !idleChanged && repoUpdates.length === 0) {
      toast.show({
        title: t("workspace.settings.noChanges"),
        tone: "info",
      });
      return;
    }

    const params: WorkspaceUpdateParams = {
      id: workspace.id,
      ...(nameChanged ? { name: trimmedName } : {}),
      ...(idleChanged ? { agentIdleTimeoutSeconds: idleSeconds } : {}),
      ...(repoUpdates.length > 0 ? { repositories: repoUpdates } : {}),
    };

    setSaving(true);
    setErrorKey(null);
    try {
      await getKerndClient().request("workspace.update", params);
      notifyWorkspacesChanged();
      toast.show({
        title: t("workspace.settings.toastSaved"),
        tone: "success",
      });
    } catch (err: unknown) {
      setErrorKey(mapKerndErrorToI18nKey(err));
    } finally {
      setSaving(false);
    }
  }

  if (loading && workspace === null) {
    return (
      <div className="p-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("workspace.settings.loading")}
      </div>
    );
  }

  if (loadError !== null && workspace === null) {
    return (
      <div className="p-[var(--kern-space-6)]">
        <div
          role="alert"
          className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-danger)] bg-[color-mix(in_srgb,var(--kern-color-danger)_12%,transparent)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(loadError)}
        </div>
      </div>
    );
  }

  if (workspace === null) {
    return null;
  }

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-7)] px-[var(--kern-space-6)] py-[var(--kern-space-7)]">
      <header className="flex flex-col gap-[var(--kern-space-1)]">
        <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium text-[var(--kern-color-text)]">
          {t("workspace.settings.title")}
        </h2>
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("workspace.settings.subtitle")}
        </p>
      </header>

      {errorKey !== null ? (
        <div
          role="alert"
          className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-danger)] bg-[color-mix(in_srgb,var(--kern-color-danger)_12%,transparent)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(errorKey)}
        </div>
      ) : null}

      <form
        onSubmit={(event) => {
          void handleSubmit(event);
        }}
        className="flex flex-col gap-[var(--kern-space-5)]"
      >
        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <label
            htmlFor="workspace-settings-name"
            className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]"
          >
            {t("workspace.create.nameLabel")}
          </label>
          <Input
            id="workspace-settings-name"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </div>

        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <label
            htmlFor="workspace-settings-idle-timeout"
            className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]"
          >
            {t("workspace.settings.idleTimeoutLabel")}
          </label>
          <Input
            id="workspace-settings-idle-timeout"
            inputMode="numeric"
            aria-describedby="workspace-settings-idle-timeout-help"
            value={idleText}
            onChange={(event) => setIdleText(event.target.value)}
          />
          <p
            id="workspace-settings-idle-timeout-help"
            className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
          >
            {t("workspace.settings.idleTimeoutHelp")}
          </p>
        </div>

        <div className="flex flex-col gap-[var(--kern-space-4)]">
          {repos.map((draft, index) => (
            <RepoFormCard
              key={draft.id ?? `${draft.path}-${draft.name}`}
              draft={draft}
              index={index}
              onChange={(next) => {
                setRepos((prev) =>
                  prev.map((item, itemIndex) =>
                    itemIndex === index ? next : item,
                  ),
                );
              }}
            />
          ))}
        </div>

        <div className="flex justify-end">
          <Button type="submit" variant="primary" disabled={saving}>
            {saving
              ? t("workspace.settings.saving")
              : t("workspace.settings.save")}
          </Button>
        </div>
      </form>
      <WorkspacePreferences
        workspaceId={workspace.id}
        onOpenShortcuts={onOpenShortcuts}
      />
      <WorktreesSection workspaceId={workspace.id} />
      <QueueLimitsSection />
      <DiagnosticsSection />
      <CliInstallSection />
    </div>
  );
}
