import { FolderOpen, FolderPlus, GitBranch } from "lucide-react";
import type { ComponentType } from "react";
import { type I18nKey, useI18n } from "../i18n";

export type ProjectStart = "clone" | "folder" | "several";

const STARTS: ReadonlyArray<{
  start: ProjectStart;
  icon: ComponentType<{ size?: number; strokeWidth?: number }>;
  title: I18nKey;
  description: I18nKey;
  wide: boolean;
}> = [
  {
    start: "clone",
    icon: GitBranch,
    title: "project.start.clone.title",
    description: "project.start.clone.description",
    wide: false,
  },
  {
    start: "folder",
    icon: FolderOpen,
    title: "project.start.folder.title",
    description: "project.start.folder.description",
    wide: false,
  },
  {
    start: "several",
    icon: FolderPlus,
    title: "project.start.several.title",
    description: "project.start.several.description",
    wide: true,
  },
];

/** First step of a new project: how the user wants to bring in the code. */
export function ProjectStartChooser({
  onChoose,
}: {
  onChoose: (start: ProjectStart) => void;
}) {
  const { t } = useI18n();
  return (
    <div className="mt-[var(--kern-space-4)] grid grid-cols-2 gap-[var(--kern-space-3)]">
      {STARTS.map(({ start, icon: Icon, title, description, wide }) => (
        <button
          key={start}
          type="button"
          data-testid={`project-start-${start}`}
          className={`kern-focus-ring flex flex-col items-start gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] bg-[var(--kern-color-surface)] p-[var(--kern-space-4)] text-left hover:bg-[var(--kern-color-border)] ${
            wide ? "col-span-2" : ""
          }`}
          onClick={() => onChoose(start)}
        >
          <span className="text-[var(--kern-color-text-muted)]">
            <Icon size={22} strokeWidth={1.5} />
          </span>
          <span className="mt-[var(--kern-space-2)] font-medium">
            {t(title)}
          </span>
          <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
            {t(description)}
          </span>
        </button>
      ))}
    </div>
  );
}
