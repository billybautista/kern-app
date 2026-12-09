import { ArrowLeft, Folder, SquareKanban } from "lucide-react";
import type {
  HumanTaskItem,
  ProjectInfo,
  ProviderInfo,
  ThreadInfo,
  WorkspaceSummary,
} from "protocol-ts";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Badge, Button, Select } from "ui";
import { ChatActivity } from "../chat/ChatActivity";
import { ChatHistory } from "../chat/ChatHistory";
import {
  CONTEXT_SELECT,
  Composer,
  type ComposerSubmit,
  type LockedChatConfig,
} from "../chat/Composer";
import {
  createTask,
  lookupUncertainTasks,
  type TaskCreateInput,
  type UncertainTaskMatch,
} from "../chat/create-task";
import { useChatSession } from "../chat/use-chat-session";
import { FeatureFocusView } from "../features/FeatureFocusView";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useProviders, useWorkspace } from "../kernd-data";
import { boardOpenStore } from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import { BacklogCard } from "./BacklogCard";
import { HomeWork } from "./HomeWork";
import { SessionBoard } from "./SessionBoard";

export interface ThreadViewProps {
  workspace: WorkspaceSummary;
  projects: readonly ProjectInfo[];
  threads: readonly ThreadInfo[];
  /** The open thread, once `kernd` lists it. `null` in a new one. */
  thread: ThreadInfo | null;
  /** The task on screen. `null` shows the chat. */
  taskId: string | null;
  /** Nothing open: the home, which is a thread waiting for its first message. */
  isNew: boolean;
  /** Project of a new thread. `null` is General. */
  newThreadProjectId: string | null;
  inboxTasks: readonly HumanTaskItem[];
  onChooseProject: (projectId: string) => void;
  onNewThread: () => void;
  onShowChat: () => void;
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

/**
 * The home and every thread. They are one component so the first message and
 * its draft survive the moment the new conversation gets its id.
 */
export function ThreadView({
  workspace: summary,
  projects,
  threads,
  thread,
  taskId,
  isNew,
  newThreadProjectId,
  inboxTasks,
  onChooseProject,
  onNewThread,
  onShowChat,
  onOpenFeature,
}: ThreadViewProps) {
  const { t } = useI18n();
  const workspaceId = summary.id;
  const providers = useProviders();
  const workspace = useWorkspace(workspaceId);
  const session = useChatSession(workspaceId, newThreadProjectId);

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
  const chatEffort = session.chat?.effort ?? null;
  const chatRepoId = session.chat?.repoId ?? null;
  const chatPermission = session.chat?.permission ?? null;
  const locked = useMemo<LockedChatConfig | null>(() => {
    if (chatProvider === null || chatPermission === null) {
      return null;
    }
    return {
      provider: chatProvider,
      model: chatModel,
      effort: chatEffort,
      repoId: chatRepoId,
      permission: chatPermission,
    };
  }, [chatEffort, chatModel, chatPermission, chatProvider, chatRepoId]);
  const projectId = isNew ? newThreadProjectId : (thread?.projectId ?? null);
  const project =
    projects.find((item) =>
      projectId === null ? item.isGeneral : item.id === projectId,
    ) ?? null;
  const repositories = useMemo(
    () =>
      (workspace.data?.repositories ?? [])
        .filter((repo) => project?.repoIds.includes(repo.id))
        .map((repo) => ({ id: repo.id, name: repo.name })),
    [project?.repoIds, workspace.data?.repositories],
  );
  const threadId = thread?.id ?? null;
  const submitTask = useCallback(
    async (input: TaskCreateInput, signal?: AbortSignal) =>
      createTask(
        getKerndClient(),
        {
          workspaceId,
          threadId: isNew ? null : threadId,
          projectId: newThreadProjectId,
        },
        input,
        { ...(signal !== undefined ? { signal } : {}) },
      ),
    [isNew, newThreadProjectId, threadId, workspaceId],
  );
  const resolveUncertainTask = useCallback(
    (title: string, onResolved: (matches: UncertainTaskMatch[]) => void) => {
      const client = getKerndClient();
      let cancelled = false;
      const run = async () => {
        const matches = await lookupUncertainTasks(client, workspaceId, title);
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

  const asksPermission = live.permissions.some(
    (permission) => permission.decision === null,
  );
  const history = (
    <ChatHistory
      messages={session.messages}
      loading={session.loading}
      loadingOlder={session.loadingOlder}
      nextBeforeSeq={session.nextBeforeSeq}
      loadOlder={session.loadOlder}
    />
  );
  const activity = (
    <ChatActivity
      live={live}
      respondingId={session.respondingId}
      onRespond={(requestId, decision) =>
        void session.respond(requestId, decision)
      }
    />
  );
  const interruptButton = showInterrupt ? (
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
  ) : null;

  const several = (thread?.features.length ?? 0) > 1;
  // A task that was just created has no known session for a moment.
  const sessionKnown = taskId === null || thread !== null;
  const hasChat = taskId === null || thread === null || thread.chatId != null;
  const boardOpen = usePersistedStore(boardOpenStore);
  const [conversationOpen, setConversationOpen] = useState<{
    threadId: string | null;
    open: boolean;
  } | null>(null);
  const conversationRef = useRef<HTMLElement | null>(null);
  const showConversation =
    conversationOpen !== null && conversationOpen.threadId === threadId
      ? conversationOpen.open
      : running || asksPermission;

  // Stable, so the composer does not render again with each word of the agent.
  const submit = session.submit;
  const submitMessage = useCallback(
    async (payload: ComposerSubmit): Promise<boolean> => {
      const accepted = await submit(payload);
      if (accepted && taskId !== null) {
        // The answer must be on screen, and stay there when the agent ends.
        setConversationOpen({ threadId, open: true });
        conversationRef.current?.scrollIntoView?.({ block: "start" });
      }
      return accepted;
    },
    [submit, taskId, threadId],
  );
  const firstTask = (thread?.features.length ?? 0) === 0;
  const threadHasChat = thread?.chatId != null;
  const taskCreated = useCallback(
    (featureId: string) => {
      if (firstTask) {
        onOpenFeature(featureId);
      } else if (threadHasChat) {
        onShowChat();
      }
    },
    [firstTask, onOpenFeature, onShowChat, threadHasChat],
  );

  const chatNotices = (
    <>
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
    </>
  );

  // One tree for the home, the chat and the task: the composer keeps its place
  // in it, so what the user wrote survives going from one to another.
  return (
    <div className="flex h-full min-h-0">
      <div
        data-testid="chat-view"
        data-chat-id={session.chat?.id ?? ""}
        className={`flex h-full min-h-0 min-w-0 flex-1 flex-col ${isNew ? "overflow-y-auto" : ""}`}
      >
        {isNew || (taskId !== null && !several) ? null : (
          <header className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-3)] border-b border-[var(--kern-color-border)] pl-[var(--kern-space-6)] pr-[var(--kern-space-3)]">
            <div className="flex min-w-0 items-center gap-[var(--kern-space-3)]">
              {taskId !== null && hasChat ? (
                <Button
                  size="sm"
                  variant="ghost"
                  className="-ml-[var(--kern-space-2)] shrink-0"
                  data-testid="session-back-to-chat"
                  onClick={onShowChat}
                >
                  <ArrowLeft aria-hidden size={14} strokeWidth={1.75} />
                  {t("session.backToChat")}
                </Button>
              ) : null}
              <h2 className="truncate text-[length:var(--kern-font-size-md)] font-medium">
                {thread?.title ?? session.chat?.title ?? t("chat.loading")}
              </h2>
              {taskId !== null && asksPermission ? (
                <Badge tone="warning">{t("feature.waitsForYou")}</Badge>
              ) : null}
              {taskId === null ? (
                <Badge
                  data-testid="chat-status-badge"
                  tone={running ? "info" : "neutral"}
                >
                  {t(statusKey(session.chat?.status ?? null))}
                </Badge>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center gap-[var(--kern-space-2)]">
              {taskId === null ? interruptButton : null}
              {several && !boardOpen ? (
                <Button
                  size="sm"
                  variant="ghost"
                  data-testid="session-board-open"
                  onClick={() => boardOpenStore.set(true)}
                >
                  <SquareKanban aria-hidden size={14} strokeWidth={1.75} />
                  {t("board.open")}
                </Button>
              ) : null}
            </div>
          </header>
        )}

        {taskId !== null ? (
          <div
            data-testid="task-thread"
            className="min-h-0 flex-1 overflow-y-auto"
          >
            <FeatureFocusView
              key={taskId}
              featureId={taskId}
              projectRepoIds={project?.repoIds ?? null}
              onSplit={
                thread?.chatId != null
                  ? async () => {
                      await getKerndClient().request("thread.backlog_message", {
                        threadId: thread.id,
                        splitFeatureId: taskId,
                      });
                      // With several tasks they are confirmed in the conversation;
                      // with one the session stays on it and shows them below.
                      onShowChat();
                    }
                  : undefined
              }
              splitProposal={
                !several && threadId !== null && thread?.chatId != null ? (
                  <BacklogCard
                    key={threadId}
                    threadId={threadId}
                    chatRunning={running}
                    canPropose={false}
                  />
                ) : null
              }
              conversation={
                !several &&
                session.chat !== null &&
                session.chat.id === thread?.chatId ? (
                  <section
                    ref={conversationRef}
                    className="flex flex-col gap-[var(--kern-space-3)]"
                  >
                    <div>
                      <Button
                        size="sm"
                        variant="ghost"
                        className="-ml-[var(--kern-space-2)]"
                        data-testid="thread-conversation"
                        aria-expanded={showConversation}
                        onClick={() =>
                          setConversationOpen({
                            threadId,
                            open: !showConversation,
                          })
                        }
                      >
                        {showConversation
                          ? t("thread.conversation.hide")
                          : t("thread.conversation.show")}
                      </Button>
                    </div>
                    {showConversation ? (
                      <>
                        <div className="flex h-96 flex-col border-y border-[var(--kern-color-border)]">
                          {history}
                        </div>
                        {activity}
                        {interruptButton}
                      </>
                    ) : null}
                  </section>
                ) : null
              }
            />
          </div>
        ) : (
          <>
            {isNew ? (
              <div className="mx-auto mt-auto flex w-full max-w-3xl flex-col items-center gap-[var(--kern-space-2)] px-[var(--kern-space-6)] pb-[var(--kern-space-5)] pt-[var(--kern-space-8)] text-center">
                <p
                  data-testid="workspace-home-heading"
                  className="max-w-full truncate text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
                >
                  {summary.name}
                </p>
                <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium">
                  {t("home.heading")}
                </h2>
              </div>
            ) : (
              history
            )}
            <div className="mx-auto w-full max-w-3xl px-[var(--kern-space-6)]">
              {isNew ? null : activity}
              {!isNew && threadId !== null && thread?.chatId != null ? (
                <BacklogCard
                  key={threadId}
                  threadId={threadId}
                  chatRunning={running}
                  canPropose={
                    !archived &&
                    repositories.length > 0 &&
                    session.messages.length > 0
                  }
                />
              ) : null}
            </div>
          </>
        )}
        <div
          data-testid="session-composer"
          hidden={taskId !== null && several && hasChat}
        >
          {several && taskId !== null ? null : chatNotices}
          <Composer
            providers={providers.data ?? NO_PROVIDERS}
            repositories={repositories}
            lockedConfig={locked}
            running={running}
            disabled={archived || !sessionKnown}
            sending={session.sending}
            taskReady={isNew || threadId !== null}
            conversationTitle={
              session.messages.length > 0 && thread?.features.length === 0
                ? (session.chat?.title ?? null)
                : null
            }
            projectPicker={
              isNew && projects.length > 1 ? (
                <Select
                  aria-label={t("home.project")}
                  className={CONTEXT_SELECT}
                  icon={<Folder size={14} strokeWidth={1.75} />}
                  value={
                    newThreadProjectId ??
                    projects.find((project) => project.isGeneral)?.id
                  }
                  options={projects.map((project) => ({
                    value: project.id,
                    label: project.name,
                  }))}
                  onValueChange={onChooseProject}
                />
              ) : null
            }
            onSubmit={submitMessage}
            onStartNewChat={onNewThread}
            onCreateTask={submitTask}
            onResolveUncertainTask={resolveUncertainTask}
            onOpenFeature={onOpenFeature}
            onTaskCreated={taskCreated}
            canChat={hasChat}
          />
        </div>
        {isNew ? (
          <div className="mb-auto">
            <HomeWork
              threads={threads}
              projects={projects}
              inboxTasks={inboxTasks}
              onOpenFeature={onOpenFeature}
            />
          </div>
        ) : null}
      </div>
      {several && boardOpen && threadId !== null ? (
        <SessionBoard
          key={threadId}
          threadId={threadId}
          openTaskId={taskId}
          repositories={workspace.data?.repositories ?? []}
          onOpenFeature={onOpenFeature}
        />
      ) : null}
    </div>
  );
}
