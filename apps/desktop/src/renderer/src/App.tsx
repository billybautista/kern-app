import { useCallback, useEffect, useState } from "react";
import { ChatView } from "./chat/ChatView";
import { CommandPalette } from "./commands/CommandPalette";
import { registerCommand } from "./commands/command-registry";
import { ShortcutsDialog } from "./commands/ShortcutsDialog";
import { useGlobalShortcuts } from "./commands/use-global-shortcuts";
import { FeatureFocusView } from "./features/FeatureFocusView";
import { InboxView } from "./features/InboxView";
import { useI18n } from "./i18n";
import { useInbox, useWorkspaces } from "./kernd-data";
import { WelcomeView } from "./onboarding";
import { RightPanel } from "./shell/RightPanel";
import { Sidebar } from "./shell/Sidebar";
import { registerSurface } from "./shell/surface-registry";
import { type ShellView, TopBar } from "./shell/TopBar";
import { WorkspaceHomeView } from "./shell/WorkspaceHomeView";
import {
  requestChatHistoryReset,
  setActiveChatId,
  setSidebarChatFilter,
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
import { CreateWorkspaceView, WorkspaceSettingsView } from "./workspaces";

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
  const openFeature = useCallback((featureId: string) => {
    setFocusedFeatureId(featureId);
    setExplicitView("feature");
  }, []);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [capturingShortcut, setCapturingShortcut] = useState(false);

  const activeWorkspace =
    workspaces.find((ws) => ws.id === storedWorkspaceId) ??
    workspaces[0] ??
    null;
  const effectiveWorkspaceId = activeWorkspace?.id ?? null;
  const inbox = useInbox(effectiveWorkspaceId);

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

  const defaultView: ShellView =
    workspaces.length === 0 && !onboardingCompleted
      ? "welcome"
      : "workspace-home";
  const currentView: ShellView = explicitView ?? defaultView;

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
      setFocusedFeatureId(target.featureId);
      setExplicitView("feature");
    };
    void system.consumeOpenFeature().then((target) => {
      if (target !== null) {
        open(target);
      }
    });
    return system.onOpenFeature(open);
  }, []);

  useEffect(() => {
    return registerSurface({
      id: "terminal",
      titleKey: "shell.surface.terminal",
      render: () => (
        <TerminalSurface
          workspaceId={effectiveWorkspaceId}
          featureId={currentView === "feature" ? focusedFeatureId : null}
        />
      ),
    });
  }, [currentView, effectiveWorkspaceId, focusedFeatureId]);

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
        run: () => {
          requestChatHistoryReset();
          setActiveChatId(null);
          setExplicitView("chat");
        },
      }),
      registerCommand({
        id: "chat.archived",
        titleKey: "commands.chat.archived",
        section: "commands.section.chat",
        when: () => effectiveWorkspaceId !== null,
        run: () => {
          setSidebarChatFilter("archived");
          setExplicitView("chat");
        },
      }),
    ];

    for (const ws of workspaces) {
      cleanups.push(
        registerCommand({
          id: `workspace.switch.${ws.id}`,
          titleKey: "commands.workspace.switch",
          titleVars: { name: ws.name },
          section: "commands.section.workspaces",
          run: () => {
            setActiveWorkspaceId(ws.id);
            setExplicitView("workspace-home");
          },
        }),
      );
    }

    return () => {
      for (const cleanup of cleanups) {
        cleanup();
      }
    };
  }, [effectiveWorkspaceId, workspaces]);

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
              setExplicitView("workspace-home");
            }}
          />
        );
      case "workspace-create":
        return (
          <CreateWorkspaceView
            onCreated={(workspaceId) => {
              setActiveWorkspaceId(workspaceId);
              setExplicitView("workspace-home");
            }}
          />
        );
      case "workspace-settings":
        return effectiveWorkspaceId !== null ? (
          <WorkspaceSettingsView
            workspaceId={effectiveWorkspaceId}
            onOpenShortcuts={() => setShortcutsOpen(true)}
          />
        ) : (
          <WorkspaceHomeView
            workspace={null}
            onOpenSettings={() => setExplicitView("workspace-settings")}
            onCreateWorkspace={() => setExplicitView("workspace-create")}
            inboxTasks={inbox.tasks}
            onOpenFeature={openFeature}
          />
        );
      case "workspace-home":
        return (
          <WorkspaceHomeView
            workspace={activeWorkspace}
            onOpenSettings={() => setExplicitView("workspace-settings")}
            onCreateWorkspace={() => setExplicitView("workspace-create")}
            inboxTasks={inbox.tasks}
            onOpenFeature={openFeature}
          />
        );
      case "chat":
        return effectiveWorkspaceId !== null ? (
          <ChatView
            workspaceId={effectiveWorkspaceId}
            onOpenFeature={openFeature}
          />
        ) : (
          <WorkspaceHomeView
            workspace={null}
            onOpenSettings={() => setExplicitView("workspace-settings")}
            onCreateWorkspace={() => setExplicitView("workspace-create")}
            inboxTasks={inbox.tasks}
            onOpenFeature={openFeature}
          />
        );
      case "inbox":
        return (
          <InboxView
            inbox={inbox}
            workspaceId={effectiveWorkspaceId}
            onOpenFeature={openFeature}
          />
        );
      case "feature":
        return focusedFeatureId !== null ? (
          <FeatureFocusView featureId={focusedFeatureId} />
        ) : (
          <WorkspaceHomeView
            workspace={activeWorkspace}
            onOpenSettings={() => setExplicitView("workspace-settings")}
            onCreateWorkspace={() => setExplicitView("workspace-create")}
            inboxTasks={inbox.tasks}
            onOpenFeature={openFeature}
          />
        );
    }
  }

  return (
    <div
      data-app="Kern"
      className="flex h-full min-h-0 flex-col bg-[var(--kern-color-bg)] text-[var(--kern-color-text)]"
    >
      <TopBar
        activeWorkspaceName={activeWorkspace?.name ?? null}
        view={currentView}
        onOpenPalette={() => setPaletteOpen(true)}
      />

      <div className="flex min-h-0 flex-1">
        <Sidebar
          data-testid="sidebar"
          workspaces={workspaces}
          activeWorkspaceId={effectiveWorkspaceId}
          view={currentView}
          focusedFeatureId={focusedFeatureId}
          environmentLabel={environmentLabel}
          onSelectWorkspace={(id) => {
            setActiveWorkspaceId(id);
            setExplicitView("workspace-home");
          }}
          onCreateWorkspace={() => setExplicitView("workspace-create")}
          onOpenHome={() => setExplicitView("workspace-home")}
          onOpenSettings={() => setExplicitView("workspace-settings")}
          onOpenFeature={openFeature}
          inboxCount={inbox.tasks.length}
          onOpenInbox={() => setExplicitView("inbox")}
          onOpenChat={(chatId) => {
            setActiveChatId(chatId);
            setExplicitView("chat");
          }}
        />

        <main
          data-testid="center-panel"
          className={`min-h-0 min-w-0 flex-1 bg-[var(--kern-color-bg)] ${
            currentView === "chat"
              ? "flex flex-col overflow-hidden"
              : "overflow-y-auto"
          }`}
        >
          {renderCenterView()}
        </main>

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
