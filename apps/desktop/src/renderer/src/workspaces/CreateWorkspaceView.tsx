import { type FormEvent, useState } from "react";
import { Button, Input, useToast } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, notifyWorkspacesChanged } from "../kernd-data";
import { setActiveWorkspaceId } from "../state/active-workspace-store";
import { setOnboardingCompleted } from "../state/onboarding-store";

export interface CreateWorkspaceViewProps {
  onCreated: (workspaceId: string) => void;
}

/** A workspace is only a name: the folders belong to its projects. */
export function CreateWorkspaceView({ onCreated }: CreateWorkspaceViewProps) {
  const { t } = useI18n();
  const toast = useToast();
  const [name, setName] = useState("");
  const [saving, setSaving] = useState(false);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);

  async function handleSubmit(
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> {
    event.preventDefault();
    const trimmedName = name.trim();
    if (trimmedName.length === 0 || saving) {
      return;
    }
    setSaving(true);
    setErrorKey(null);
    try {
      const created = await getKerndClient().request("workspace.create", {
        name: trimmedName,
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
    <div className="mx-auto flex w-full max-w-xl flex-col gap-[var(--kern-space-5)] px-[var(--kern-space-6)] py-[var(--kern-space-7)]">
      <header className="flex flex-col gap-[var(--kern-space-1)]">
        <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium text-[var(--kern-color-text)]">
          {t("workspace.create.title")}
        </h2>
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("workspace.create.subtitle")}
        </p>
      </header>

      <form
        onSubmit={(event) => {
          void handleSubmit(event);
        }}
        className="flex flex-col gap-[var(--kern-space-4)]"
      >
        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <label
            htmlFor="workspace-create-name"
            className="text-[length:var(--kern-font-size-sm)]"
          >
            {t("workspace.create.nameLabel")}
          </label>
          <Input
            id="workspace-create-name"
            autoFocus
            value={name}
            placeholder={t("workspace.create.namePlaceholder")}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
        {errorKey !== null ? (
          <p
            role="alert"
            className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(errorKey)}
          </p>
        ) : null}
        <div className="flex justify-end">
          <Button
            type="submit"
            variant="primary"
            disabled={saving || name.trim().length === 0}
          >
            {saving ? t("workspace.create.saving") : t("workspace.create.save")}
          </Button>
        </div>
      </form>
    </div>
  );
}
