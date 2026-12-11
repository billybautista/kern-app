import { Plus, Trash2 } from "lucide-react";
import type { ModelRef, ProviderInfo, TeamAgent, TeamRole } from "protocol-ts";
import { useId, useState } from "react";
import { Button, Input, useToast } from "ui";
import {
  type ModelChoice,
  ProviderModelPicker,
} from "../features/ProviderModelPicker";
import { type I18nKey, useI18n } from "../i18n";
import { useProviders, useTeam } from "../kernd-data";
import { StepRulesEditor } from "../workflow/StepRulesEditor";
import { SettingsError, SettingsGroup } from "./SettingsPrimitives";

const ROLES: readonly {
  role: TeamRole;
  title: I18nKey;
  help: I18nKey;
  add: I18nKey;
}[] = [
  {
    role: "pm",
    title: "settings.team.role.pm",
    help: "settings.team.role.pmHelp",
    add: "settings.team.addPm",
  },
  {
    role: "tech_lead",
    title: "settings.team.role.techLead",
    help: "settings.team.role.techLeadHelp",
    add: "settings.team.addTechLead",
  },
  {
    role: "dev",
    title: "settings.team.role.dev",
    help: "settings.team.role.devHelp",
    add: "settings.team.addDev",
  },
];

interface Draft {
  /** Missing for an agent that is not saved yet. */
  id?: string;
  role: TeamRole;
  name: string;
  specialty: string;
  primary: ModelChoice;
  /** The fallbacks are kept as they are. */
  fallbacks: ModelRef[];
  rules: string[];
}

function draftOf(agent: TeamAgent): Draft {
  const [primary, ...fallbacks] = agent.modelChain;
  return {
    id: agent.id,
    role: agent.role,
    name: agent.name,
    specialty: agent.specialty,
    primary: {
      provider: primary?.providerId ?? "",
      model: primary?.modelId ?? "",
    },
    fallbacks,
    rules: agent.rules,
  };
}

function chainOf(draft: Draft): ModelRef[] {
  return [
    {
      providerId: draft.primary.provider,
      ...(draft.primary.model.length > 0
        ? { modelId: draft.primary.model }
        : {}),
    },
    ...draft.fallbacks,
  ];
}

/** The team of the workspace: who plans, who builds and who reviews. */
export function TeamSettings({ workspaceId }: { workspaceId: string }) {
  const { t } = useI18n();
  const toast = useToast();
  const team = useTeam(workspaceId);
  const providers = useProviders();
  const [adding, setAdding] = useState<Draft | null>(null);

  const firstInstalled =
    providers.data?.find((provider) => provider.installed)?.id ??
    providers.data?.[0]?.id ??
    "";

  async function save(draft: Draft): Promise<boolean> {
    const saved = await team.run((client) =>
      client.request("team.save_agent", {
        workspaceId,
        ...(draft.id !== undefined ? { agentId: draft.id } : {}),
        name: draft.name,
        role: draft.role,
        specialty: draft.specialty,
        rules: draft.rules,
        modelChain: chainOf(draft),
      }),
    );
    if (saved) {
      toast.show({ title: t("settings.team.saved"), tone: "success" });
    }
    return saved;
  }

  async function remove(agentId: string): Promise<void> {
    const removed = await team.run((client) =>
      client.request("team.delete_agent", { workspaceId, agentId }),
    );
    if (removed) {
      toast.show({ title: t("settings.team.removed"), tone: "success" });
    }
  }

  const agents = team.agents ?? [];
  const devs = agents.filter((agent) => agent.role === "dev").length;

  return (
    <div className="flex flex-col gap-[var(--kern-space-5)]">
      <p className="px-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("settings.team.intro")}
      </p>
      {team.error !== null ? (
        <SettingsError>{t(team.error)}</SettingsError>
      ) : null}
      {ROLES.map(({ role, title, help, add }) => {
        const members = agents.filter((agent) => agent.role === role);
        return (
          <SettingsGroup
            key={role}
            title={t(title)}
            description={t(help)}
            testId={`team-role-${role}`}
          >
            {members.map((agent) => (
              <AgentEditor
                key={agent.id}
                initial={draftOf(agent)}
                providers={providers.data ?? []}
                canRemove={members.length > 1}
                onSave={save}
                onRemove={() => void remove(agent.id)}
              />
            ))}
            {adding?.role === role ? (
              <AgentEditor
                initial={adding}
                providers={providers.data ?? []}
                canRemove
                onSave={async (draft) => {
                  const saved = await save(draft);
                  if (saved) {
                    setAdding(null);
                  }
                  return saved;
                }}
                onRemove={() => setAdding(null)}
              />
            ) : null}
            {role === "dev" && devs === 1 ? (
              <p className="px-[var(--kern-space-4)] py-[var(--kern-space-3)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                {t("settings.team.oneDev")}
              </p>
            ) : null}
            <div className="px-[var(--kern-space-4)] py-[var(--kern-space-2)]">
              <Button
                size="sm"
                variant="ghost"
                disabled={adding !== null}
                onClick={() =>
                  setAdding({
                    role,
                    name: "",
                    specialty: "",
                    primary: { provider: firstInstalled, model: "" },
                    fallbacks: [],
                    rules: [],
                  })
                }
              >
                <Plus size={14} aria-hidden />
                {t(add)}
              </Button>
            </div>
          </SettingsGroup>
        );
      })}
    </div>
  );
}

function AgentEditor({
  initial,
  providers,
  canRemove,
  onSave,
  onRemove,
}: {
  initial: Draft;
  providers: readonly ProviderInfo[];
  canRemove: boolean;
  onSave: (draft: Draft) => Promise<boolean>;
  onRemove: () => void;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState(initial);
  const [saving, setSaving] = useState(false);
  const nameId = useId();
  const specialtyId = useId();
  const dirty = JSON.stringify(draft) !== JSON.stringify(initial);
  const label = draft.name.trim() || t("settings.team.unnamed");

  return (
    <div
      className="flex flex-col gap-[var(--kern-space-3)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]"
      data-testid="team-agent"
    >
      <div className="flex flex-wrap items-end gap-[var(--kern-space-3)]">
        <label
          htmlFor={nameId}
          className="flex min-w-40 flex-1 flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
        >
          {t("settings.team.name")}
          <Input
            id={nameId}
            value={draft.name}
            onChange={(event) =>
              setDraft({ ...draft, name: event.target.value })
            }
          />
        </label>
        <label
          htmlFor={specialtyId}
          className="flex min-w-40 flex-1 flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
        >
          {t("settings.team.specialty")}
          <Input
            id={specialtyId}
            value={draft.specialty}
            placeholder={t("settings.team.specialtyPlaceholder")}
            onChange={(event) =>
              setDraft({ ...draft, specialty: event.target.value })
            }
          />
        </label>
      </div>
      <div className="flex flex-col gap-[var(--kern-space-1)]">
        <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("settings.team.model")}
          {draft.fallbacks.length > 0
            ? ` · ${t("settings.team.fallbacks", { count: draft.fallbacks.length })}`
            : ""}
        </span>
        <ProviderModelPicker
          value={draft.primary}
          providers={providers}
          providerAriaLabel={`${label} ${t("settings.team.provider")}`}
          modelAriaLabel={`${label} ${t("settings.team.model")}`}
          onChange={(primary) => {
            if (primary !== null) {
              setDraft({ ...draft, primary });
            }
          }}
        />
      </div>
      <div className="flex flex-col gap-[var(--kern-space-1)]">
        <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("settings.team.rules")}
        </span>
        <StepRulesEditor
          rules={draft.rules}
          stepName={label}
          onChange={(rules) => setDraft({ ...draft, rules })}
        />
      </div>
      <div className="flex justify-end gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="ghost"
          disabled={!canRemove}
          title={canRemove ? undefined : t("settings.team.lastOfRole")}
          aria-label={`${t("settings.team.remove")} ${label}`}
          onClick={onRemove}
        >
          <Trash2 size={14} aria-hidden />
          {t("settings.team.remove")}
        </Button>
        <Button
          size="sm"
          variant="primary"
          disabled={
            saving ||
            !dirty ||
            draft.name.trim().length === 0 ||
            draft.primary.provider.length === 0
          }
          onClick={() => {
            setSaving(true);
            void onSave(draft).finally(() => setSaving(false));
          }}
        >
          {t("settings.team.save")}
        </Button>
      </div>
    </div>
  );
}
