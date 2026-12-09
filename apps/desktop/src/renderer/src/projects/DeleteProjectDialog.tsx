import type { ProjectInfo } from "protocol-ts";
import { useState } from "react";
import { Button, Dialog } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, notifyChatsChanged } from "../kernd-data";

export function DeleteProjectDialog({
  project,
  open,
  onOpenChange,
  onDeleted,
}: {
  project: ProjectInfo;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);

  async function remove(): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      await getKerndClient().request("project.delete", {
        projectId: project.id,
      });
      notifyChatsChanged();
      onDeleted();
    } catch (err: unknown) {
      const key = mapKerndErrorToI18nKey(err);
      setError(key === "errors.invalidState" ? "project.delete.busy" : key);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        setError(null);
        onOpenChange(next);
      }}
    >
      <Dialog.Content data-testid="project-delete-dialog">
        <Dialog.Title>
          {t("project.delete.title", { name: project.name })}
        </Dialog.Title>
        <Dialog.Description>
          {t("project.delete.description")}
        </Dialog.Description>
        {error !== null ? (
          <p
            role="alert"
            className="mt-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(error)}
          </p>
        ) : null}
        <div className="mt-[var(--kern-space-4)] flex justify-end gap-[var(--kern-space-2)]">
          <Dialog.Close asChild>
            <Button size="sm" variant="ghost">
              {t("project.form.cancel")}
            </Button>
          </Dialog.Close>
          <Button
            size="sm"
            variant="danger"
            data-testid="project-delete-confirm"
            disabled={busy}
            onClick={() => void remove()}
          >
            {t("project.delete.confirm")}
          </Button>
        </div>
      </Dialog.Content>
    </Dialog.Root>
  );
}
