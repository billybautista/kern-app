import type { ProjectInfo } from "protocol-ts";
import { useState } from "react";
import { Button, Dialog, Input, Textarea } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, notifyChatsChanged } from "../kernd-data";

function ProjectForm({
  workspaceId,
  project,
  onSaved,
}: {
  workspaceId: string;
  project: ProjectInfo | null;
  onSaved: (project: ProjectInfo) => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(project?.name ?? "");
  const [goal, setGoal] = useState(project?.goal ?? "");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);

  async function save(): Promise<void> {
    const values = { name: name.trim(), goal: goal.trim() };
    if (values.name.length === 0 || saving) {
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const client = getKerndClient();
      const saved =
        project === null
          ? await client.request("project.create", { workspaceId, ...values })
          : await client.request("project.update", {
              projectId: project.id,
              ...values,
            });
      notifyChatsChanged();
      onSaved(saved);
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    } finally {
      setSaving(false);
    }
  }

  return (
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
          value={name}
          onChange={(event) => setName(event.target.value)}
        />
      </div>
      <div className="flex flex-col gap-[var(--kern-space-1)]">
        <label htmlFor="project-goal">{t("project.form.goal")}</label>
        <Textarea
          id="project-goal"
          value={goal}
          placeholder={t("project.form.goalPlaceholder")}
          onChange={(event) => setGoal(event.target.value)}
        />
      </div>
      {error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(error)}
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
          disabled={saving || name.trim().length === 0}
        >
          {project === null ? t("project.form.create") : t("project.form.save")}
        </Button>
      </div>
    </form>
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
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Content data-testid="project-dialog">
        <Dialog.Title>
          {project === null ? t("project.create.title") : t("project.edit")}
        </Dialog.Title>
        <Dialog.Description>
          {t("project.create.description")}
        </Dialog.Description>
        <ProjectForm
          workspaceId={workspaceId}
          project={project}
          onSaved={(saved) => {
            onOpenChange(false);
            onSaved(saved);
          }}
        />
      </Dialog.Content>
    </Dialog.Root>
  );
}
