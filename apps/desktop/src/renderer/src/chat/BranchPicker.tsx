import { GitBranch } from "lucide-react";
import { useState } from "react";
import { Input, Select } from "ui";
import { useI18n } from "../i18n";
import { useRepoBranches } from "../kernd-data";

const NEW_BRANCH = "__new__";

/**
 * The branch the checkout of a repository is on, with a way to move to
 * another or start a new one. `kernd` refuses while there are uncommitted
 * changes, so no work is lost.
 */
export function BranchPicker({
  repoId,
  selectClassName,
}: {
  repoId: string;
  selectClassName: string;
}) {
  const { t } = useI18n();
  const { branches, error, switchTo } = useRepoBranches(repoId);
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");

  if (branches === null) {
    return error !== null ? (
      <span role="alert" className="text-[var(--kern-color-danger)]">
        {t(error)}
      </span>
    ) : null;
  }
  const current = branches.current ?? "";

  async function create(): Promise<void> {
    if (name.trim().length === 0) {
      return;
    }
    if (await switchTo(name.trim(), true)) {
      setNaming(false);
      setName("");
    }
  }

  return (
    <div className="flex min-w-0 items-center gap-[var(--kern-space-1)]">
      {naming ? (
        <Input
          autoFocus
          aria-label={t("composer.branch.newName")}
          placeholder={t("composer.branch.newName")}
          value={name}
          className="h-7 w-44 text-[length:var(--kern-font-size-xs)]"
          onChange={(event) => setName(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              void create();
            }
            if (event.key === "Escape") {
              setNaming(false);
            }
          }}
        />
      ) : (
        <Select
          className={selectClassName}
          icon={<GitBranch size={14} strokeWidth={1.75} />}
          aria-label={t("composer.branch.label")}
          title={branches.dirty ? t("composer.branch.dirty") : undefined}
          value={current}
          options={[
            ...(branches.current === undefined
              ? [{ value: "", label: t("composer.branch.detached") }]
              : []),
            ...branches.branches.map((branch) => ({
              value: branch,
              label: branch,
            })),
            { value: NEW_BRANCH, label: t("composer.branch.create") },
          ]}
          onValueChange={(value) => {
            if (value === NEW_BRANCH) {
              setNaming(true);
            } else if (value !== current && value !== "") {
              void switchTo(value, false);
            }
          }}
        />
      )}
      {error !== null ? (
        <span
          role="alert"
          className="truncate text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-danger)]"
        >
          {t(error)}
        </span>
      ) : null}
    </div>
  );
}
