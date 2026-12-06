import { useEffect } from "react";
import { Badge, Button } from "ui";
import { useI18n } from "../i18n";
import { useProviders, useWorkspace } from "../kernd-data";
import { ChatActivity } from "./ChatActivity";
import { ChatHistory } from "./ChatHistory";
import { Composer, type LockedChatConfig } from "./Composer";
import { useChatSession } from "./use-chat-session";

export interface ChatViewProps {
  workspaceId: string;
}

function statusKey(status: "idle" | "running" | "archived" | null) {
  if (status === "running") {
    return "chat.status.running" as const;
  }
  if (status === "archived") {
    return "chat.status.archived" as const;
  }
  return "chat.status.idle" as const;
}

export function ChatView({ workspaceId }: ChatViewProps) {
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
  const locked: LockedChatConfig | null =
    session.chat === null
      ? null
      : {
          provider: session.chat.provider,
          model: session.chat.model ?? null,
          repoId: session.chat.repoId ?? null,
          permission: session.chat.permission,
        };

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
      <header className="flex items-center justify-between gap-[var(--kern-space-3)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
        <div className="flex min-w-0 items-center gap-[var(--kern-space-2)]">
          <h2 className="truncate text-[length:var(--kern-font-size-md)] font-semibold">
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
          <Button
            size="sm"
            variant="secondary"
            data-testid="chat-new-button"
            onClick={session.startNewChat}
          >
            {t("chat.header.newChat")}
          </Button>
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
      <ChatActivity
        live={live}
        respondingId={session.respondingId}
        onRespond={(requestId, decision: "allow" | "deny") =>
          void session.respond(requestId, decision)
        }
      />
      <Composer
        providers={providers.data ?? []}
        repositories={(workspace.data?.repositories ?? []).map((repo) => ({
          id: repo.id,
          name: repo.name,
        }))}
        lockedConfig={locked}
        running={running}
        disabled={archived}
        sending={session.sending}
        onSubmit={session.submit}
        onStartNewChat={session.startNewChat}
      />
    </div>
  );
}
