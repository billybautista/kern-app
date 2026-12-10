import { X } from "lucide-react";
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
import { AppearanceSettings } from "./AppearanceSettings";
import { CliInstallSection } from "./CliInstallSection";
import { DiagnosticsSection } from "./DiagnosticsSection";
import { QueueLimitsSection } from "./QueueLimitsSection";
import { RepoFormCard } from "./RepoFormCard";
import { RolesSettings } from "./RolesSettings";
import {
  diffRepositoryUpdate,
  draftFromConfig,
  type RepoFormDraft,
  validatePort,
} from "./repo-form";
import { SettingsNav } from "./SettingsNav";
import {
  SettingsError,
  SettingsGroup,
  SettingsHint,
  SettingsRow,
} from "./SettingsPrimitives";
import { findPage, type SettingsPageId } from "./settings-pages";
import { WorktreesSection } from "./WorktreesSection";

/** The silence warning comes at this point, so a limit has to be above it. */
const IDLE_WARNING_SECONDS = 120;

export interface WorkspaceSettingsViewProps {
  workspaceId: string;
  onOpenShortcuts: () => void;
  /** Leaves the settings. Without it the close button is not shown. */
  onClose?: (() => void) | undefined;
}

export function WorkspaceSettingsView({
  workspaceId,
  onOpenShortcuts,
  onClose,
}: WorkspaceSettingsViewProps) {
  const { t } = useI18n();
  const [pageId, setPageId] = useState<SettingsPageId>("general");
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

  function discardChanges(): void {
    if (workspace === null) {
      return;
    }
    setName(workspace.name);
    setIdleText(String(workspace.agentIdleTimeoutSeconds));
    setRepos(workspace.repositories.map(draftFromConfig));
    setErrorKey(null);
  }

  const dirty =
    workspace !== null &&
    (name !== workspace.name ||
      idleText !== String(workspace.agentIdleTimeoutSeconds) ||
      JSON.stringify(repos) !==
        JSON.stringify(workspace.repositories.map(draftFromConfig)));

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

  const page = findPage(pageId);
  const hasCli = window.kern?.cli !== undefined;

  return (
    <form
      onSubmit={(event) => {
        void handleSubmit(event);
      }}
      className="flex h-full min-h-0 w-full"
    >
      <SettingsNav current={pageId} onSelect={setPageId} hasCli={hasCli} />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <header className="flex h-12 shrink-0 items-center justify-between gap-[var(--kern-space-3)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-6)]">
          <nav
            aria-label={t("settings.breadcrumb")}
            className="flex min-w-0 items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
          >
            <span className="text-[var(--kern-color-text-muted)]">
              {t("settings.breadcrumb")}
            </span>
            <span aria-hidden className="text-[var(--kern-color-text-muted)]">
              /
            </span>
            <h2 className="truncate font-medium text-[var(--kern-color-text)]">
              {t(page.labelKey)}
            </h2>
            <span className="truncate text-[var(--kern-color-text-muted)]">
              · {workspace.name}
            </span>
          </nav>
          {onClose !== undefined ? (
            <button
              type="button"
              aria-label={t("settings.back")}
              title={t("settings.back")}
              onClick={onClose}
              className="kern-focus-ring cursor-pointer rounded-[var(--kern-radius-sm)] p-[var(--kern-space-1)] text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]"
            >
              <X size={16} strokeWidth={1.75} />
            </button>
          ) : null}
        </header>

        <div className="min-h-0 flex-1 overflow-y-auto">
          <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-6)] px-[var(--kern-space-6)] py-[var(--kern-space-6)]">
            {pageId === "general" ? (
              <>
                <SettingsGroup title={t("settings.general.workspaceTitle")}>
                  <SettingsRow
                    title={t("workspace.create.nameLabel")}
                    htmlFor="workspace-settings-name"
                    description={t("settings.general.nameHelp")}
                  >
                    <Input
                      id="workspace-settings-name"
                      className="w-72"
                      value={name}
                      onChange={(event) => setName(event.target.value)}
                    />
                  </SettingsRow>
                </SettingsGroup>
                <SettingsGroup title={t("settings.general.agentsTitle")}>
                  <SettingsRow
                    title={t("workspace.settings.idleTimeoutLabel")}
                    htmlFor="workspace-settings-idle-timeout"
                    description={t("workspace.settings.idleTimeoutHelp")}
                  >
                    <Input
                      id="workspace-settings-idle-timeout"
                      inputMode="numeric"
                      className="w-28 font-[family-name:var(--kern-font-mono)]"
                      value={idleText}
                      onChange={(event) => setIdleText(event.target.value)}
                    />
                  </SettingsRow>
                </SettingsGroup>
              </>
            ) : null}
            {pageId === "repositories" ? (
              repos.length === 0 ? (
                <SettingsGroup>
                  <SettingsHint>
                    {t("settings.repositories.empty")}
                  </SettingsHint>
                </SettingsGroup>
              ) : (
                <>
                  <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                    {t("settings.repositories.intro")}
                  </p>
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
                </>
              )
            ) : null}
            {pageId === "roles" ? (
              <RolesSettings workspaceId={workspace.id} />
            ) : null}
            {pageId === "appearance" ? (
              <AppearanceSettings onOpenShortcuts={onOpenShortcuts} />
            ) : null}
            {pageId === "execution" ? <QueueLimitsSection /> : null}
            {pageId === "storage" ? (
              <WorktreesSection workspaceId={workspace.id} />
            ) : null}
            {pageId === "system" ? (
              <>
                <DiagnosticsSection />
                <CliInstallSection />
              </>
            ) : null}
          </div>
        </div>

        {dirty || errorKey !== null ? (
          <div className="flex shrink-0 flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)] px-[var(--kern-space-6)] py-[var(--kern-space-3)]">
            {errorKey !== null ? (
              <SettingsError>{t(errorKey)}</SettingsError>
            ) : null}
            <div className="flex items-center justify-between gap-[var(--kern-space-3)]">
              <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                {t("settings.saveBar.unsaved")}
              </span>
              <div className="flex items-center gap-[var(--kern-space-2)]">
                <Button
                  type="button"
                  variant="secondary"
                  disabled={saving}
                  onClick={discardChanges}
                >
                  {t("settings.saveBar.discard")}
                </Button>
                <Button type="submit" variant="primary" disabled={saving}>
                  {saving
                    ? t("workspace.settings.saving")
                    : t("workspace.settings.save")}
                </Button>
              </div>
            </div>
          </div>
        ) : null}
      </div>
    </form>
  );
}
