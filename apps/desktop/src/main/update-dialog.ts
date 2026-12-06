import { type BrowserWindow, dialog } from "electron";
import {
  choiceFromDialogResponse,
  type UpdateDialogChoice,
  type UpdateDialogKind,
  updateDialogSpec,
} from "./update-copy";

export async function showNativeUpdateDialog(
  parent: BrowserWindow | null,
  kind: UpdateDialogKind,
  version: string,
): Promise<UpdateDialogChoice> {
  const spec = updateDialogSpec(kind, version);
  const options = {
    type: spec.type,
    buttons: [spec.confirmLabel, spec.postponeLabel],
    defaultId: 1,
    cancelId: 1,
    title: spec.title,
    message: spec.message,
    detail: spec.detail,
    noLink: true,
  };
  const result =
    parent !== null && !parent.isDestroyed()
      ? await dialog.showMessageBox(parent, options)
      : await dialog.showMessageBox(options);
  return choiceFromDialogResponse(result.response);
}
