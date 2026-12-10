import { Folder } from "lucide-react";
import { Badge } from "ui";
import { BranchPicker } from "../chat/BranchPicker";
import { useI18n } from "../i18n";
import { useRepoBranches } from "../kernd-data";

const SELECT =
  "h-7! min-w-0 max-w-48 gap-[var(--kern-space-1)]! border-transparent! text-[length:var(--kern-font-size-sm)]!";

function RepoRow({ id, name }: { id: string; name: string }) {
  const { t } = useI18n();
  const { branches } = useRepoBranches(id);
  return (
    <li className="flex items-center justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-3)] py-[var(--kern-space-1)]">
      <span className="flex min-w-0 items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]">
        <Folder
          aria-hidden
          size={14}
          strokeWidth={1.75}
          className="shrink-0 text-[var(--kern-color-text-muted)]"
        />
        <span className="truncate">{name}</span>
      </span>
      <span className="flex shrink-0 items-center gap-[var(--kern-space-1)]">
        {branches?.dirty === true ? (
          <Badge tone="warning">{t("git.card.dirty")}</Badge>
        ) : null}
        <BranchPicker repoId={id} selectClassName={SELECT} />
      </span>
    </li>
  );
}

/** The repositories of the project and the branch each checkout is on. */
export function GitCard({
  repositories,
}: {
  repositories: ReadonlyArray<{ id: string; name: string }>;
}) {
  const { t } = useI18n();
  if (repositories.length === 0) {
    return null;
  }
  return (
    <section
      data-testid="git-card"
      aria-label={t("git.card.title")}
      className="mb-[var(--kern-space-3)] overflow-hidden rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
    >
      <h3 className="border-b border-[var(--kern-color-border)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] font-medium uppercase tracking-wide text-[var(--kern-color-text-muted)]">
        {t("git.card.title")}
      </h3>
      <ul className="flex flex-col py-[var(--kern-space-1)]">
        {repositories.map((repo) => (
          <RepoRow key={repo.id} id={repo.id} name={repo.name} />
        ))}
      </ul>
    </section>
  );
}
