import { ArrowLeft, Folder, ListTodo, PanelRight, X } from "lucide-react";
import type {
  HumanTaskItem,
  ProjectInfo,
  ProviderInfo,
  ThreadInfo,
  WorkspaceSummary,
} from "protocol-ts";
import {
  type CSSProperties,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { Badge, Button, Select, Toggle } from "ui";
import { ChatActivity } from "../chat/ChatActivity";
import { ChatHistory } from "../chat/ChatHistory";
import {
  CONTEXT_SELECT,
  Composer,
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
import { useBacklog, useProviders, useWorkspace } from "../kernd-data";
import { useChatChanges } from "../kernd-data/use-chat-changes";
import {
  boardOpenStore,
  sessionDetailsOpenStore,
  sessionPanelFullscreenStore,
  sessionPanelOpenStore,
  sessionPanelWidthStore,
} from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import { BacklogCard } from "./BacklogCard";
import { BoardPage } from "./BoardPage";
import { HomeWork } from "./HomeWork";
import { PlanEarlierCard } from "./PlanEarlierCard";
import { PlanPage, SessionSubpage } from "./PlanPage";
import { PlanStepBar } from "./PlanStepBar";
import { type PlanPart, planAnchors } from "./plan-anchors";
import { SessionBoard } from "./SessionBoard";
import { SessionPanel } from "./SessionPanel";
import { SessionSummaryCard } from "./SessionSummaryCard";
import { StarterSuggestions } from "./StarterSuggestions";
import { WorkflowCard } from "./WorkflowCard";

export interface ThreadViewProps {
  workspace: WorkspaceSummary;
  projects: readonly ProjectInfo[];
  threads: readonly ThreadInfo[];
  /** The open thread, once `kernd` lists it. `null` in a new one. */
  thread: ThreadInfo | null;
  /** The selected task, if any. */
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
/** Width the chat leaves free for the summary card, plus its margin. */
const SUMMARY_GUTTER = "19rem";
/** Width of the drag handle between the chat and the side panel. */
const PANEL_SEPARATOR = 4;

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
  const changes = useChatChanges(
    session.chat?.id ?? null,
    `${live.turnId ?? ""}:${live.clock?.state ?? ""}:${live.files.length}`,
  );
  const showInterrupt =
    session.chat !== null &&
    !archived &&
    (running ||
      live.draftText.length > 0 ||
      live.permissions.some((permission) => permission.decision === null));

  const asksPermission = live.permissions.some(
    (permission) => permission.decision === null,
  );
  const renderHistory = (footer: ReactNode) => (
    <ChatHistory
      footer={footer}
      afterMessage={planInserts}
      messages={session.messages}
      loading={session.loading}
      loadingOlder={session.loadingOlder}
      nextBeforeSeq={session.nextBeforeSeq}
      loadOlder={session.loadOlder}
      finishedTurn={live.clock?.state === "finished" ? live : null}
      changes={changes}
      onChoose={
        running || archived
          ? null
          : (option) =>
              void session.submit({
                text: option,
                provider: chatProvider,
                model: chatModel,
                effort: chatEffort,
                repoId: chatRepoId,
                permission: chatPermission ?? "read_only",
              })
      }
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

  const taskCount = thread?.features.length ?? 0;
  const [planOpenFor, setPlanOpenFor] = useState<string | null>(null);
  const [planSlot, setPlanSlot] = useState<HTMLDivElement | null>(null);
  const planOpen = threadId !== null && planOpenFor === threadId;
  const [planPageFor, setPlanPageFor] = useState<string | null>(null);
  const planVersions = useBacklog(
    thread?.chatId != null ? threadId : null,
    running,
  ).state?.versions;
  const anchors = useMemo(
    () =>
      planVersions === undefined
        ? null
        : planAnchors(planVersions, session.messages),
    [planVersions, session.messages],
  );
  const planPageOpen = threadId !== null && planPageFor === threadId;
  const [boardPageFor, setBoardPageFor] = useState<string | null>(null);
  const boardPageOpen = threadId !== null && boardPageFor === threadId;
  // The task open from the board page shows beside it, not instead of it.
  const [boardTaskId, setBoardTaskId] = useState<string | null>(null);
  // A task that was just created has no known session for a moment.
  const sessionKnown = taskId === null || thread !== null;
  const hasChat =
    taskId === null ||
    thread?.chatId != null ||
    (thread === null && session.chat !== null);
  // With a chat the board is there from the first task, also when there is
  // only one. A task without a chat has nothing to show beside it.
  const several = hasChat ? taskCount >= 1 : taskCount > 1;
  const boardOpen = usePersistedStore(boardOpenStore);
  const sessionPanelOpen = usePersistedStore(sessionPanelOpenStore);
  const detailsOpen = usePersistedStore(sessionDetailsOpenStore);

  // Every session opens with its details showing and the side panel closed;
  // what the user does with them lasts until they switch to another session.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the effect resets on a session change, so it depends on the id without reading it
  useEffect(() => {
    sessionDetailsOpenStore.set(true);
    sessionPanelOpenStore.set(false);
    sessionPanelFullscreenStore.set(false);
  }, [threadId]);
  const panelWidth = usePersistedStore(sessionPanelWidthStore);
  const fullscreenStored = usePersistedStore(sessionPanelFullscreenStore);
  const panelFullscreen = fullscreenStored && sessionPanelOpen;
  // Closing the panel leaves the full view, so it reopens beside the chat.
  useEffect(() => {
    if (!sessionPanelOpen) {
      sessionPanelFullscreenStore.set(false);
    }
  }, [sessionPanelOpen]);
  const [inlineTask, setInlineTask] = useState<HTMLDivElement | null>(null);
  const [closedTaskId, setClosedTaskId] = useState<string | null>(null);
  const showTask = taskId !== null && (!hasChat || taskId !== closedTaskId);

  const board =
    several && boardOpen && threadId !== null ? (
      <SessionBoard
        key={threadId}
        threadId={threadId}
        openTaskId={taskId}
        repositories={workspace.data?.repositories ?? []}
        onOpenFeature={(featureId) => {
          setClosedTaskId(null);
          onOpenFeature(featureId);
        }}
        onOpenLarge={() => setBoardPageFor(threadId)}
      />
    ) : null;

  function renderTask(content: ReactNode, compact: boolean) {
    if (!hasChat) {
      return (
        <div
          data-testid="task-thread"
          className="min-h-0 flex-1 overflow-y-auto"
        >
          {content}
        </div>
      );
    }
    if (compact && inlineTask !== null) {
      return (
        <>
          {createPortal(content, inlineTask)}
          {board}
        </>
      );
    }
    return (
      <aside
        aria-label={t("session.task.details")}
        data-testid="task-thread"
        className="flex h-full w-2/5 max-w-md shrink-0 flex-col border-l border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
      >
        <header className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-4)]">
          {several ? (
            <Button
              size="sm"
              variant="ghost"
              data-testid="session-back-to-chat"
              onClick={() => {
                boardOpenStore.set(true);
                onShowChat();
              }}
            >
              <ArrowLeft aria-hidden size={14} strokeWidth={1.75} />
              {t("board.title")}
            </Button>
          ) : (
            <h2 className="text-[length:var(--kern-font-size-sm)] font-medium">
              {t("session.task.details")}
            </h2>
          )}
          <Button
            size="sm"
            variant="ghost"
            aria-label={t("session.task.hide")}
            onClick={() => setClosedTaskId(taskId)}
          >
            <X aria-hidden size={16} strokeWidth={1.75} />
          </Button>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto [overflow-wrap:anywhere]">
          {content}
        </div>
      </aside>
    );
  }

  const task = showTask ? (
    <FeatureFocusView
      key={taskId}
      featureId={taskId}
      projectRepoIds={project?.repoIds ?? null}
      renderLayout={renderTask}
      inSessionPanel={hasChat}
      onSplit={
        thread?.chatId != null
          ? async () => {
              await getKerndClient().request("thread.backlog_message", {
                threadId: thread.id,
                splitFeatureId: taskId,
              });
              setClosedTaskId(null);
              onShowChat();
            }
          : undefined
      }
    />
  ) : null;

  const firstTask = (thread?.features.length ?? 0) === 0;
  const threadHasChat = thread?.chatId != null;
  const taskCreated = useCallback(
    (featureId: string) => {
      if (firstTask) {
        setClosedTaskId(null);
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

  const planCard = (part: PlanPart) =>
    threadId !== null && thread?.chatId != null ? (
      <BacklogCard
        key={`${part}-${threadId}`}
        part={part}
        threadId={threadId}
        panelOpen={planOpen}
        panelSlot={planSlot}
        onOpenPanel={() => {
          setClosedTaskId(taskId);
          setPlanOpenFor(threadId);
        }}
        onClosePanel={() => setPlanOpenFor(null)}
        onOpenLarge={() => {
          setPlanOpenFor(null);
          setPlanPageFor(threadId);
        }}
        chatRunning={running}
        onOpenFeature={onOpenFeature}
        onOpenBoard={() => setBoardPageFor(threadId)}
      />
    ) : null;
  // The Technical Plan is written for the workflow the user confirmed: it
  // reads right under it.
  const technicalPlan =
    threadId !== null && thread?.chatId != null ? (
      <>
        <WorkflowCard
          key={`workflow-${threadId}`}
          threadId={threadId}
          chatRunning={running}
        />
        {planCard("technical")}
      </>
    ) : null;
  // The plans in their place in the conversation: earlier ones as one line,
  // the ones that hold now in full, each after the message it followed.
  const planInserts = new Map<string, ReactNode>();
  for (const message of session.messages) {
    const earlier = anchors?.earlier.get(message.id) ?? [];
    const features =
      anchors?.current.features === message.id ? planCard("features") : null;
    const technical =
      anchors?.current.technical === message.id ? technicalPlan : null;
    if (earlier.length > 0 || features !== null || technical !== null) {
      planInserts.set(
        message.id,
        <div className="mx-auto w-full max-w-3xl px-[var(--kern-space-6)] py-[var(--kern-space-2)]">
          {earlier.map((version) => (
            <PlanEarlierCard key={version.version} backlog={version} />
          ))}
          {features}
          {technical}
        </div>,
      );
    }
  }

  // One tree for the home, the chat and the task: the composer keeps its place
  // in it, so what the user wrote survives going from one to another.
  const [summaryVisible, setSummaryVisible] = useState(false);
  const summaryEligible =
    detailsOpen &&
    hasChat &&
    threadId !== null &&
    !panelFullscreen &&
    !showTask &&
    !planOpen;
  const summaryOpen = summaryEligible && summaryVisible;
  // With the side panel open the chat is narrow already, so the card covers it.
  const reserveSummarySpace = summaryOpen && !sessionPanelOpen;
  const chatView = (
    <div
      className="relative flex h-full min-h-0"
      style={
        reserveSummarySpace
          ? ({ "--kern-chat-gutter": SUMMARY_GUTTER } as CSSProperties)
          : undefined
      }
    >
      <div
        data-testid="chat-view"
        data-chat-id={session.chat?.id ?? ""}
        // With the side panel open the card floats over the chat, so working
        // in the chat puts it away. The header keeps its own toggle.
        onPointerDownCapture={(event) => {
          if (
            sessionPanelOpen &&
            !(event.target instanceof Element && event.target.closest("header"))
          ) {
            sessionDetailsOpenStore.set(false);
          }
        }}
        className={`flex h-full min-h-0 min-w-0 flex-1 flex-col ${isNew ? "overflow-y-auto" : ""} ${panelFullscreen ? "hidden" : ""}`}
      >
        {!isNew && (hasChat || several) ? (
          <header className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-3)] border-b border-[var(--kern-color-border)] pl-[var(--kern-space-6)] pr-[var(--kern-space-3)]">
            <div className="flex min-w-0 items-center gap-[var(--kern-space-3)]">
              {project !== null ? (
                <>
                  <button
                    type="button"
                    onClick={onNewThread}
                    title={t("project.newThreadIn", { name: project.name })}
                    className="kern-focus-ring max-w-48 shrink-0 cursor-pointer truncate rounded-[var(--kern-radius-sm)] text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)] transition-colors hover:text-[var(--kern-color-text)]"
                  >
                    {project.name}
                  </button>
                  <span
                    aria-hidden
                    className="-mx-[var(--kern-space-1)] text-[var(--kern-color-text-muted)]"
                  >
                    /
                  </span>
                </>
              ) : null}
              <h2 className="truncate text-[length:var(--kern-font-size-md)] font-medium">
                {thread?.title ?? session.chat?.title ?? t("chat.loading")}
              </h2>
              {hasChat &&
              (asksPermission ||
                running ||
                session.chat?.status === "archived") ? (
                <Badge
                  data-testid="chat-status-badge"
                  tone={
                    asksPermission ? "warning" : running ? "info" : "neutral"
                  }
                >
                  {asksPermission
                    ? t("feature.waitsForYou")
                    : t(statusKey(session.chat?.status ?? null))}
                </Badge>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center gap-[var(--kern-space-2)]">
              {interruptButton}
              {hasChat && threadId !== null ? (
                <>
                  <Toggle
                    aria-label={t(
                      detailsOpen
                        ? "session.details.hide"
                        : "session.details.show",
                    )}
                    title={t(
                      detailsOpen
                        ? "session.details.hide"
                        : "session.details.show",
                    )}
                    data-testid="session-details-toggle"
                    pressed={detailsOpen}
                    onPressedChange={(open) =>
                      sessionDetailsOpenStore.set(open)
                    }
                    className="h-8 w-8 px-0!"
                  >
                    <ListTodo aria-hidden size={18} strokeWidth={1.75} />
                  </Toggle>
                  {sessionPanelOpen ? null : (
                    <Toggle
                      aria-label={t(
                        sessionPanelOpen
                          ? "session.panel.close"
                          : "session.panel.open",
                      )}
                      title={t(
                        sessionPanelOpen
                          ? "session.panel.close"
                          : "session.panel.open",
                      )}
                      data-testid="session-panel-toggle"
                      pressed={sessionPanelOpen}
                      onPressedChange={(open) =>
                        sessionPanelOpenStore.set(open)
                      }
                      className="h-8 w-8 px-0!"
                    >
                      <PanelRight aria-hidden size={18} strokeWidth={1.75} />
                    </Toggle>
                  )}
                </>
              ) : null}
            </div>
          </header>
        ) : null}

        {isNew ? (
          <div className="mx-auto mt-auto flex w-full max-w-3xl flex-col items-center gap-[var(--kern-space-2)] px-[var(--kern-space-6)] pb-[var(--kern-space-5)] pt-[var(--kern-space-8)] text-center">
            <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium">
              {t("home.heading")}
            </h2>
            <StarterSuggestions />
          </div>
        ) : hasChat ? (
          renderHistory(
            <div className="mx-auto w-full max-w-3xl px-[var(--kern-space-6)] pb-[var(--kern-space-4)]">
              {activity}
              {anchors?.current.features == null ? planCard("features") : null}
              {anchors?.current.technical == null ? technicalPlan : null}
              <div ref={setInlineTask} />
            </div>,
          )
        ) : (
          task
        )}
        <div
          data-testid="session-composer"
          className="pointer-events-none relative z-10 -mt-[var(--kern-space-6)] shrink-0 pr-[var(--kern-chat-gutter,0px)]"
        >
          <div className="pointer-events-auto">
            {chatNotices}
            {threadId !== null && thread?.chatId != null && !archived ? (
              <PlanStepBar
                key={`plan-step-${threadId}`}
                threadId={threadId}
                chatRunning={running}
              />
            ) : null}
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
              onSubmit={session.submit}
              onCreateTask={submitTask}
              onResolveUncertainTask={resolveUncertainTask}
              onOpenFeature={onOpenFeature}
              onTaskCreated={taskCreated}
              canChat={hasChat}
            />
          </div>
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
      {hasChat && !boardPageOpen ? task : null}
      {summaryEligible && threadId !== null ? (
        <SessionSummaryCard
          threadId={threadId}
          repoName={project?.name ?? null}
          changes={changes}
          chatRunning={running}
          rightOffset={sessionPanelOpen ? panelWidth + PANEL_SEPARATOR : 0}
          onVisibleChange={setSummaryVisible}
        />
      ) : null}
      {sessionPanelOpen && hasChat && threadId !== null ? (
        <SessionPanel
          workspaceId={workspaceId}
          threadId={threadId}
          chatRunning={running}
          projectId={project?.id ?? null}
          projectRepoIds={project?.repoIds ?? null}
          openTaskId={taskId}
          repositories={workspace.data?.repositories ?? []}
          onOpenFeature={(featureId) => {
            setClosedTaskId(null);
            onOpenFeature(featureId);
          }}
          planChat={
            archived
              ? undefined
              : {
                  messages: session.messages,
                  running,
                  send: (text) =>
                    session.submit({
                      text,
                      provider: chatProvider,
                      model: chatModel,
                      effort: chatEffort,
                      repoId: chatRepoId,
                      permission: chatPermission ?? "read_only",
                    }),
                }
          }
        />
      ) : planOpen && (!showTask || !hasChat) ? (
        <aside
          aria-label={t("backlog.title")}
          data-testid="plan-panel"
          className="flex h-full w-2/5 max-w-lg shrink-0 flex-col border-l border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
        >
          <header className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-4)]">
            <h2 className="text-[length:var(--kern-font-size-sm)] font-medium">
              {t("backlog.title")}
            </h2>
            <Button
              size="sm"
              variant="ghost"
              aria-label={t("plan.close")}
              onClick={() => setPlanOpenFor(null)}
            >
              <X aria-hidden size={16} strokeWidth={1.75} />
            </Button>
          </header>
          <div
            ref={setPlanSlot}
            className="min-h-0 flex-1 overflow-y-auto p-[var(--kern-space-4)] [overflow-wrap:anywhere]"
          />
        </aside>
      ) : !showTask || !hasChat ? (
        board
      ) : null}
    </div>
  );

  // The chat stays mounted behind the page, so the draft and the stream survive.
  return (
    <>
      <div className={planPageOpen || boardPageOpen ? "hidden" : "contents"}>
        {chatView}
      </div>
      {planPageOpen && threadId !== null ? (
        <SessionSubpage
          projectName={project?.name ?? null}
          threadTitle={
            thread?.title ?? session.chat?.title ?? t("chat.loading")
          }
          pageTitle={t("plan.page")}
          onBack={() => setPlanPageFor(null)}
          onProject={onNewThread}
        >
          <PlanPage
            threadId={threadId}
            chatRunning={running}
            onConfirmed={() => setPlanPageFor(null)}
          />
        </SessionSubpage>
      ) : null}
      {boardPageOpen && threadId !== null ? (
        <SessionSubpage
          wide
          projectName={project?.name ?? null}
          threadTitle={
            thread?.title ?? session.chat?.title ?? t("chat.loading")
          }
          pageTitle={t("board.page")}
          onBack={() => {
            setBoardTaskId(null);
            setBoardPageFor(null);
          }}
          onProject={onNewThread}
          aside={
            boardTaskId !== null ? (
              <FeatureFocusView
                key={boardTaskId}
                featureId={boardTaskId}
                projectRepoIds={project?.repoIds ?? null}
                inSessionPanel
                renderLayout={(content) => (
                  <aside
                    aria-label={t("session.task.details")}
                    data-testid="board-page-task"
                    className="flex h-full w-[28rem] max-w-[45%] shrink-0 flex-col border-l border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
                  >
                    <header className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-4)]">
                      <h2 className="text-[length:var(--kern-font-size-sm)] font-medium">
                        {t("session.task.details")}
                      </h2>
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={t("session.task.hide")}
                        onClick={() => setBoardTaskId(null)}
                      >
                        <X aria-hidden size={16} strokeWidth={1.75} />
                      </Button>
                    </header>
                    <div className="min-h-0 flex-1 overflow-y-auto [overflow-wrap:anywhere]">
                      {content}
                    </div>
                  </aside>
                )}
              />
            ) : null
          }
        >
          <BoardPage
            threadId={threadId}
            openTaskId={boardTaskId}
            repositories={workspace.data?.repositories ?? []}
            onOpenFeature={(featureId) => {
              setBoardTaskId(featureId);
              // The diff and files of the right panel follow the open task.
              onOpenFeature(featureId);
            }}
          />
        </SessionSubpage>
      ) : null}
    </>
  );
}
