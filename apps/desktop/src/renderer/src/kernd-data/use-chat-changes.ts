import type { ChatChangesResult } from "protocol-ts";
import { useEffect, useState } from "react";
import { getKerndClient } from "../kernd-connection";

/**
 * What the chat changed in its checkout, read from git by `kernd`. It asks
 * again when `refreshKey` changes, which is when a turn moves or ends.
 */
export function useChatChanges(
  chatId: string | null,
  refreshKey: string,
): ChatChangesResult | null {
  const [changes, setChanges] = useState<ChatChangesResult | null>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: refreshKey asks again
  useEffect(() => {
    if (chatId === null) {
      setChanges(null);
      return;
    }
    let cancelled = false;
    getKerndClient()
      .request("chat.changes", { chatId })
      .then((result) => {
        if (!cancelled) {
          setChanges(result);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setChanges(null);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [chatId, refreshKey]);

  return changes;
}
