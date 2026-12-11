import { ChevronDown, Plus, Trash2 } from "lucide-react";
import type { ModelRef, ProviderInfo, TeamAgent, TeamRole } from "protocol-ts";
import { useId, useState } from "react";
import { Button, Input, useToast } from "ui";
import { ModelChainEditor } from "../features/ModelChainEditor";
import { type I18nKey, useI18n } from "../i18n";
import { useProviders, useTeam } from "../kernd-data";
import { StepRulesEditor } from "../workflow/StepRulesEditor";
import { SettingsError } from "./SettingsPrimitives";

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
  /** The primary model, then the fallbacks in order. */
  chain: ModelRef[];
  rules: string[];
}

function draftOf(agent: TeamAgent): Draft {
  return {
    id: agent.id,
    role: agent.role,
    name: agent.name,
    specialty: agent.specialty,
    chain: agent.modelChain,
    rules: agent.rules,
  };
}

/** A chain without the rows left with no provider. */
function chainOf(draft: Draft): ModelRef[] {
  return draft.chain.filter((model) => model.providerId.length > 0);
}

/** How a model of an agent's chain reads in its row. */
function modelLabel(
  model: ModelRef,
  providers: readonly ProviderInfo[],
): string {
  const provider =
    providers.find((option) => option.id === model.providerId)?.name ??
    model.providerId;
  return model.modelId != null && model.modelId !== ""
    ? `${provider} · ${model.modelId}`
    : provider;
}

/**
 * The team of the workspace: who plans, who builds and who reviews. Each role
 * is a row with its agents under it; an agent opens to be edited.
 */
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
          <section
            key={role}
            data-testid={`team-role-${role}`}
            aria-label={t(title)}
            className="flex flex-col gap-[var(--kern-space-2)]"
          >
            <div className="flex items-start justify-between gap-[var(--kern-space-4)] px-[var(--kern-space-1)]">
              <div className="flex min-w-0 flex-col gap-[var(--kern-space-1)]">
                <h3 className="text-[length:var(--kern-font-size-md)] font-medium text-[var(--kern-color-text)]">
                  {t(title)}
                </h3>
                <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                  {t(help)}
                </p>
              </div>
              <Button
                size="sm"
                variant="ghost"
                className="shrink-0"
                disabled={adding !== null}
                onClick={() =>
                  setAdding({
                    role,
                    name: "",
                    specialty: "",
                    chain: [{ providerId: firstInstalled }],
                    rules: [],
                  })
                }
              >
                <Plus size={14} aria-hidden />
                {t(add)}
              </Button>
            </div>
            {members.length > 0 || adding?.role === role ? (
              <div className="flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)]">
                {members.map((agent) => (
                  <AgentEditor
                    key={agent.id}
                    initial={draftOf(agent)}
                    providers={providers.data ?? []}
                    canRemove={members.length > 1}
                    collapsible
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
              </div>
            ) : null}
            {role === "dev" && devs === 1 ? (
              <p className="px-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                {t("settings.team.oneDev")}
              </p>
            ) : null}
          </section>
        );
      })}
    </div>
  );
}

function AgentEditor({
  initial,
  providers,
  canRemove,
  collapsible = false,
  onSave,
  onRemove,
}: {
  initial: Draft;
  providers: readonly ProviderInfo[];
  canRemove: boolean;
  /** A saved agent reads as one row and opens to be edited. */
  collapsible?: boolean;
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

  const fields = (
    <div className="flex flex-col gap-[var(--kern-space-3)] px-[var(--kern-space-1)] py-[var(--kern-space-3)]">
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
          {t("settings.team.models")}
        </span>
        <ModelChainEditor
          chain={draft.chain}
          providers={providers}
          label={label}
          onChange={(chain) => setDraft({ ...draft, chain })}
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
            chainOf(draft).length === 0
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
  if (!collapsible) {
    return <div data-testid="team-agent">{fields}</div>;
  }
  return (
    <details data-testid="team-agent" className="group/agent">
      <summary className="kern-focus-ring flex cursor-pointer list-none items-center gap-[var(--kern-space-3)] px-[var(--kern-space-1)] py-[var(--kern-space-2)] [&::-webkit-details-marker]:hidden">
        <span className="flex min-w-0 flex-1 items-baseline gap-[var(--kern-space-2)]">
          <span className="truncate text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text)]">
            {label}
          </span>
          {draft.specialty.trim() !== "" ? (
            <span className="truncate text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {draft.specialty}
            </span>
          ) : null}
        </span>
        <span className="flex shrink-0 items-center gap-[var(--kern-space-1)]">
          {chainOf(draft).map((model, index) => (
            <span
              // A chain may repeat a provider with another model.
              // biome-ignore lint/suspicious/noArrayIndexKey: the order is the identity
              key={index}
              className="rounded-[var(--kern-radius-full)] border border-[var(--kern-color-border)] px-[var(--kern-space-2)] py-0.5 text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
            >
              {modelLabel(model, providers)}
            </span>
          ))}
        </span>
        <ChevronDown
          aria-hidden
          size={14}
          strokeWidth={2}
          className="shrink-0 text-[var(--kern-color-text-muted)] transition-transform group-open/agent:rotate-180"
        />
      </summary>
      {fields}
    </details>
  );
}
