import type { ChatSummary } from "protocol-ts";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { notifyChatsChanged, subscribeChatsChanged } from "./chat-events";
import { mapKerndErrorToI18nKey } from "./error-mapping";

export interface UseChatsResult {
  activeChats: ChatSummary[];
  archivedChats: ChatSummary[];
  loading: boolean;
  archivingId: string | null;
  error: I18nKey | null;
  reload: () => void;
  archiveChat: (chatId: string) => Promise<ChatSummary | null>;
}

function matchesWorkspaceContext(
  chat: ChatSummary,
  workspaceId: string | null,
): boolean {
  return (chat.workspaceId ?? null) === workspaceId;
}

function sortChatsDesc(chats: readonly ChatSummary[]): ChatSummary[] {
  return [...chats].sort((a, b) => {
    if (a.updatedAt !== b.updatedAt) {
      return b.updatedAt.localeCompare(a.updatedAt);
    }
    return b.id.localeCompare(a.id);
  });
}

export function useChats(
  workspaceId: string | null,
  includeArchived: boolean,
): UseChatsResult {
  const client = getKerndClient();
  const status = useSyncExternalStore(
    (listener) => client.onStatus(listener),
    () => client.getStatus(),
    () => client.getStatus(),
  );

  const [chats, setChats] = useState<ChatSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [archivingId, setArchivingId] = useState<string | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestIdRef = useRef(0);

  const load = useCallback(() => {
    requestIdRef.current += 1;
    const currentId = requestIdRef.current;
    setLoading(true);
    setError(null);

    void client
      .request("chat.list", {
        workspaceId,
        includeArchived,
      })
      .then((result) => {
        if (requestIdRef.current !== currentId) {
          return;
        }
        const scoped = result.chats.filter((chat) =>
          matchesWorkspaceContext(chat, workspaceId),
        );
        setChats(sortChatsDesc(scoped));
        setLoading(false);
      })
      .catch((err: unknown) => {
        if (requestIdRef.current !== currentId) {
          return;
        }
        setError(mapKerndErrorToI18nKey(err));
        setLoading(false);
      });
  }, [client, includeArchived, workspaceId]);

  useEffect(() => {
    if (status === "connecting" || status === "reconnecting") {
      return;
    }
    load();
    const unsubscribeEvents = subscribeChatsChanged(load);
    return () => {
      unsubscribeEvents();
      requestIdRef.current += 1;
    };
  }, [load, status]);

  useEffect(() => {
    const offUpdated = client.on("chat.updated", ({ chat }) => {
      if (!matchesWorkspaceContext(chat, workspaceId)) {
        return;
      }
      setChats((prev) => {
        const filtered = prev.filter((item) => item.id !== chat.id);
        if (!includeArchived && chat.status === "archived") {
          return sortChatsDesc(filtered);
        }
        return sortChatsDesc([chat, ...filtered]);
      });
    });
    return () => {
      offUpdated();
    };
  }, [client, includeArchived, workspaceId]);

  const archiveChat = useCallback(
    async (chatId: string): Promise<ChatSummary | null> => {
      setArchivingId(chatId);
      setError(null);
      try {
        const updated = await client.request("chat.archive", { chatId });
        setChats((prev) => {
          const without = prev.filter((item) => item.id !== chatId);
          if (
            includeArchived &&
            matchesWorkspaceContext(updated, workspaceId)
          ) {
            return sortChatsDesc([updated, ...without]);
          }
          return sortChatsDesc(without);
        });
        notifyChatsChanged();
        return updated;
      } catch (err: unknown) {
        setError(mapKerndErrorToI18nKey(err));
        return null;
      } finally {
        setArchivingId((prev) => (prev === chatId ? null : prev));
      }
    },
    [client, includeArchived, workspaceId],
  );

  const activeChats = chats.filter((chat) => chat.status !== "archived");
  const archivedChats = chats.filter((chat) => chat.status === "archived");

  return {
    activeChats,
    archivedChats,
    loading,
    archivingId,
    error,
    reload: load,
    archiveChat,
  };
}
