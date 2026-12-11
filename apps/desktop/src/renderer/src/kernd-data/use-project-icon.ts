import { useEffect, useState } from "react";
import { getKerndClient } from "../kernd-connection";

/** What each repository answered, so a sidebar redraw does not ask again. */
const answers = new Map<string, Promise<string | null>>();

function iconOfRepo(
  workspaceId: string,
  repoId: string,
): Promise<string | null> {
  const key = `${workspaceId}:${repoId}`;
  const known = answers.get(key);
  if (known !== undefined) {
    return known;
  }
  const pending = getKerndClient()
    .request("repo.icon", { workspaceId, repoId })
    .then((result) =>
      result.mime != null && result.content != null
        ? `data:${result.mime};base64,${result.content}`
        : null,
    )
    .catch(() => {
      // A failure is not cached: the next mount asks again.
      answers.delete(key);
      return null;
    });
  answers.set(key, pending);
  return pending;
}

/** The first icon any repository of the project ships, as a data URL. */
export function useProjectIcon(
  workspaceId: string,
  repoIds: readonly string[],
): string | null {
  const [icon, setIcon] = useState<string | null>(null);
  const wanted = repoIds.join(",");
  useEffect(() => {
    let current = true;
    void (async () => {
      for (const repoId of wanted === "" ? [] : wanted.split(",")) {
        const found = await iconOfRepo(workspaceId, repoId);
        if (found !== null) {
          if (current) {
            setIcon(found);
          }
          return;
        }
      }
      if (current) {
        setIcon(null);
      }
    })();
    return () => {
      current = false;
    };
  }, [workspaceId, wanted]);
  return icon;
}
