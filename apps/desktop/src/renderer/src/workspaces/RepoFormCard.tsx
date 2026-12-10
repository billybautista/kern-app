import { Badge, Input } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import {
  COMMAND_FIELDS,
  type CommandField,
  type RepoFormDraft,
  validatePort,
} from "./repo-form";
import { SettingsRow } from "./SettingsPrimitives";

const COMMAND_LABEL_KEYS: Record<CommandField, I18nKey> = {
  install: "workspace.repo.command.install",
  lint: "workspace.repo.command.lint",
  typecheck: "workspace.repo.command.typecheck",
  test: "workspace.repo.command.test",
  build: "workspace.repo.command.build",
  start: "workspace.repo.command.start",
  e2e: "workspace.repo.command.e2e",
};

export interface RepoFormCardProps {
  draft: RepoFormDraft;
  index: number;
  onChange: (next: RepoFormDraft) => void;
}

export function RepoFormCard({ draft, index, onChange }: RepoFormCardProps) {
  const { t } = useI18n();
  const portCheck = validatePort(draft.portText);
  const prefix = `repo-${index}`;

  return (
    <div
      data-testid={`repo-card-${draft.name}`}
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      <div className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-1)]">
        <div className="flex items-center gap-[var(--kern-space-2)]">
          <h3 className="text-[length:var(--kern-font-size-md)] font-medium text-[var(--kern-color-text)]">
            {draft.name}
          </h3>
          <Badge tone="neutral">{draft.stack}</Badge>
          {draft.packageManager !== null ? (
            <Badge tone="neutral">{draft.packageManager}</Badge>
          ) : null}
        </div>
        <span className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {draft.path}
        </span>
      </div>

      <div className="flex flex-col divide-y divide-[var(--kern-color-border)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)]">
        {COMMAND_FIELDS.map((field) => {
          const inputId = `${prefix}-cmd-${field}`;
          return (
            <SettingsRow
              key={field}
              title={t(COMMAND_LABEL_KEYS[field])}
              htmlFor={inputId}
            >
              <Input
                id={inputId}
                value={draft.commands[field]}
                className="w-80 font-[family-name:var(--kern-font-mono)]"
                onChange={(event) => {
                  onChange({
                    ...draft,
                    commands: {
                      ...draft.commands,
                      [field]: event.target.value,
                    },
                  });
                }}
              />
            </SettingsRow>
          );
        })}
        <SettingsRow
          title={t("workspace.repo.portLabel")}
          htmlFor={`${prefix}-port`}
          description={
            !portCheck.valid ? (
              <span className="text-[var(--kern-color-danger)]">
                {t("workspace.repo.portInvalid")}
              </span>
            ) : undefined
          }
        >
          <Input
            id={`${prefix}-port`}
            inputMode="numeric"
            value={draft.portText}
            placeholder={t("workspace.repo.portPlaceholder")}
            aria-invalid={!portCheck.valid}
            className="w-32 font-[family-name:var(--kern-font-mono)]"
            onChange={(event) => {
              onChange({
                ...draft,
                portText: event.target.value,
              });
            }}
          />
        </SettingsRow>
        <SettingsRow title={t("workspace.repo.envFiles")}>
          <div className="flex flex-wrap justify-end gap-[var(--kern-space-1)]">
            {draft.envFiles.length === 0 ? (
              <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                {t("workspace.repo.envFilesNone")}
              </span>
            ) : (
              draft.envFiles.map((fileName) => (
                <Badge
                  key={fileName}
                  tone="neutral"
                  className="font-[family-name:var(--kern-font-mono)]"
                >
                  {fileName}
                </Badge>
              ))
            )}
          </div>
        </SettingsRow>
      </div>
    </div>
  );
}
