import {
  ConnectionLostError,
  type KerndClient,
  NotConnectedError,
} from "client";
import type {
  ChatCreateParams,
  ChatMessage,
  ChatPermission,
  ChatSummary,
} from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  acquireChatSubscription,
  holdChatSubscription,
  mapKerndErrorToI18nKey,
  notifyChatsChanged,
  releaseHeldChatSubscription,
} from "../kernd-data";
import {
  consumeChatHistoryReset,
  requestChatHistoryReset,
  setActiveChatId,
  useActiveChatId,
} from "../state/active-chat-store";
import type { ComposerSubmit } from "./Composer";
import {
  applyTurnClock,
  emptyLiveTurn,
  type LiveTurn,
  liveTurnHasDetail,
  markPermissionDecision,
  markPermissionError,
  reduceLiveTurn,
  reduceTurnEvent,
} from "./live-turn";
import { mergeMessages } from "./message-merge";
import { titleFromText } from "./thread-title";

const PAGE_LIMIT = 200;

interface PendingDelta {
  chatId: string;
  text: string;
}

type FetchMode = "initial" | "older" | "latest";

function isUncertainTransportError(error: unknown): boolean {
  return (
    error instanceof ConnectionLostError || error instanceof NotConnectedError
  );
}

function nextSeq(messages: readonly ChatMessage[]): number {
  let max = 0;
  for (const message of messages) {
    if (message.seq > max) {
      max = message.seq;
    }
  }
  return max + 1;
}

async function createChat(
  client: KerndClient,
  workspaceId: string,
  projectId: string | null,
  config: Omit<ChatCreateParams, "workspaceId">,
): Promise<ChatSummary> {
  if (projectId === null) {
    return client.request("chat.create", { workspaceId, ...config });
  }
  const thread = await client.request("thread.create", {
    projectId,
    ...config,
  });
  const { chat } = await client.request("chat.get", {
    chatId: thread.chatId ?? "",
    limit: 1,
  });
  return chat;
}

export interface UseChatSessionResult {
  chat: ChatSummary | null;
  messages: ChatMessage[];
  live: LiveTurn;
  loading: boolean;
  loadingOlder: boolean;
  sending: boolean;
  interrupting: boolean;
  respondingId: string | null;
  error: I18nKey | null;
  uncertainSend: boolean;
  staleLive: boolean;
  turnActive: boolean;
  nextBeforeSeq: number | null;
  loadOlder: () => Promise<boolean>;
  submit: (payload: ComposerSubmit) => Promise<boolean>;
  respond: (requestId: string, decision: "allow" | "deny") => Promise<void>;
  interrupt: () => Promise<void>;
  startNewChat: () => void;
}

/** A new conversation goes to `projectId`, or to General without one. */
export function useChatSession(
  workspaceId: string | null,
  projectId: string | null = null,
): UseChatSessionResult {
  const client = getKerndClient();
  const chatId = useActiveChatId();

  const [chat, setChat] = useState<ChatSummary | null>(null);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [live, setLive] = useState<LiveTurn>(emptyLiveTurn);
  const [loading, setLoading] = useState(false);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [sending, setSending] = useState(false);
  const [interrupting, setInterrupting] = useState(false);
  const [respondingId, setRespondingId] = useState<string | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);
  const [uncertainSend, setUncertainSend] = useState(false);
  const [staleLive, setStaleLive] = useState(false);
  const [nextBeforeSeq, setNextBeforeSeq] = useState<number | null>(null);

  const chatIdRef = useRef<string | null>(chatId);
  const pendingAdoptedId = useRef<string | null>(null);
  const generationRef = useRef(0);
  const liveRef = useRef(live);
  const statusRef = useRef(client.getStatus());
  const knownIdsRef = useRef<Set<string>>(new Set());
  const uncertainCreateRef = useRef(false);
  const pendingDeltaRef = useRef<PendingDelta | null>(null);
  const frameRef = useRef<number | null>(null);
  const messagesRef = useRef(messages);
  const chatRef = useRef(chat);
  const turnActiveRef = useRef(false);
  const [turnActive, setTurnActive] = useState(false);
  liveRef.current = live;
  messagesRef.current = messages;
  chatRef.current = chat;
  if (
    pendingAdoptedId.current !== null &&
    chatId !== pendingAdoptedId.current
  ) {
    chatIdRef.current = pendingAdoptedId.current;
  } else {
    chatIdRef.current = chatId;
    pendingAdoptedId.current = null;
  }

  const markTurnActive = useCallback((active: boolean) => {
    turnActiveRef.current = active;
    setTurnActive(active);
  }, []);

  const flushDelta = useCallback(() => {
    frameRef.current = null;
    const pending = pendingDeltaRef.current;
    pendingDeltaRef.current = null;
    if (
      pending === null ||
      pending.text.length === 0 ||
      pending.chatId !== chatIdRef.current
    ) {
      return;
    }
    setLive((current) =>
      reduceLiveTurn(current, { type: "message_delta", text: pending.text }),
    );
  }, []);

  const enqueueDelta = useCallback(
    (text: string, sourceChatId: string) => {
      const pending = pendingDeltaRef.current;
      if (pending === null || pending.chatId !== sourceChatId) {
        pendingDeltaRef.current = { chatId: sourceChatId, text };
      } else {
        pending.text += text;
      }
      if (frameRef.current !== null) {
        return;
      }
      frameRef.current = requestAnimationFrame(flushDelta);
    },
    [flushDelta],
  );

  const fetchPage = useCallback(
    async (
      id: string,
      beforeSeq: number | null,
      generation: number,
      mode: FetchMode,
    ): Promise<boolean> => {
      try {
        const page = await client.request("chat.get", {
          chatId: id,
          beforeSeq,
          limit: PAGE_LIMIT,
        });
        if (
          generation !== generationRef.current ||
          page.chat.id !== chatIdRef.current
        ) {
          return false;
        }
        setChat(page.chat);
        setMessages((current) => mergeMessages(current, page.messages));
        if (mode !== "latest") {
          setNextBeforeSeq(page.nextBeforeSeq ?? null);
        }
        setError(null);
        return true;
      } catch (err: unknown) {
        if (generation === generationRef.current) {
          const key = mapKerndErrorToI18nKey(err);
          if (mode === "initial" && key === "errors.notFound") {
            // The stored id belongs to a chat that is gone.
            setActiveChatId(null);
          } else {
            setError(key);
          }
        }
        return false;
      } finally {
        if (generation === generationRef.current) {
          setLoading(false);
        }
      }
    },
    [client],
  );

  useEffect(() => {
    if (frameRef.current !== null) {
      cancelAnimationFrame(frameRef.current);
      frameRef.current = null;
    }
    if (pendingDeltaRef.current?.chatId !== chatId) {
      pendingDeltaRef.current = null;
    }
    if (chatId === null) {
      chatIdRef.current = null;
    }
    const generation = ++generationRef.current;
    const reset = consumeChatHistoryReset();
    if (reset) {
      setMessages([]);
      setLive(emptyLiveTurn());
      setNextBeforeSeq(null);
      setStaleLive(false);
      setUncertainSend(false);
      uncertainCreateRef.current = false;
      markTurnActive(false);
    }
    if (chatId === null) {
      setChat(null);
      setLoading(false);
      return;
    }
    if (pendingDeltaRef.current?.chatId === chatId) {
      frameRef.current = requestAnimationFrame(flushDelta);
    }
    setLoading(true);
    void fetchPage(chatId, null, generation, "initial");
  }, [chatId, fetchPage, flushDelta, markTurnActive]);

  useEffect(() => {
    if (chatId === null) {
      return;
    }
    const release = acquireChatSubscription(client, chatId);
    releaseHeldChatSubscription(chatId);
    return () => {
      release();
    };
  }, [chatId, client]);

  useEffect(() => {
    const offEvent = client.on("chat.event", (params) => {
      if (params.chatId !== chatIdRef.current) {
        return;
      }
      // A late event of a turn that is no longer in view changes nothing.
      const followed = liveRef.current.turnId;
      if (
        params.turnId != null &&
        followed !== null &&
        params.turnId !== followed
      ) {
        return;
      }
      if (params.event.type === "message_delta") {
        markTurnActive(true);
        enqueueDelta(params.event.text, params.chatId);
        return;
      }
      // Apply buffered deltas before any other event, so a final message or
      // turn_completed is not followed by a stale delta appended to its text.
      if (frameRef.current !== null) {
        cancelAnimationFrame(frameRef.current);
      }
      flushDelta();
      if (
        params.event.type === "tool_started" ||
        params.event.type === "reasoning_delta" ||
        params.event.type === "request" ||
        params.event.type === "file_changed"
      ) {
        markTurnActive(true);
      }
      if (
        params.event.type === "turn_completed" ||
        params.event.type === "turn_failed"
      ) {
        markTurnActive(false);
      }
      setLive((current) =>
        reduceTurnEvent(current, params.event, params.turnId),
      );
      if (
        params.event.type === "turn_completed" ||
        params.event.type === "turn_failed"
      ) {
        const id = chatIdRef.current;
        if (id !== null) {
          void fetchPage(id, null, generationRef.current, "latest");
        }
      }
    });
    const offActivity = client.on("turn.activity", (params) => {
      if (params.chatId !== chatIdRef.current) {
        return;
      }
      setLive((current) => applyTurnClock(current, params));
    });
    const offIdle = client.on("turn.idle", (params) => {
      if (params.chatId !== chatIdRef.current) {
        return;
      }
      setLive((current) =>
        applyTurnClock(current, { ...params, state: "idle" }),
      );
    });
    const offUpdated = client.on("chat.updated", ({ chat: updated }) => {
      if (updated.id !== chatIdRef.current) {
        return;
      }
      chatRef.current = updated;
      setChat(updated);
      markTurnActive(updated.status === "running");
      void fetchPage(updated.id, null, generationRef.current, "latest");
    });
    return () => {
      offEvent();
      offActivity();
      offIdle();
      offUpdated();
      if (frameRef.current !== null) {
        cancelAnimationFrame(frameRef.current);
        frameRef.current = null;
      }
    };
  }, [client, enqueueDelta, flushDelta, fetchPage, markTurnActive]);

  useEffect(() => {
    return client.onStatus((status) => {
      const previous = statusRef.current;
      statusRef.current = status;
      if (previous === status) {
        return;
      }
      if (status === "reconnecting" || status === "down") {
        if (frameRef.current !== null) {
          cancelAnimationFrame(frameRef.current);
          frameRef.current = null;
        }
        pendingDeltaRef.current = null;
        if (liveTurnHasDetail(liveRef.current)) {
          setLive(emptyLiveTurn());
          setStaleLive(true);
          markTurnActive(false);
        }
        return;
      }
      if (
        status !== "connected" ||
        (previous !== "reconnecting" && previous !== "down")
      ) {
        return;
      }
      void (async () => {
        if (
          uncertainCreateRef.current &&
          chatIdRef.current === null &&
          workspaceId !== null
        ) {
          try {
            const listed = await client.request("chat.list", {
              workspaceId,
              includeArchived: true,
            });
            const novel = listed.chats.filter(
              (item) => !knownIdsRef.current.has(item.id),
            );
            const adopted = novel.length === 1 ? novel[0] : undefined;
            if (adopted !== undefined) {
              uncertainCreateRef.current = false;
              chatIdRef.current = adopted.id;
              holdChatSubscription(client, adopted.id);
              setActiveChatId(adopted.id);
            }
          } catch (err: unknown) {
            setError(mapKerndErrorToI18nKey(err));
          }
        }
        const id = chatIdRef.current;
        if (id !== null) {
          await fetchPage(id, null, generationRef.current, "latest");
        }
      })();
    });
  }, [client, fetchPage, markTurnActive, workspaceId]);

  const loadOlder = useCallback(async (): Promise<boolean> => {
    const id = chatIdRef.current;
    if (id === null || nextBeforeSeq === null) {
      return false;
    }
    setLoadingOlder(true);
    try {
      return await fetchPage(id, nextBeforeSeq, generationRef.current, "older");
    } finally {
      setLoadingOlder(false);
    }
  }, [fetchPage, nextBeforeSeq]);

  const appendOptimistic = useCallback((message: ChatMessage) => {
    setMessages((current) => mergeMessages(current, [message]));
  }, []);

  const submit = useCallback(
    async (payload: ComposerSubmit): Promise<boolean> => {
      if (workspaceId === null || payload.text.trim().length === 0) {
        return false;
      }
      setSending(true);
      setError(null);
      try {
        let id = chatIdRef.current;
        let createdThisSubmit = false;
        if (id === null) {
          if (payload.provider === null) {
            return false;
          }
          const permission: ChatPermission =
            payload.repoId === null ? "read_only" : payload.permission;
          const listed = await client.request("chat.list", {
            workspaceId,
            includeArchived: true,
          });
          knownIdsRef.current = new Set(listed.chats.map((item) => item.id));
          try {
            const created = await createChat(client, workspaceId, projectId, {
              repoId: payload.repoId,
              provider: payload.provider,
              model: payload.model,
              effort: payload.effort,
              permission,
              title: titleFromText(payload.text),
            });
            notifyChatsChanged();
            uncertainCreateRef.current = false;
            id = created.id;
            pendingAdoptedId.current = created.id;
            chatIdRef.current = created.id;
            holdChatSubscription(client, created.id);
            chatRef.current = created;
            setChat(created);
            setActiveChatId(created.id);
            createdThisSubmit = true;
          } catch (err: unknown) {
            if (isUncertainTransportError(err)) {
              uncertainCreateRef.current = true;
              setUncertainSend(true);
              return false;
            }
            setError(mapKerndErrorToI18nKey(err));
            return false;
          }
        }

        const current = chatRef.current;
        let switchedProvider = false;
        const running =
          current?.id === id &&
          (current.status === "running" || turnActiveRef.current);
        if (!running) {
          markTurnActive(false);
          setLive(emptyLiveTurn());
        }
        try {
          if (createdThisSubmit) {
            // `client.subscribe` does not wait for the server ack. The turn
            // emits events during `chat.send`, so the ack has to land first.
            await client.request("subscribe", { topic: `chat:${id}` });
          }
          if (running) {
            const steered = await client.request("chat.steer", {
              chatId: id,
              text: payload.text,
            });
            appendOptimistic({
              id: steered.messageId,
              seq: nextSeq(messagesRef.current),
              role: "user",
              text: payload.text,
              state: steered.delivery === "queued" ? "queued" : "sent",
              createdAt: new Date().toISOString(),
            });
          } else {
            if (
              payload.provider !== null &&
              payload.provider !== current?.provider
            ) {
              // The sidebar lists the providers each thread has used.
              switchedProvider = true;
            }
            const sent = await client.request("chat.send", {
              chatId: id,
              text: payload.text,
              ...(payload.provider === null
                ? {}
                : {
                    provider: payload.provider,
                    ...(payload.model === null ? {} : { model: payload.model }),
                    ...(payload.effort === null
                      ? {}
                      : { effort: payload.effort }),
                  }),
            });
            appendOptimistic({
              id: sent.messageId,
              seq: nextSeq(messagesRef.current),
              role: "user",
              text: payload.text,
              state: "sent",
              createdAt: new Date().toISOString(),
            });
          }
          setUncertainSend(false);
          if (switchedProvider) {
            notifyChatsChanged();
          }
          await fetchPage(id, null, generationRef.current, "latest");
          return true;
        } catch (err: unknown) {
          if (isUncertainTransportError(err)) {
            setUncertainSend(true);
            return false;
          }
          setError(mapKerndErrorToI18nKey(err));
          return false;
        }
      } finally {
        setSending(false);
      }
    },
    [
      appendOptimistic,
      client,
      fetchPage,
      markTurnActive,
      projectId,
      workspaceId,
    ],
  );

  const respond = useCallback(
    async (requestId: string, decision: "allow" | "deny") => {
      const id = chatIdRef.current;
      if (id === null) {
        return;
      }
      setRespondingId(requestId);
      setError(null);
      try {
        await client.request("chat.respond", {
          chatId: id,
          requestId,
          decision,
        });
        setLive((current) =>
          markPermissionDecision(current, requestId, decision),
        );
      } catch (err: unknown) {
        setLive((current) => markPermissionError(current, requestId));
        if (!isUncertainTransportError(err)) {
          setError(mapKerndErrorToI18nKey(err));
        } else {
          setUncertainSend(true);
        }
      } finally {
        setRespondingId((current) => (current === requestId ? null : current));
      }
    },
    [client],
  );

  const interrupt = useCallback(async () => {
    const id = chatIdRef.current;
    if (id === null) {
      return;
    }
    setInterrupting(true);
    setError(null);
    try {
      await client.request("chat.interrupt", { chatId: id });
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    } finally {
      setInterrupting(false);
    }
  }, [client]);

  const startNewChat = useCallback(() => {
    requestChatHistoryReset();
    setActiveChatId(null);
  }, []);

  return {
    chat,
    messages,
    live,
    loading,
    loadingOlder,
    sending,
    interrupting,
    respondingId,
    error,
    uncertainSend,
    staleLive,
    turnActive,
    nextBeforeSeq,
    loadOlder,
    submit,
    respond,
    interrupt,
    startNewChat,
  };
}
