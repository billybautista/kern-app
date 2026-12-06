import { Menu, type MenuItemConstructorOptions } from "electron";
import { updateMenuCopy } from "./update-copy";

export type AppMenuActions = {
  updatesEnabled: boolean;
  pendingVersion: string | null;
  onCheckForUpdates: () => void;
  onInstallPending: () => void;
};

function updateItems(
  actions: AppMenuActions | undefined,
): MenuItemConstructorOptions[] {
  if (actions?.updatesEnabled !== true) {
    return [];
  }
  const items: MenuItemConstructorOptions[] = [
    {
      label: updateMenuCopy.check,
      click: () => {
        actions.onCheckForUpdates();
      },
    },
  ];
  if (actions.pendingVersion !== null) {
    items.push({
      label: updateMenuCopy.install,
      click: () => {
        actions.onInstallPending();
      },
    });
  }
  return items;
}

export function appMenuTemplate(
  actions?: AppMenuActions,
): MenuItemConstructorOptions[] {
  const isMac = process.platform === "darwin";
  const updates = updateItems(actions);

  const template: MenuItemConstructorOptions[] = [
    ...(isMac
      ? [
          {
            label: "Kern",
            submenu: [
              { role: "about" as const },
              ...updates,
              { type: "separator" as const },
              { role: "services" as const },
              { type: "separator" as const },
              { role: "hide" as const },
              { role: "hideOthers" as const },
              { role: "unhide" as const },
              { type: "separator" as const },
              { role: "quit" as const },
            ],
          },
        ]
      : updates.length > 0
        ? [
            {
              label: "Kern",
              submenu: updates,
            },
          ]
        : []),
    {
      label: "Edit",
      submenu: [
        { role: "undo" },
        { role: "redo" },
        { type: "separator" },
        { role: "cut" },
        { role: "copy" },
        { role: "paste" },
        ...(isMac
          ? [
              { role: "pasteAndMatchStyle" as const },
              { role: "delete" as const },
              { role: "selectAll" as const },
            ]
          : [
              { role: "delete" as const },
              { type: "separator" as const },
              { role: "selectAll" as const },
            ]),
      ],
    },
    {
      label: "View",
      submenu: [
        { role: "reload" },
        { role: "forceReload" },
        { role: "toggleDevTools" },
        { type: "separator" },
        { role: "resetZoom" },
        { role: "zoomIn" },
        { role: "zoomOut" },
        { type: "separator" },
        { role: "togglefullscreen" },
      ],
    },
    {
      label: "Window",
      submenu: [
        { role: "minimize" },
        { role: "zoom" },
        ...(isMac
          ? [
              { type: "separator" as const },
              { role: "front" as const },
              { type: "separator" as const },
              { role: "window" as const },
            ]
          : [{ role: "close" as const }]),
      ],
    },
  ];

  return template;
}

export function buildAppMenu(actions?: AppMenuActions): Menu {
  return Menu.buildFromTemplate(appMenuTemplate(actions));
}
