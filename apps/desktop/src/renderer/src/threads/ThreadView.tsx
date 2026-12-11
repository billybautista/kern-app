import {
  ArrowLeft,
  ChevronRight,
  Folder,
  ListTodo,
  PanelRight,
  X,
} from "lucide-react";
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
  useEffect,
  useMemo,
  useRef,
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
import { useChatSession } from "../chat/use-chat-session";
import { FeatureFocusView } from "../features/FeatureFocusView";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useBacklog, useProviders, useWorkspace } from "../kernd-data";
import { useChatChanges } from "../kernd-data/use-chat-changes";
import { ProjectIcon } from "../projects/ProjectIcon";
import { useWindowFullscreen } from "../shell/use-window-fullscreen";
import {
  openSessionPanel,
  sessionDetailsOpenStore,
  sessionPanelFullscreenStore,
  sessionPanelOpenStore,
  sessionPanelWidthStore,
  useSidebarCollapsed,
} from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import { BacklogCard } from "./BacklogCard";
import { HomeWork } from "./HomeWork";
import { PlanEarlierCard } from "./PlanEarlierCard";
import { type PlanPart, planAnchors } from "./plan-anchors";
import { PLAN_GROUP_FRAME } from "./plan-card-frame";
import { SessionPanel } from "./SessionPanel";
import { SessionSummaryCard } from "./SessionSummaryCard";
import { StarterSuggestions } from "./StarterSuggestions";
import { useComposerGlide } from "./use-composer-glide";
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
      onOpenFeature={onOpenFeature}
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
  const latestPlan = planVersions?.at(-1);
  const planWaiting = latestPlan !== undefined && latestPlan.approvedAt == null;
  // A task that was just created has no known session for a moment.
  const sidebarHidden = useSidebarCollapsed();
  const fullscreen = useWindowFullscreen();
  const composerRef = useRef<HTMLDivElement>(null);
  useComposerGlide(composerRef, isNew);
  const sessionKnown = taskId === null || thread !== null;
  const hasChat =
    taskId === null ||
    thread?.chatId != null ||
    (thread === null && session.chat !== null);
  // With a chat the board is there from the first task, also when there is
  // only one. A task without a chat has nothing to show beside it.
  const several = hasChat ? taskCount >= 1 : taskCount > 1;
  const sessionPanelOpen = usePersistedStore(sessionPanelOpenStore);
  const detailsOpen = usePersistedStore(sessionDetailsOpenStore);

  // Every session opens with the chat alone: its details (the header button
  // shows them) and the side panel closed. What the user does with them lasts
  // until they switch to another session.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the effect resets on a session change, so it depends on the id without reading it
  useEffect(() => {
    sessionDetailsOpenStore.set(false);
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
  // Beside the chat a task opens in the panel, in the board's place: the
  // window never holds more than the sidebar, the chat and one panel.
  const [panelTaskSlot, setPanelTaskSlot] = useState<HTMLElement | null>(null);
  const taskInPanel = hasChat && !panelFullscreen;
  useEffect(() => {
    if (taskId !== null && taskInPanel) {
      openSessionPanel("tasks");
    }
  }, [taskId, taskInPanel]);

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
    if (taskInPanel) {
      return panelTaskSlot === null
        ? null
        : createPortal(content, panelTaskSlot);
    }
    if (compact && inlineTask !== null) {
      return createPortal(content, inlineTask);
    }
    return (
      <aside
        aria-label={t("session.task.details")}
        data-testid="task-thread"
        className="flex h-full w-2/5 max-w-md shrink-0 flex-col border-l border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
      >
        <header className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-2)]  px-[var(--kern-space-4)]">
          {several ? (
            <Button
              size="sm"
              variant="ghost"
              data-testid="session-back-to-chat"
              onClick={onShowChat}
            >
              <ArrowLeft aria-hidden size={14} strokeWidth={1.75} />
              {t("session.task.backToChat")}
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
      onOpenFeature={onOpenFeature}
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
        chatRunning={running}
        onOpenFeature={onOpenFeature}
      />
    ) : null;
  // The Technical Plan is written for the workflow the user confirmed: both
  // read as one card, the workflow on top.
  const technicalPlan =
    threadId !== null && thread?.chatId != null ? (
      <div data-testid="plan-group" className={PLAN_GROUP_FRAME}>
        <WorkflowCard
          key={`workflow-${threadId}`}
          threadId={threadId}
          chatRunning={running}
          grouped
        />
        <BacklogCard
          key={`technical-${threadId}`}
          part="technical"
          threadId={threadId}
          chatRunning={running}
          onOpenFeature={onOpenFeature}
          grouped
        />
      </div>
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
    !showTask;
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
          <header
            className={`kern-enter flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-3)] pr-[var(--kern-space-3)] ${
              sidebarHidden
                ? fullscreen
                  ? "pl-12"
                  : "pl-28"
                : "pl-[var(--kern-space-6)]"
            }`}
          >
            <div className="flex min-w-0 items-center gap-[var(--kern-space-3)]">
              {project !== null ? (
                <>
                  <button
                    type="button"
                    onClick={onNewThread}
                    title={t("project.newThreadIn", { name: project.name })}
                    className="kern-focus-ring flex max-w-48 shrink-0 cursor-pointer items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)] transition-colors hover:text-[var(--kern-color-text)]"
                  >
                    <ProjectIcon project={project} size={20} />
                    <span className="truncate">{project.name}</span>
                  </button>
                  <ChevronRight
                    aria-hidden
                    size={14}
                    strokeWidth={1.75}
                    className="-mx-[var(--kern-space-1)] shrink-0 text-[var(--kern-color-text-muted)]"
                  />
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
          ref={composerRef}
          data-testid="session-composer"
          className="pointer-events-none relative z-10 -mt-[var(--kern-space-6)] shrink-0 pr-[var(--kern-chat-gutter,0px)]"
        >
          <div className="pointer-events-auto">
            {chatNotices}
            {/* A session without a conversation only shows its task. */}
            {hasChat ? (
              <Composer
                providers={providers.data ?? NO_PROVIDERS}
                repositories={repositories}
                lockedConfig={locked}
                running={running}
                planWaiting={planWaiting}
                disabled={archived || !sessionKnown}
                sending={session.sending}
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
              />
            ) : null}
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
      {hasChat && !panelFullscreen ? task : null}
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
          task={
            showTask
              ? { slot: setPanelTaskSlot, onClose: onShowChat }
              : undefined
          }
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
      ) : null}
      {/* In full view the panel is the page: the task opens at its right. */}
      {hasChat && panelFullscreen ? task : null}
    </div>
  );

  return chatView;
}
