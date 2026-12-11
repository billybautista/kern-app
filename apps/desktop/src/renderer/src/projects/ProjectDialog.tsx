import { FolderPlus } from "lucide-react";
import type { ProjectInfo } from "protocol-ts";
import { useEffect, useRef, useState } from "react";
import { Button, Dialog, Input, Textarea } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  mapKerndErrorToI18nKey,
  notifyChatsChanged,
  notifyWorkspacesChanged,
  useWorkspace,
} from "../kernd-data";
import { folderName } from "../workspaces/folder-picker";
import { useFolderPicker } from "../workspaces/use-folder-picker";
import { CloneRepoSection } from "./CloneRepoSection";
import { type ProjectStart, ProjectStartChooser } from "./ProjectStartChooser";

/** A repository of a folder the user just picked. `kernd` adds it on save. */
interface NewRepo {
  path: string;
  name: string;
  chosen: boolean;
}

function ProjectForm({
  workspaceId,
  project,
  start,
  onSaved,
}: {
  workspaceId: string;
  project: ProjectInfo | null;
  start: ProjectStart;
  onSaved: (project: ProjectInfo) => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(project?.name ?? "");
  const [goal, setGoal] = useState(project?.goal ?? "");
  const workspace = useWorkspace(workspaceId);
  const repositories = workspace.data?.repositories ?? [];
  const [repoIds, setRepoIds] = useState<readonly string[]>(
    project?.repoIds ?? [],
  );
  const [newRepos, setNewRepos] = useState<readonly NewRepo[]>([]);
  const folderPicker = useFolderPicker();
  const [detecting, setDetecting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);
  // If adding a folder fails, trying again must not create a second project.
  const savedRef = useRef<ProjectInfo | null>(project);

  async function addFolder(): Promise<void> {
    setError(null);
    const folder = await folderPicker.pickFolder();
    if (folder === null) {
      return;
    }
    setDetecting(true);
    try {
      const found = (
        await getKerndClient().request("workspace.detect", { rootPath: folder })
      ).repositories;
      if (found.length === 0) {
        setError("project.form.folderWithoutRepos");
        return;
      }
      const known = repositories.filter((repo) =>
        found.some((item) => item.path === repo.path),
      );
      setRepoIds([...new Set([...repoIds, ...known.map((repo) => repo.id)])]);
      setName((current) =>
        current.trim().length === 0 ? folderName(folder) : current,
      );
      setNewRepos((current) => [
        ...current,
        ...found
          .filter(
            (item) =>
              !known.some((repo) => repo.path === item.path) &&
              !current.some((repo) => repo.path === item.path),
          )
          .map((item) => ({ path: item.path, name: item.name, chosen: true })),
      ]);
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    } finally {
      setDetecting(false);
    }
  }

  // "Open a local folder" goes straight to the picker, once.
  const pickedOnStart = useRef(false);
  useEffect(() => {
    if (start === "folder" && !pickedOnStart.current) {
      pickedOnStart.current = true;
      void addFolder();
    }
  });

  async function save(): Promise<void> {
    const values = {
      name: name.trim(),
      goal: goal.trim(),
      repoIds: [...repoIds],
    };
    if (values.name.length === 0 || saving || workspace.data === null) {
      return;
    }
    setSaving(true);
    setError(null);
    const added: string[] = [];
    try {
      const client = getKerndClient();
      const saved =
        savedRef.current === null
          ? await client.request("project.create", { workspaceId, ...values })
          : await client.request("project.update", {
              projectId: savedRef.current.id,
              ...values,
            });
      savedRef.current = saved;
      for (const repo of newRepos.filter((item) => item.chosen)) {
        const created = await client.request("repo.add", {
          workspaceId,
          projectId: saved.id,
          path: repo.path,
        });
        added.push(created.id);
        setNewRepos((current) =>
          current.filter((item) => item.path !== repo.path),
        );
        setRepoIds([...values.repoIds, ...added]);
      }
      onSaved({ ...saved, repoIds: [...saved.repoIds, ...added] });
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    } finally {
      if (added.length > 0) {
        notifyWorkspacesChanged();
      }
      notifyChatsChanged();
      setSaving(false);
    }
  }

  const options = [
    ...repositories.map((repo) => ({
      key: repo.id,
      name: repo.name,
      path: repo.path,
      chosen: repoIds.includes(repo.id),
      toggle: () =>
        setRepoIds(
          repoIds.includes(repo.id)
            ? repoIds.filter((id) => id !== repo.id)
            : [...repoIds, repo.id],
        ),
    })),
    ...newRepos.map((repo) => ({
      key: repo.path,
      name: repo.name,
      path: repo.path,
      chosen: repo.chosen,
      toggle: () =>
        setNewRepos((current) =>
          current.map((item) =>
            item.path === repo.path ? { ...item, chosen: !item.chosen } : item,
          ),
        ),
    })),
  ];

  return (
    <>
      <form
        className="mt-[var(--kern-space-4)] flex flex-col gap-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)]"
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <label htmlFor="project-name">{t("project.form.name")}</label>
          <Input
            id="project-name"
            autoFocus
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
        <fieldset className="flex min-w-0 flex-col gap-[var(--kern-space-1)]">
          <legend className="mb-[var(--kern-space-1)]">
            {t("project.form.repos")}
          </legend>
          <div className="flex flex-col rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)]">
            {options.length > 0 ? (
              <ul className="flex max-h-56 flex-col divide-y divide-[var(--kern-color-border)] overflow-y-auto border-b border-[var(--kern-color-border)]">
                {options.map((option) => (
                  <li key={option.key}>
                    <label
                      data-testid="project-repo"
                      className="flex cursor-pointer items-center gap-[var(--kern-space-3)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] hover:bg-[var(--kern-color-surface)]"
                    >
                      <input
                        type="checkbox"
                        aria-label={option.name}
                        className="kern-focus-ring shrink-0 accent-[var(--kern-color-accent)]"
                        checked={option.chosen}
                        onChange={option.toggle}
                      />
                      <span className="shrink-0">{option.name}</span>
                      <span
                        title={option.path}
                        className="min-w-0 flex-1 truncate text-right text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
                      >
                        {option.path}
                      </span>
                    </label>
                  </li>
                ))}
              </ul>
            ) : null}
            <div
              // Add a folder or clone one: two buttons in a row; the clone
              // form takes the whole width when it opens.
              className={`flex flex-wrap items-center justify-center gap-[var(--kern-space-2)] px-[var(--kern-space-3)] ${
                options.length > 0
                  ? "py-[var(--kern-space-2)]"
                  : "py-[var(--kern-space-5)]"
              }`}
            >
              {options.length === 0 && workspace.data !== null ? (
                <p className="w-full text-center text-[var(--kern-color-text-muted)]">
                  {t("project.form.noRepos")}
                </p>
              ) : null}
              <Button
                size="sm"
                variant="secondary"
                data-testid="project-add-folder"
                disabled={detecting || saving}
                onClick={() => void addFolder()}
              >
                <FolderPlus aria-hidden size={14} strokeWidth={1.75} />
                {detecting
                  ? t("workspace.create.detecting")
                  : t("project.form.addFolder")}
              </Button>
              <CloneRepoSection
                workspaceId={workspaceId}
                defaultOpen={start === "clone"}
                pickFolder={folderPicker.pickFolder}
                onCloned={(repo) => {
                  setRepoIds((current) => [...new Set([...current, repo.id])]);
                  setName((current) =>
                    current.trim().length === 0 ? repo.name : current,
                  );
                }}
              />
            </div>
          </div>
        </fieldset>
        {/* Optional, so it waits folded unless the project already has one. */}
        <details
          data-testid="project-goal-section"
          open={(project?.goal ?? "") !== ""}
          className="group/goal"
        >
          <summary className="kern-focus-ring w-fit cursor-pointer list-none rounded-[var(--kern-radius-sm)] text-[var(--kern-color-text-muted)] hover:text-[var(--kern-color-text)] group-open/goal:mb-[var(--kern-space-1)] group-open/goal:text-[var(--kern-color-text)] [&::-webkit-details-marker]:hidden">
            <span className="group-open/goal:hidden">
              + {t("project.form.addGoal")}
            </span>
            <span className="hidden group-open/goal:inline">
              {t("project.form.goal")}
            </span>
          </summary>
          <Textarea
            id="project-goal"
            aria-label={t("project.form.goal")}
            value={goal}
            placeholder={t("project.form.goalPlaceholder")}
            onChange={(event) => setGoal(event.target.value)}
          />
        </details>
        {error !== null || workspace.error !== null ? (
          <p role="alert" className="text-[var(--kern-color-danger)]">
            {t(error ?? workspace.error ?? "errors.generic")}
          </p>
        ) : null}
        <div className="flex justify-end gap-[var(--kern-space-2)]">
          <Dialog.Close asChild>
            <Button size="sm" variant="ghost">
              {t("project.form.cancel")}
            </Button>
          </Dialog.Close>
          <Button
            type="submit"
            size="sm"
            variant="primary"
            data-testid="project-save"
            disabled={
              saving || workspace.data === null || name.trim().length === 0
            }
          >
            {project === null
              ? t("project.form.create")
              : t("project.form.save")}
          </Button>
        </div>
      </form>
      {folderPicker.dialog}
    </>
  );
}

/** Creates a project, or edits the given one. */
export function ProjectDialog({
  open,
  onOpenChange,
  workspaceId,
  project,
  onSaved,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceId: string;
  project: ProjectInfo | null;
  onSaved: (project: ProjectInfo) => void;
}) {
  const { t } = useI18n();
  const [start, setStart] = useState<ProjectStart | null>(null);
  const choosing = project === null && start === null;
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        if (!next) {
          setStart(null);
        }
        onOpenChange(next);
      }}
    >
      <Dialog.Content data-testid="project-dialog" className="border-0!">
        <Dialog.Title>
          {project === null ? t("project.create.title") : t("project.edit")}
        </Dialog.Title>
        <Dialog.Description>
          {t(
            choosing
              ? "project.start.description"
              : "project.create.description",
          )}
        </Dialog.Description>
        {choosing ? (
          <ProjectStartChooser onChoose={setStart} />
        ) : (
          <ProjectForm
            workspaceId={workspaceId}
            project={project}
            start={start ?? "several"}
            onSaved={(saved) => {
              onOpenChange(false);
              setStart(null);
              onSaved(saved);
            }}
          />
        )}
      </Dialog.Content>
    </Dialog.Root>
  );
}
