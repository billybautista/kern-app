import { Button, ResizablePanel, Tabs } from "ui";
import { useI18n } from "../i18n";
import {
  RIGHT_PANEL_MAX_WIDTH,
  RIGHT_PANEL_MIN_WIDTH,
  setRightPanelOpen,
  setRightPanelWidth,
  useRightPanelWidth,
} from "../state/layout-store";
import { useSurfaces } from "./surface-registry";

export interface RightPanelProps {
  "data-testid"?: string | undefined;
}

export function RightPanel({ "data-testid": testId }: RightPanelProps) {
  const { t } = useI18n();
  const width = useRightPanelWidth();
  const surfaces = useSurfaces();
  const firstSurface = surfaces[0];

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
      <div className="flex items-center justify-between gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
        <h2 className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wide text-[var(--kern-color-text-muted)]">
          {t("shell.rightPanel.title")}
        </h2>
        <Button
          size="sm"
          variant="ghost"
          aria-label={t("shell.rightPanel.close")}
          onClick={() => setRightPanelOpen(false)}
        >
          ×
        </Button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto p-[var(--kern-space-4)]">
        {firstSurface !== undefined ? (
          <Tabs.Root defaultValue={firstSurface.id} className="h-full">
            <Tabs.List aria-label={t("shell.rightPanel.title")}>
              {surfaces.map((surface) => (
                <Tabs.Trigger key={surface.id} value={surface.id}>
                  {t(surface.titleKey)}
                </Tabs.Trigger>
              ))}
            </Tabs.List>
            {surfaces.map((surface) => (
              <Tabs.Content key={surface.id} value={surface.id}>
                {surface.render()}
              </Tabs.Content>
            ))}
          </Tabs.Root>
        ) : (
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("shell.rightPanel.empty")}
          </p>
        )}
      </div>
    </ResizablePanel>
  );
}
