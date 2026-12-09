import type { ThreadInfo } from "protocol-ts";
import { useState } from "react";
import { Button, Dialog } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, notifyChatsChanged } from "../kernd-data";

const FINISHED: ReadonlySet<string> = new Set([
  "completed",
  "failed",
  "cancelled",
]);

export function DeleteThreadDialog({
  thread,
  open,
  onOpenChange,
  onDeleted,
}: {
  thread: ThreadInfo;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);
  const unfinished = thread.features.filter(
    (feature) => !FINISHED.has(feature.status),
  ).length;
  const hasWork =
    thread.features.length > 0 ||
    thread.planWaiting != null ||
    thread.chatStatus === "running";

  async function remove(): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      // Opening this dialog is the go-ahead: with work, it was spelled out.
      await getKerndClient().request("thread.delete", {
        threadId: thread.id,
        force: true,
      });
      notifyChatsChanged();
      onOpenChange(false);
      onDeleted();
    } catch (err: unknown) {
      const key = mapKerndErrorToI18nKey(err);
      setError(key === "errors.invalidState" ? "thread.delete.busy" : key);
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
      <Dialog.Content data-testid="thread-delete-dialog">
        <Dialog.Title>
          {t("thread.delete.title", { title: thread.title })}
        </Dialog.Title>
        <Dialog.Description>
          {t(
            hasWork ? "thread.delete.workWarning" : "thread.delete.description",
          )}
        </Dialog.Description>
        {unfinished > 0 ? (
          <p
            data-testid="thread-delete-unfinished"
            className="mt-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium"
          >
            {t("thread.delete.unfinished", { count: unfinished })}
          </p>
        ) : null}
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
            data-testid="thread-delete-confirm"
            disabled={busy}
            onClick={() => void remove()}
          >
            {t(hasWork ? "thread.delete.confirmWork" : "thread.delete.confirm")}
          </Button>
        </div>
      </Dialog.Content>
    </Dialog.Root>
  );
}
