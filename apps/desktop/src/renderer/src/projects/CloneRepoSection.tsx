import { FolderOpen, GitBranch } from "lucide-react";
import type { RepositoryConfig } from "protocol-ts";
import { useState } from "react";
import { Button, Input } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, notifyWorkspacesChanged } from "../kernd-data";

/**
 * Adds a repository by cloning it: a GitHub `owner/repo`, an https or ssh URL.
 * `kernd` clones it into the chosen folder and adds it to the workspace.
 */
export function CloneRepoSection({
  workspaceId,
  defaultOpen = false,
  pickFolder,
  onCloned,
}: {
  workspaceId: string;
  defaultOpen?: boolean;
  pickFolder: () => Promise<string | null>;
  onCloned: (repo: RepositoryConfig) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(defaultOpen);
  const [url, setUrl] = useState("");
  const [folder, setFolder] = useState<string | null>(null);
  const [cloning, setCloning] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);

  if (!open) {
    return (
      <Button
        size="sm"
        variant="secondary"
        data-testid="project-clone-open"
        onClick={() => setOpen(true)}
      >
        <GitBranch aria-hidden size={14} strokeWidth={1.75} />
        {t("project.clone.open")}
      </Button>
    );
  }

  async function clone(): Promise<void> {
    if (folder === null || url.trim().length === 0 || cloning) {
      return;
    }
    setCloning(true);
    setError(null);
    try {
      const repo = await getKerndClient().request("repo.clone", {
        workspaceId,
        url: url.trim(),
        parentDir: folder,
      });
      notifyWorkspacesChanged();
      onCloned(repo);
      setOpen(false);
      setUrl("");
      setFolder(null);
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    } finally {
      setCloning(false);
    }
  }

  return (
    <div
      data-testid="project-clone"
      className="flex w-full flex-col gap-[var(--kern-space-2)]"
    >
      <Input
        aria-label={t("project.clone.url")}
        placeholder={t("project.clone.urlPlaceholder")}
        value={url}
        disabled={cloning}
        onChange={(event) => setUrl(event.target.value)}
      />
      <div className="flex items-center gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="secondary"
          disabled={cloning}
          onClick={() =>
            void pickFolder().then((path) => path && setFolder(path))
          }
        >
          <FolderOpen aria-hidden size={14} strokeWidth={1.75} />
          {t("project.clone.pickFolder")}
        </Button>
        <span
          title={folder ?? undefined}
          className="min-w-0 flex-1 truncate text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
        >
          {folder ?? t("project.clone.noFolder")}
        </span>
      </div>
      {error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(error)}
        </p>
      ) : null}
      <div className="flex justify-end gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="ghost"
          disabled={cloning}
          onClick={() => setOpen(false)}
        >
          {t("project.form.cancel")}
        </Button>
        <Button
          size="sm"
          variant="primary"
          data-testid="project-clone-submit"
          disabled={cloning || folder === null || url.trim().length === 0}
          onClick={() => void clone()}
        >
          {cloning ? t("project.clone.cloning") : t("project.clone.submit")}
        </Button>
      </div>
    </div>
  );
}
