import {
  Bot,
  FolderGit2,
  HardDrive,
  type LucideIcon,
  Palette,
  SlidersHorizontal,
  Stethoscope,
  Zap,
} from "lucide-react";
import type { I18nKey } from "../i18n";

export type SettingsPageId =
  | "general"
  | "repositories"
  | "team"
  | "appearance"
  | "execution"
  | "storage"
  | "system";

export interface SettingsPage {
  id: SettingsPageId;
  labelKey: I18nKey;
  icon: LucideIcon;
}

export interface SettingsGroupDef {
  titleKey: I18nKey;
  pages: readonly SettingsPage[];
}

export const SETTINGS_GROUPS: readonly SettingsGroupDef[] = [
  {
    titleKey: "settings.group.workspace",
    pages: [
      {
        id: "general",
        labelKey: "settings.page.general",
        icon: SlidersHorizontal,
      },
      {
        id: "repositories",
        labelKey: "settings.page.repositories",
        icon: FolderGit2,
      },
    ],
  },
  {
    titleKey: "settings.group.agents",
    pages: [{ id: "team", labelKey: "settings.page.team", icon: Bot }],
  },
  {
    titleKey: "settings.group.app",
    pages: [
      { id: "appearance", labelKey: "settings.page.appearance", icon: Palette },
    ],
  },
  {
    titleKey: "settings.group.system",
    pages: [
      { id: "execution", labelKey: "settings.page.execution", icon: Zap },
      { id: "storage", labelKey: "settings.page.storage", icon: HardDrive },
      { id: "system", labelKey: "settings.page.system", icon: Stethoscope },
    ],
  },
];

export interface SettingsEntry {
  page: SettingsPageId;
  labelKey: I18nKey;
}

/** What the search can find: each row title, mapped to the page that has it. */
export const SETTINGS_ENTRIES: readonly SettingsEntry[] = [
  { page: "general", labelKey: "workspace.create.nameLabel" },
  { page: "general", labelKey: "workspace.settings.idleTimeoutLabel" },
  { page: "repositories", labelKey: "workspace.repo.commandsHeading" },
  { page: "repositories", labelKey: "workspace.repo.portLabel" },
  { page: "repositories", labelKey: "workspace.repo.envFiles" },
  { page: "team", labelKey: "settings.page.team" },
  { page: "team", labelKey: "settings.team.role.techLead" },
  { page: "team", labelKey: "settings.team.role.dev" },
  { page: "team", labelKey: "settings.team.rules" },
  { page: "appearance", labelKey: "theme.label" },
  { page: "appearance", labelKey: "settings.locale" },
  { page: "appearance", labelKey: "shortcuts.title" },
  { page: "execution", labelKey: "settings.queue.title" },
  { page: "execution", labelKey: "settings.queue.agents" },
  { page: "execution", labelKey: "settings.queue.heavy" },
  { page: "storage", labelKey: "settings.worktrees.title" },
  { page: "system", labelKey: "diagnostics.title" },
  { page: "system", labelKey: "cli.title" },
];

export function findPage(id: SettingsPageId): SettingsPage {
  for (const group of SETTINGS_GROUPS) {
    const page = group.pages.find((item) => item.id === id);
    if (page !== undefined) {
      return page;
    }
  }
  const [first] = SETTINGS_GROUPS;
  const fallback = first?.pages[0];
  if (fallback === undefined) {
    throw new Error("settings pages are empty");
  }
  return fallback;
}
