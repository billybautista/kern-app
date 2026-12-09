import { X } from "lucide-react";
import { Button, ResizablePanel, Tabs } from "ui";
import { useI18n } from "../i18n";
import {
  RIGHT_PANEL_MAX_WIDTH,
  RIGHT_PANEL_MIN_WIDTH,
  setRightPanelOpen,
  setRightPanelWidth,
  useRightPanelWidth,
} from "../state/layout-store";
import { selectPanelTab, usePanelFocus } from "../state/right-panel-focus";
import { useSurfaces } from "./surface-registry";

export interface RightPanelProps {
  "data-testid"?: string | undefined;
}

function CloseButton() {
  const { t } = useI18n();
  return (
    <Button
      size="sm"
      variant="ghost"
      aria-label={t("shell.rightPanel.close")}
      className="w-7 px-0!"
      onClick={() => setRightPanelOpen(false)}
    >
      <X aria-hidden size={16} strokeWidth={1.75} />
    </Button>
  );
}

export function RightPanel({ "data-testid": testId }: RightPanelProps) {
  const { t } = useI18n();
  const width = useRightPanelWidth();
  const surfaces = useSurfaces();
  const firstSurface = surfaces[0];
  const focus = usePanelFocus();
  const activeTab =
    surfaces.find((surface) => surface.id === focus.tabId)?.id ??
    firstSurface?.id;

  return (
    <ResizablePanel
      side="right"
      width={width}
      minWidth={RIGHT_PANEL_MIN_WIDTH}
      maxWidth={RIGHT_PANEL_MAX_WIDTH}
      ariaLabel={t("shell.rightPanel.resizeAria")}
      onWidthChange={setRightPanelWidth}
      data-testid={testId}
    >
      {firstSurface !== undefined ? (
        <Tabs.Root
          value={activeTab ?? firstSurface.id}
          onValueChange={selectPanelTab}
          className="h-full min-h-0 gap-0"
        >
          <div className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-3)]">
            <Tabs.List
              aria-label={t("shell.rightPanel.title")}
              className="self-center!"
            >
              {surfaces.map((surface) => (
                <Tabs.Trigger key={surface.id} value={surface.id}>
                  {t(surface.titleKey)}
                </Tabs.Trigger>
              ))}
            </Tabs.List>
            <CloseButton />
          </div>
          {surfaces.map((surface) => (
            <Tabs.Content
              key={surface.id}
              value={surface.id}
              className="overflow-y-auto p-[var(--kern-space-3)]"
            >
              {surface.render()}
            </Tabs.Content>
          ))}
        </Tabs.Root>
      ) : (
        <div className="flex items-start justify-between gap-[var(--kern-space-2)] p-[var(--kern-space-3)]">
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("shell.rightPanel.empty")}
          </p>
          <CloseButton />
        </div>
      )}
    </ResizablePanel>
  );
}
