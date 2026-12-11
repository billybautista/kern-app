import { Folder } from "lucide-react";
import type { ProjectInfo } from "protocol-ts";
import { useProjectIcon } from "../kernd-data";

/** The icon the project's repository ships, or a folder when it has none. */
export function ProjectIcon({
  project,
  size = 20,
}: {
  project: ProjectInfo;
  size?: number;
}) {
  const icon = useProjectIcon(project.workspaceId, project.repoIds);
  if (icon === null) {
    return (
      <Folder aria-hidden size={size} strokeWidth={1.75} className="shrink-0" />
    );
  }
  return (
    <img
      src={icon}
      alt=""
      aria-hidden
      data-testid="project-icon"
      style={{ width: size, height: size }}
      className="shrink-0 rounded-[var(--kern-radius-sm)] object-contain"
    />
  );
}
