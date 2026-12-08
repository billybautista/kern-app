import type { RepositoryInput } from "protocol-ts";
import { type FormEvent, useRef, useState } from "react";
import { Button, Input, useToast } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, notifyWorkspacesChanged } from "../kernd-data";
import { setActiveWorkspaceId } from "../state/active-workspace-store";
import { setOnboardingCompleted } from "../state/onboarding-store";
import { createFolderPicker } from "./folder-picker";
import { RepoFormCard } from "./RepoFormCard";
import {
  defaultWorkspaceNameFromPath,
  draftFromDetected,
  draftToRepositoryInput,
  type RepoFormDraft,
  validatePort,
} from "./repo-form";
import { SimulatedFolderPickerDialog } from "./SimulatedFolderPickerDialog";

export interface CreateWorkspaceViewProps {
  onCreated: (workspaceId: string) => void;
}

export function CreateWorkspaceView({ onCreated }: CreateWorkspaceViewProps) {
  const { t } = useI18n();
  const toast = useToast();

  const [rootPath, setRootPath] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [repos, setRepos] = useState<RepoFormDraft[]>([]);
  const [detecting, setDetecting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);
  const [simulatedOpen, setSimulatedOpen] = useState(false);

  const pendingPickerResolveRef = useRef<
    ((path: string | null) => void) | null
  >(null);

  function openSimulatedPicker(): Promise<string | null> {
    return new Promise<string | null>((resolve) => {
      pendingPickerResolveRef.current = resolve;
      setSimulatedOpen(true);
    });
  }

  function handleSimulatedResolve(chosen: string | null): void {
    setSimulatedOpen(false);
    const resolve = pendingPickerResolveRef.current;
    pendingPickerResolveRef.current = null;
    resolve?.(chosen);
  }

  async function handlePickFolder(): Promise<void> {
    setErrorKey(null);
    const picker = createFolderPicker(openSimulatedPicker);
    const chosen = await picker.pick();
    if (chosen === null) {
      return;
    }

    setDetecting(true);
    try {
      const result = await getKerndClient().request("workspace.detect", {
        rootPath: chosen,
      });
      setRootPath(result.rootPath);
      setName(defaultWorkspaceNameFromPath(result.rootPath));
      setRepos(result.repositories.map(draftFromDetected));
      setErrorKey(null);
    } catch (err: unknown) {
      setRootPath(null);
      setRepos([]);
      setErrorKey(mapKerndErrorToI18nKey(err));
    } finally {
      setDetecting(false);
    }
  }

  async function handleSubmit(
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> {
    event.preventDefault();
    if (rootPath === null) {
      return;
    }

    const trimmedName = name.trim();
    if (trimmedName.length === 0) {
      setErrorKey("workspace.create.nameRequired");
      return;
    }

    const repositoryInputs: RepositoryInput[] = [];
    for (const draft of repos) {
      const portCheck = validatePort(draft.portText);
      if (!portCheck.valid) {
        setErrorKey("workspace.repo.portInvalid");
        return;
      }
      repositoryInputs.push(draftToRepositoryInput(draft, portCheck.value));
    }

    setSaving(true);
    setErrorKey(null);
    try {
      const created = await getKerndClient().request("workspace.create", {
        name: trimmedName,
        rootPath,
        repositories: repositoryInputs,
      });
      setActiveWorkspaceId(created.id);
      setOnboardingCompleted(true);
      notifyWorkspacesChanged();
      toast.show({
        title: t("workspace.create.toastSaved", { name: created.name }),
        tone: "success",
      });
      onCreated(created.id);
    } catch (err: unknown) {
      setErrorKey(mapKerndErrorToI18nKey(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-5)] px-[var(--kern-space-6)] py-[var(--kern-space-7)]">
      <header className="flex flex-col gap-[var(--kern-space-1)]">
        <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium text-[var(--kern-color-text)]">
          {t("workspace.create.title")}
        </h2>
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("workspace.create.subtitle")}
        </p>
      </header>

      <div className="flex flex-wrap items-center gap-[var(--kern-space-3)]">
        <Button
          variant="secondary"
          disabled={detecting || saving}
          onClick={() => {
            void handlePickFolder();
          }}
        >
          {rootPath === null
            ? t("workspace.create.pickFolder")
            : t("workspace.create.changeFolder")}
        </Button>

        {detecting ? (
          <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("workspace.create.detecting")}
          </span>
        ) : rootPath !== null ? (
          <span className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
            {t("workspace.create.selectedPath", { path: rootPath })}
          </span>
        ) : null}
      </div>

      {errorKey !== null ? (
        <div
          role="alert"
          className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-danger)] bg-[color-mix(in_srgb,var(--kern-color-danger)_12%,transparent)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(errorKey)}
        </div>
      ) : null}

      {rootPath !== null ? (
        <form
          onSubmit={(event) => {
            void handleSubmit(event);
          }}
          className="flex flex-col gap-[var(--kern-space-5)]"
        >
          <div className="flex flex-col gap-[var(--kern-space-1)]">
            <label
              htmlFor="workspace-create-name"
              className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]"
            >
              {t("workspace.create.nameLabel")}
            </label>
            <Input
              id="workspace-create-name"
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </div>

          {repos.length === 0 ? (
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("workspace.create.noRepos")}
            </p>
          ) : (
            <div className="flex flex-col gap-[var(--kern-space-4)]">
              {repos.map((draft, index) => (
                <RepoFormCard
                  key={`${draft.path}-${draft.name}`}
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
          )}

          <div className="flex justify-end">
            <Button type="submit" variant="primary" disabled={saving}>
              {saving
                ? t("workspace.create.saving")
                : t("workspace.create.save")}
            </Button>
          </div>
        </form>
      ) : null}

      <SimulatedFolderPickerDialog
        open={simulatedOpen}
        onResolve={handleSimulatedResolve}
      />
    </div>
  );
}
