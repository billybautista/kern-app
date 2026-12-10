import type { ProviderInfo, RolePermission, RoleSetting } from "protocol-ts";
import { useEffect, useState } from "react";
import { Button, Select, useToast } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  SettingsError,
  SettingsGroup,
  SettingsRow,
} from "./SettingsPrimitives";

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

export function RolesSettings({ workspaceId }: { workspaceId: string }) {
  const { t } = useI18n();
  const toast = useToast();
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
    <div className="flex flex-col gap-[var(--kern-space-4)]">
      {error ? (
        <SettingsError>{t("settings.roles.invalid")}</SettingsError>
      ) : null}
      <SettingsGroup
        title={t("settings.roles.title")}
        description={t("settings.roles.intro")}
      >
        {ROLE_IDS.map((roleId) => {
          const draft = drafts[roleId];
          if (draft === undefined) {
            return null;
          }
          const readOnly = READ_ONLY.has(roleId);
          const provider = providers.find(
            (item) => item.id === draft.providerId,
          );
          return (
            <SettingsRow
              key={roleId}
              title={roleId.charAt(0).toUpperCase() + roleId.slice(1)}
              description={
                readOnly || draft.permissions === "read"
                  ? t("settings.roles.readOnlyHelp")
                  : t("settings.roles.writeHelp")
              }
            >
              <Select
                aria-label={`${roleId} ${t("settings.roles.provider")}`}
                className="w-36"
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
                className="w-44"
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
                className="w-28"
                value={readOnly ? "read" : draft.permissions}
                disabled={readOnly}
                options={[
                  { value: "read", label: t("settings.roles.read") },
                  {
                    value: "write",
                    label: t("settings.roles.write"),
                    disabled: readOnly,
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
            </SettingsRow>
          );
        })}
      </SettingsGroup>
      <div className="flex justify-end">
        <Button
          type="button"
          variant="primary"
          onClick={() => void saveRoles()}
        >
          {t("settings.roles.save")}
        </Button>
      </div>
    </div>
  );
}
