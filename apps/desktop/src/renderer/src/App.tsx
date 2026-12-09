import type { ThreadInfo } from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import { Button } from "ui";
import { BrowserSurface } from "./browser/BrowserSurface";
import { CommandPalette } from "./commands/CommandPalette";
import { registerCommand } from "./commands/command-registry";
import { ShortcutsDialog } from "./commands/ShortcutsDialog";
import { useGlobalShortcuts } from "./commands/use-global-shortcuts";
import { InboxView } from "./features/InboxView";
import { useI18n } from "./i18n";
import { useInbox, useThreads, useWorkspaces } from "./kernd-data";
import { WelcomeView } from "./onboarding";
import { ProjectView } from "./projects/ProjectView";
import { FilesSurface } from "./repo-view/FilesSurface";
import { RepoDiffSurface } from "./repo-view/RepoDiffSurface";
import { RightPanel } from "./shell/RightPanel";
import { Sidebar } from "./shell/Sidebar";
import { registerSurface } from "./shell/surface-registry";
import { type ShellView, TopBar } from "./shell/TopBar";
import {
  activeChatStore,
  requestChatHistoryReset,
  setActiveChatId,
  setSidebarChatFilter,
  useActiveChatId,
} from "./state/active-chat-store";
import {
  activeWorkspaceStore,
  setActiveWorkspaceId,
  useActiveWorkspaceId,
} from "./state/active-workspace-store";
import { toggleRightPanel, useRightPanelOpen } from "./state/layout-store";
import {
  setOnboardingCompleted,
  useOnboardingCompleted,
} from "./state/onboarding-store";
import {
  setThemePreference,
  toggleTheme,
  useThemeSync,
} from "./state/theme-store";
import { TerminalSurface } from "./terminal/TerminalSurface";
import { ThreadView } from "./threads/ThreadView";
import { currentTask, findOpenThread } from "./threads/thread-state";
import { CreateWorkspaceView, WorkspaceSettingsView } from "./workspaces";

/** Opens another conversation, or none, without the messages of this one. */
function switchChat(chatId: string | null): void {
  if (activeChatStore.get() !== chatId) {
    requestChatHistoryReset();
    setActiveChatId(chatId);
  }
}

export function App() {
  const { t, locale } = useI18n();
  useThemeSync();

  const platform = window.kern?.platform;
  const appVersion = window.kern?.versions.app;
  const environmentLabel =
    platform === undefined
      ? t("app.webMode")
      : appVersion === undefined
        ? platform
        : t("app.platformVersion", { platform, version: appVersion });

  const { data: workspaces, loading: workspacesLoading } = useWorkspaces();
  const storedWorkspaceId = useActiveWorkspaceId();
  const onboardingCompleted = useOnboardingCompleted();
  const rightPanelOpen = useRightPanelOpen();

  const [explicitView, setExplicitView] = useState<ShellView | null>(null);
  const [focusedFeatureId, setFocusedFeatureId] = useState<string | null>(null);
  const [focusedProjectId, setFocusedProjectId] = useState<string | null>(null);
  /** Where the home starts a session: the last project the user was in. */
  const [newThreadProjectId, setNewThreadProjectId] = useState<string | null>(
    null,
  );
  const activeChatId = useActiveChatId();

  const openFeature = useCallback((featureId: string) => {
    setFocusedFeatureId(featureId);
    setExplicitView("thread");
  }, []);
  const openThread = useCallback((thread: ThreadInfo) => {
    switchChat(thread.chatId ?? null);
    // Without a conversation to show, the session opens on its task.
    setFocusedFeatureId(
      thread.chatId == null ? (currentTask(thread)?.id ?? null) : null,
    );
    setNewThreadProjectId(thread.projectId);
    setExplicitView("thread");
  }, []);
  const openProject = useCallback((projectId: string) => {
    setFocusedProjectId(projectId);
    setExplicitView("project");
  }, []);
  const showChat = useCallback(() => setFocusedFeatureId(null), []);
  /** The home is a new session. `null` keeps the last project. */
  const openNewThread = useCallback((projectId: string | null) => {
    switchChat(null);
    setFocusedFeatureId(null);
    if (projectId !== null) {
      setNewThreadProjectId(projectId);
    }
    setExplicitView("thread");
  }, []);
  const openWorkspace = useCallback(
    (workspaceId: string) => {
      setActiveWorkspaceId(workspaceId);
      openNewThread(null);
    },
    [openNewThread],
  );
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [capturingShortcut, setCapturingShortcut] = useState(false);

  const activeWorkspace =
    workspaces.find((ws) => ws.id === storedWorkspaceId) ??
    workspaces[0] ??
    null;
  const effectiveWorkspaceId = activeWorkspace?.id ?? null;
  const inbox = useInbox(effectiveWorkspaceId);
  const work = useThreads(effectiveWorkspaceId);
  const openedThread = findOpenThread(
    work.threads,
    focusedFeatureId,
    activeChatId,
  );
  // A single task is followed in its session; with more, the user picks one.
  const taskId =
    focusedFeatureId ??
    (openedThread?.features.length === 1
      ? (openedThread.features[0]?.id ?? null)
      : null);
  // A session without a task works in its project's checkouts: those are the repos to look at.
  const sessionRepoIds =
    work.projects.find((project) => project.id === openedThread?.projectId)
      ?.repoIds ?? null;
  const focusedProject =
    work.projects.find((project) => project.id === focusedProjectId) ?? null;
  const newThreadProject =
    work.projects.find((project) => project.id === newThreadProjectId) ??
    work.projects.find((project) => !project.isGeneral) ??
    null;

  // A task opened by its id (a notification, the inbox) brings its conversation.
  const taskThread = focusedFeatureId !== null ? openedThread : null;
  useEffect(() => {
    if (taskThread !== null) {
      switchChat(taskThread.chatId ?? null);
    }
  }, [taskThread]);

  useEffect(() => {
    if (workspacesLoading || workspaces.length === 0) {
      return;
    }
    // Re-read the store so a passive effect from a stale render does not
    // overwrite a workspace selection made before passive effects flushed.
    const currentStoredId = activeWorkspaceStore.get();
    if (currentStoredId !== storedWorkspaceId) {
      return;
    }
    if (effectiveWorkspaceId !== currentStoredId) {
      setActiveWorkspaceId(effectiveWorkspaceId);
    }
  }, [
    effectiveWorkspaceId,
    storedWorkspaceId,
    workspaces.length,
    workspacesLoading,
  ]);

  const requestedView: ShellView =
    explicitView ??
    (workspaces.length === 0 && !onboardingCompleted ? "welcome" : "thread");
  const currentView: ShellView =
    requestedView === "thread" && activeChatId === null && taskId === null
      ? "workspace-home"
      : requestedView;

  useGlobalShortcuts(capturingShortcut);

  useEffect(() => {
    window.kern?.system?.setLocale(locale);
  }, [locale]);

  useEffect(() => {
    const system = window.kern?.system;
    if (system === undefined) {
      return;
    }
    const open = (target: { workspaceId: string; featureId: string }): void => {
      setActiveWorkspaceId(target.workspaceId);
      openFeature(target.featureId);
    };
    void system.consumeOpenFeature().then((target) => {
      if (target !== null) {
        open(target);
      }
    });
    return system.onOpenFeature(open);
  }, [openFeature]);

  useEffect(() => {
    const featureId = currentView === "thread" ? taskId : null;
    const cleanups = [
      registerSurface({
        id: "diff",
        titleKey: "shell.surface.diff",
        render: () => (
          <RepoDiffSurface
            workspaceId={effectiveWorkspaceId}
            featureId={featureId}
            repoIds={sessionRepoIds}
          />
        ),
      }),
      registerSurface({
        id: "files",
        titleKey: "shell.surface.files",
        render: () => (
          <FilesSurface
            workspaceId={effectiveWorkspaceId}
            featureId={featureId}
            repoIds={sessionRepoIds}
          />
        ),
      }),
      registerSurface({
        id: "browser",
        titleKey: "shell.surface.browser",
        render: () => (
          <BrowserSurface
            workspaceId={effectiveWorkspaceId}
            featureId={featureId}
          />
        ),
      }),
    ];
    return () => {
      for (const cleanup of cleanups) {
        cleanup();
      }
    };
  }, [currentView, effectiveWorkspaceId, taskId, sessionRepoIds]);

  useEffect(() => {
    return registerSurface({
      id: "terminal",
      titleKey: "shell.surface.terminal",
      render: () => (
        <TerminalSurface
          workspaceId={effectiveWorkspaceId}
          featureId={currentView === "thread" ? taskId : null}
        />
      ),
    });
  }, [currentView, effectiveWorkspaceId, taskId]);

  useEffect(() => {
    const cleanups: Array<() => void> = [
      registerCommand({
        id: "palette.open",
        titleKey: "commands.palette.open",
        section: "commands.section.general",
        defaultShortcut: "Mod+K",
        run: () => setPaletteOpen((prev) => !prev),
      }),
      registerCommand({
        id: "theme.toggle",
        titleKey: "commands.theme.toggle",
        section: "commands.section.appearance",
        run: () => toggleTheme(),
      }),
      registerCommand({
        id: "theme.dark",
        titleKey: "commands.theme.dark",
        section: "commands.section.appearance",
        run: () => setThemePreference("dark"),
      }),
      registerCommand({
        id: "theme.light",
        titleKey: "commands.theme.light",
        section: "commands.section.appearance",
        run: () => setThemePreference("light"),
      }),
      registerCommand({
        id: "theme.system",
        titleKey: "commands.theme.system",
        section: "commands.section.appearance",
        run: () => setThemePreference("system"),
      }),
      registerCommand({
        id: "rightPanel.toggle",
        titleKey: "commands.rightPanel.toggle",
        section: "commands.section.layout",
        defaultShortcut: "Mod+Backslash",
        run: () => toggleRightPanel(),
      }),
      registerCommand({
        id: "workspace.create",
        titleKey: "commands.workspace.create",
        section: "commands.section.workspaces",
        run: () => setExplicitView("workspace-create"),
      }),
      registerCommand({
        id: "workspace.settings",
        titleKey: "commands.workspace.settings",
        section: "commands.section.workspaces",
        when: () => effectiveWorkspaceId !== null,
        run: () => setExplicitView("workspace-settings"),
      }),
      registerCommand({
        id: "onboarding.open",
        titleKey: "commands.onboarding.open",
        section: "commands.section.general",
        run: () => setExplicitView("welcome"),
      }),
      registerCommand({
        id: "shortcuts.open",
        titleKey: "commands.shortcuts.open",
        section: "commands.section.general",
        run: () => setShortcutsOpen(true),
      }),
      registerCommand({
        id: "chat.new",
        titleKey: "commands.chat.new",
        section: "commands.section.chat",
        when: () => effectiveWorkspaceId !== null,
        run: () => openNewThread(null),
      }),
      registerCommand({
        id: "chat.archived",
        titleKey: "commands.chat.archived",
        section: "commands.section.chat",
        when: () => effectiveWorkspaceId !== null,
        run: () => setSidebarChatFilter("archived"),
      }),
    ];

    for (const ws of workspaces) {
      cleanups.push(
        registerCommand({
          id: `workspace.switch.${ws.id}`,
          titleKey: "commands.workspace.switch",
          titleVars: { name: ws.name },
          section: "commands.section.workspaces",
          run: () => openWorkspace(ws.id),
        }),
      );
    }

    return () => {
      for (const cleanup of cleanups) {
        cleanup();
      }
    };
  }, [effectiveWorkspaceId, openNewThread, openWorkspace, workspaces]);

  const openProjectName = work.projects.find(
    (project) => project.id === openedThread?.projectId,
  )?.name;
  const trail =
    currentView === "project" && focusedProject !== null
      ? [focusedProject.name]
      : currentView === "thread" && openedThread !== null
        ? [
            ...(openProjectName !== undefined ? [openProjectName] : []),
            openedThread.title,
          ]
        : [];

  const noWorkspace = (
    <div className="flex h-full flex-col items-center justify-center gap-[var(--kern-space-4)] p-[var(--kern-space-6)] text-center">
      <p className="text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)]">
        {t("shell.workspaceHome.noWorkspace")}
      </p>
      <Button
        variant="primary"
        onClick={() => setExplicitView("workspace-create")}
      >
        {t("onboarding.actions.createWorkspace")}
      </Button>
    </div>
  );

  function renderCenterView() {
    if (explicitView === null && workspacesLoading && workspaces.length === 0) {
      return null;
    }

    switch (currentView) {
      case "welcome":
        return (
          <WelcomeView
            onCreateWorkspace={() => setExplicitView("workspace-create")}
            onSkip={() => {
              setOnboardingCompleted(true);
              setExplicitView("thread");
            }}
          />
        );
      case "workspace-create":
        return <CreateWorkspaceView onCreated={openWorkspace} />;
      case "workspace-settings":
        return effectiveWorkspaceId !== null ? (
          <WorkspaceSettingsView
            workspaceId={effectiveWorkspaceId}
            onOpenShortcuts={() => setShortcutsOpen(true)}
          />
        ) : (
          noWorkspace
        );
      case "inbox":
        return (
          <InboxView
            inbox={inbox}
            workspaceId={effectiveWorkspaceId}
            onOpenFeature={openFeature}
          />
        );
      case "project":
        return focusedProject !== null ? (
          <ProjectView
            key={focusedProject.id}
            project={focusedProject}
            threads={work.threads}
            inboxTasks={inbox.tasks}
            onNewThread={() => openNewThread(focusedProject.id)}
            onOpenThread={openThread}
            onDeleted={() => openNewThread(null)}
          />
        ) : null;
      case "thread":
      case "workspace-home":
        return activeWorkspace !== null ? (
          <ThreadView
            key={activeWorkspace.id}
            workspace={activeWorkspace}
            projects={work.projects}
            threads={work.threads}
            thread={openedThread}
            taskId={taskId}
            isNew={currentView === "workspace-home"}
            newThreadProjectId={
              newThreadProject === null || newThreadProject.isGeneral
                ? null
                : newThreadProject.id
            }
            inboxTasks={inbox.tasks}
            onChooseProject={setNewThreadProjectId}
            onNewThread={() => openNewThread(openedThread?.projectId ?? null)}
            onShowChat={showChat}
            onOpenFeature={openFeature}
          />
        ) : (
          noWorkspace
        );
    }
  }

  return (
    <div
      data-app="Kern"
      className="flex h-full min-h-0 flex-col bg-[var(--kern-color-bg)] text-[var(--kern-color-text)]"
    >
      <div className="flex min-h-0 flex-1">
        <Sidebar
          data-testid="sidebar"
          workspaces={workspaces}
          activeWorkspaceId={effectiveWorkspaceId}
          view={currentView}
          work={work}
          openProjectId={focusedProjectId}
          openThreadId={openedThread?.id ?? null}
          environmentLabel={environmentLabel}
          onSelectWorkspace={openWorkspace}
          onCreateWorkspace={() => setExplicitView("workspace-create")}
          onOpenHome={() => openNewThread(null)}
          onOpenSettings={() => setExplicitView("workspace-settings")}
          inboxTasks={inbox.tasks}
          onOpenInbox={() => setExplicitView("inbox")}
          onOpenProject={openProject}
          onNewThread={(project) => openNewThread(project.id)}
          onOpenThread={openThread}
        />

        <div
          className={`mb-[var(--kern-space-2)] mt-[var(--kern-space-2)] flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg)] ${
            rightPanelOpen ? "" : "mr-[var(--kern-space-2)]"
          }`}
        >
          <TopBar
            activeWorkspaceName={activeWorkspace?.name ?? null}
            view={currentView}
            trail={trail}
            onOpenPalette={() => setPaletteOpen(true)}
          />

          <main
            data-testid="center-panel"
            className={`min-h-0 min-w-0 flex-1 bg-[var(--kern-color-bg)] ${
              currentView === "thread" || currentView === "workspace-home"
                ? "flex flex-col overflow-hidden"
                : "overflow-y-auto"
            }`}
          >
            {renderCenterView()}
          </main>
        </div>

        {rightPanelOpen ? <RightPanel data-testid="right-panel" /> : null}
      </div>

      <CommandPalette open={paletteOpen} onOpenChange={setPaletteOpen} />
      <ShortcutsDialog
        open={shortcutsOpen}
        onOpenChange={setShortcutsOpen}
        onCapturingChange={setCapturingShortcut}
      />
    </div>
  );
}
