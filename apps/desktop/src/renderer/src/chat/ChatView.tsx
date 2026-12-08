import type { ProviderInfo } from "protocol-ts";
import { useCallback, useEffect, useMemo } from "react";
import { Badge, Button } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useProviders, useWorkspace } from "../kernd-data";
import { ChatActivity } from "./ChatActivity";
import { ChatHistory } from "./ChatHistory";
import { Composer, type LockedChatConfig } from "./Composer";
import {
  createFeatureFromBuilder,
  lookupUncertainFeatures,
  type UncertainFeatureMatch,
} from "./create-feature";
import { useChatSession } from "./use-chat-session";

export interface ChatViewProps {
  workspaceId: string;
  onOpenFeature: (featureId: string) => void;
}

const NO_PROVIDERS: readonly ProviderInfo[] = [];

function statusKey(status: "idle" | "running" | "archived" | null) {
  if (status === "running") {
    return "chat.status.running" as const;
  }
  if (status === "archived") {
    return "chat.status.archived" as const;
  }
  return "chat.status.idle" as const;
}

export function ChatView({ workspaceId, onOpenFeature }: ChatViewProps) {
  const { t } = useI18n();
  const providers = useProviders();
  const workspace = useWorkspace(workspaceId);
  const session = useChatSession(workspaceId);

  useEffect(() => {
    const owner = session.chat?.workspaceId ?? null;
    if (owner !== null && owner !== workspaceId) {
      session.startNewChat();
    }
  }, [session.chat, session.startNewChat, workspaceId]);

  const archived = session.chat?.status === "archived";
  const running = session.chat?.status === "running" || session.turnActive;
  const chatProvider = session.chat?.provider ?? null;
  const chatModel = session.chat?.model ?? null;
  const chatRepoId = session.chat?.repoId ?? null;
  const chatPermission = session.chat?.permission ?? null;
  const locked = useMemo<LockedChatConfig | null>(() => {
    if (chatProvider === null || chatPermission === null) {
      return null;
    }
    return {
      provider: chatProvider,
      model: chatModel,
      repoId: chatRepoId,
      permission: chatPermission,
    };
  }, [chatModel, chatPermission, chatProvider, chatRepoId]);
  const repositories = useMemo(
    () =>
      (workspace.data?.repositories ?? []).map((repo) => ({
        id: repo.id,
        name: repo.name,
      })),
    [workspace.data?.repositories],
  );
  const createFeature = useCallback(
    (
      input: Parameters<typeof createFeatureFromBuilder>[2],
      signal?: AbortSignal,
    ) =>
      createFeatureFromBuilder(getKerndClient(), workspaceId, input, {
        ...(signal !== undefined ? { signal } : {}),
      }),
    [workspaceId],
  );
  const resolveUncertainFeature = useCallback(
    (title: string, onResolved: (matches: UncertainFeatureMatch[]) => void) => {
      const client = getKerndClient();
      let cancelled = false;
      const run = async () => {
        const matches = await lookupUncertainFeatures(
          client,
          workspaceId,
          title,
        );
        if (!cancelled && matches !== null) {
          onResolved(matches);
        }
      };
      if (client.getStatus() === "connected") {
        void run();
      }
      const off = client.onStatus((status) => {
        if (status === "connected") {
          void run();
        }
      });
      return () => {
        cancelled = true;
        off();
      };
    },
    [workspaceId],
  );

  const draftStored = session.messages.some(
    (message) =>
      message.role === "assistant" && message.text === session.live.draftText,
  );
  const live = draftStored ? { ...session.live, draftText: "" } : session.live;
  const showInterrupt =
    session.chat !== null &&
    !archived &&
    (running ||
      live.draftText.length > 0 ||
      live.permissions.some((permission) => permission.decision === null));

  return (
    <div
      data-testid="chat-view"
      data-chat-id={session.chat?.id ?? ""}
      className="flex h-full min-h-0 flex-col"
    >
      <header className="flex items-center justify-between gap-[var(--kern-space-3)] h-11 shrink-0 border-b border-[var(--kern-color-border)] pl-[var(--kern-space-6)] pr-[var(--kern-space-3)]">
        <div className="flex min-w-0 items-center gap-[var(--kern-space-3)]">
          <h2 className="truncate text-[length:var(--kern-font-size-md)] font-medium">
            {session.chat?.title ?? t("chat.header.untitled")}
          </h2>
          <Badge
            data-testid="chat-status-badge"
            tone={running ? "info" : "neutral"}
          >
            {t(statusKey(session.chat?.status ?? null))}
          </Badge>
        </div>
        <div className="flex items-center gap-[var(--kern-space-2)]">
          {showInterrupt ? (
            <Button
              size="sm"
              variant="danger"
              disabled={session.interrupting}
              onClick={() => void session.interrupt()}
            >
              {session.interrupting
                ? t("chat.header.interrupting")
                : t("chat.header.interrupt")}
            </Button>
          ) : null}
          {session.chat !== null ? (
            <Button
              size="sm"
              variant="secondary"
              data-testid="chat-new-button"
              onClick={session.startNewChat}
            >
              {t("chat.header.newChat")}
            </Button>
          ) : null}
        </div>
      </header>

      {session.error !== null ? (
        <p
          role="alert"
          className="px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(session.error)}
        </p>
      ) : null}
      {session.uncertainSend ? (
        <p className="px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("chat.recovery.uncertainSend")}
        </p>
      ) : null}
      {session.staleLive ? (
        <p className="px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("chat.recovery.liveUnavailable")}
        </p>
      ) : null}
      {archived ? (
        <p className="px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("chat.archived.readOnlyNotice")}
        </p>
      ) : null}

      <ChatHistory
        messages={session.messages}
        loading={session.loading}
        loadingOlder={session.loadingOlder}
        nextBeforeSeq={session.nextBeforeSeq}
        loadOlder={session.loadOlder}
      />
      <div className="mx-auto w-full max-w-3xl px-[var(--kern-space-6)]">
        <ChatActivity
          live={live}
          respondingId={session.respondingId}
          onRespond={(requestId, decision: "allow" | "deny") =>
            void session.respond(requestId, decision)
          }
        />
      </div>
      <Composer
        providers={providers.data ?? NO_PROVIDERS}
        repositories={repositories}
        lockedConfig={locked}
        running={running}
        disabled={archived}
        sending={session.sending}
        onSubmit={session.submit}
        onStartNewChat={session.startNewChat}
        onCreateFeature={createFeature}
        onResolveUncertainFeature={resolveUncertainFeature}
        onOpenFeature={onOpenFeature}
      />
    </div>
  );
}
