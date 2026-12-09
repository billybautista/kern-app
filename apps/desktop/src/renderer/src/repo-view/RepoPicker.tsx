import { Button } from "ui";
import type { RepoOption } from "./use-feature-repos";

export interface RepoPickerProps {
  repos: readonly RepoOption[];
  value: string | null;
  onChange: (repoId: string) => void;
  label: string;
}

/** Switches between the repos of a feature. Nothing to choose with one repo. */
export function RepoPicker({ repos, value, onChange, label }: RepoPickerProps) {
  if (repos.length < 2) {
    return null;
  }
  return (
    <fieldset
      aria-label={label}
      className="m-0 min-w-0 border-0 p-0 flex flex-wrap gap-[var(--kern-space-1)]"
    >
      {repos.map((repo) => (
        <Button
          key={repo.id}
          size="sm"
          variant={repo.id === value ? "secondary" : "ghost"}
          aria-pressed={repo.id === value}
          onClick={() => onChange(repo.id)}
        >
          {repo.name}
        </Button>
      ))}
    </fieldset>
  );
}
