import { Button, Select } from "ui";
import { useI18n } from "../i18n";
import { type AppLocale, setLocale, useLocale } from "../state/locale-store";
import {
  setThemePreference,
  type ThemePreference,
  useThemePreference,
} from "../state/theme-store";
import { SettingsGroup, SettingsRow } from "./SettingsPrimitives";

export function AppearanceSettings({
  onOpenShortcuts,
}: {
  onOpenShortcuts: () => void;
}) {
  const { t } = useI18n();
  const theme = useThemePreference();
  const locale = useLocale();

  return (
    <div className="flex flex-col gap-[var(--kern-space-6)]">
      <SettingsGroup title={t("settings.appearance.interfaceTitle")}>
        <SettingsRow
          title={t("theme.label")}
          description={t("settings.appearance.themeHelp")}
        >
          <Select
            aria-label={t("theme.label")}
            className="w-36"
            value={theme}
            options={[
              { value: "dark", label: t("theme.dark") },
              { value: "light", label: t("theme.light") },
              { value: "system", label: t("theme.system") },
            ]}
            onValueChange={(value) => {
              const next: ThemePreference =
                value === "light" || value === "system" ? value : "dark";
              setThemePreference(next);
            }}
          />
        </SettingsRow>
        <SettingsRow
          title={t("settings.locale")}
          description={t("settings.appearance.localeHelp")}
        >
          <Select
            aria-label={t("settings.locale")}
            className="w-36"
            value={locale}
            options={[
              { value: "es", label: t("settings.locale.es") },
              { value: "en", label: t("settings.locale.en") },
            ]}
            onValueChange={(value) => {
              const next: AppLocale = value === "en" ? "en" : "es";
              setLocale(next);
              window.kern?.system?.setLocale(next);
            }}
          />
        </SettingsRow>
      </SettingsGroup>
      <SettingsGroup title={t("settings.appearance.keyboardTitle")}>
        <SettingsRow
          title={t("shortcuts.title")}
          description={t("settings.appearance.shortcutsHelp")}
        >
          <Button type="button" variant="secondary" onClick={onOpenShortcuts}>
            {t("settings.shortcuts.open")}
          </Button>
        </SettingsRow>
      </SettingsGroup>
    </div>
  );
}
