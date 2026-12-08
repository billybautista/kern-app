import type { ProviderInfo, RolePermission, RoleSetting } from "protocol-ts";
import { useEffect, useState } from "react";
import { Button, Select, useToast } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { type AppLocale, setLocale, useLocale } from "../state/locale-store";
import {
  setThemePreference,
  type ThemePreference,
  useThemePreference,
} from "../state/theme-store";

const ROLE_IDS = [
  "setter",
  "researcher",
  "reviewer",
  "architect",
  "frontend",
  "backend",
  "developer",
  "qa",
] as const;

const READ_ONLY = new Set(["setter", "researcher", "reviewer", "architect"]);

interface Draft {
  providerId: string;
  modelId: string;
  permissions: RolePermission;
}

export interface WorkspacePreferencesProps {
  workspaceId: string;
  onOpenShortcuts: () => void;
}

export function WorkspacePreferences({
  workspaceId,
  onOpenShortcuts,
}: WorkspacePreferencesProps) {
  const { t } = useI18n();
  const toast = useToast();
  const theme = useThemePreference();
  const locale = useLocale();
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [error, setError] = useState(false);

  useEffect(() => {
    let stop = false;
    void (async () => {
      let providerList: Awaited<
        ReturnType<ReturnType<typeof getKerndClient>["request"]>
      >;
      let settings: Awaited<
        ReturnType<ReturnType<typeof getKerndClient>["request"]>
      >;
      try {
        [providerList, settings] = await Promise.all([
          getKerndClient().request("providers.list", {}),
          getKerndClient().request("settings.get", { workspaceId }),
        ]);
      } catch {
        return;
      }
      if (stop || !("providers" in providerList) || !("roles" in settings)) {
        return;
      }
      setProviders(providerList.providers);
      const next: Record<string, Draft> = {};
      for (const roleId of ROLE_IDS) {
        const saved = settings.roles[roleId];
        next[roleId] = {
          providerId: saved?.providerId ?? providerList.providers[0]?.id ?? "",
          modelId: saved?.modelId ?? "",
          permissions: saved?.permissions === "write" ? "write" : "read",
        };
      }
      setDrafts(next);
    })();
    return () => {
      stop = true;
    };
  }, [workspaceId]);

  async function saveRoles(): Promise<void> {
    const roles: Record<string, RoleSetting> = {};
    for (const roleId of ROLE_IDS) {
      const draft = drafts[roleId];
      if (draft === undefined || draft.providerId.length === 0) {
        continue;
      }
      roles[roleId] = {
        providerId: draft.providerId,
        ...(draft.modelId.length > 0 ? { modelId: draft.modelId } : {}),
        permissions: READ_ONLY.has(roleId) ? "read" : draft.permissions,
      };
    }
    setError(false);
    try {
      const saved = await getKerndClient().request("settings.update", {
        workspaceId,
        roles,
      });
      setDrafts((current) => {
        const next = { ...current };
        for (const [roleId, setting] of Object.entries(saved.roles)) {
          next[roleId] = {
            providerId: setting.providerId,
            modelId: setting.modelId ?? "",
            permissions: setting.permissions === "write" ? "write" : "read",
          };
        }
        return next;
      });
      toast.show({ title: t("settings.roles.saved"), tone: "success" });
    } catch {
      setError(true);
    }
  }

  return (
    <>
      <section className="flex flex-col gap-[var(--kern-space-4)]">
        <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
          {t("settings.roles.title")}
        </h3>
        {error ? (
          <p
            role="alert"
            className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t("settings.roles.invalid")}
          </p>
        ) : null}
        <div className="flex flex-col border-t border-[var(--kern-color-border)]">
          {ROLE_IDS.map((roleId) => {
            const draft = drafts[roleId];
            if (draft === undefined) {
              return null;
            }
            const provider = providers.find(
              (item) => item.id === draft.providerId,
            );
            return (
              <div
                key={roleId}
                className="grid grid-cols-[1fr_repeat(3,minmax(0,10rem))] items-center gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] py-[var(--kern-space-2)]"
              >
                <span className="truncate capitalize">{roleId}</span>
                <Select
                  aria-label={`${roleId} ${t("settings.roles.provider")}`}
                  value={draft.providerId}
                  options={providers.map((item) => ({
                    value: item.id,
                    label: item.name,
                  }))}
                  onValueChange={(providerId) => {
                    setDrafts((current) => ({
                      ...current,
                      [roleId]: { ...draft, providerId, modelId: "" },
                    }));
                  }}
                />
                <Select
                  aria-label={`${roleId} ${t("settings.roles.model")}`}
                  value={draft.modelId}
                  options={(provider?.models ?? []).map((model) => ({
                    value: model.id,
                    label: model.name,
                  }))}
                  onValueChange={(modelId) => {
                    setDrafts((current) => ({
                      ...current,
                      [roleId]: { ...draft, modelId },
                    }));
                  }}
                />
                <Select
                  aria-label={`${roleId} ${t("settings.roles.permission")}`}
                  value={READ_ONLY.has(roleId) ? "read" : draft.permissions}
                  disabled={READ_ONLY.has(roleId)}
                  options={[
                    { value: "read", label: t("settings.roles.read") },
                    {
                      value: "write",
                      label: t("settings.roles.write"),
                      disabled: READ_ONLY.has(roleId),
                    },
                  ]}
                  onValueChange={(value) => {
                    const permissions: RolePermission =
                      value === "write" ? "write" : "read";
                    setDrafts((current) => ({
                      ...current,
                      [roleId]: { ...draft, permissions },
                    }));
                  }}
                />
              </div>
            );
          })}
        </div>
        <div className="flex justify-end">
          <Button
            type="button"
            variant="primary"
            onClick={() => void saveRoles()}
          >
            {t("settings.roles.save")}
          </Button>
        </div>
      </section>

      <section className="flex flex-col gap-[var(--kern-space-4)]">
        <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
          {t("settings.preferences.title")}
        </h3>
        <div className="flex flex-wrap items-end gap-[var(--kern-space-4)]">
          <div className="flex flex-col gap-[var(--kern-space-1)]">
            <span
              aria-hidden
              className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]"
            >
              {t("theme.label")}
            </span>
            <Select
              aria-label={t("theme.label")}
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
          </div>
          <div className="flex flex-col gap-[var(--kern-space-1)]">
            <span
              aria-hidden
              className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]"
            >
              {t("settings.locale")}
            </span>
            <Select
              aria-label={t("settings.locale")}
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
          </div>
          <Button type="button" variant="secondary" onClick={onOpenShortcuts}>
            {t("settings.shortcuts.open")}
          </Button>
        </div>
      </section>
    </>
  );
}
