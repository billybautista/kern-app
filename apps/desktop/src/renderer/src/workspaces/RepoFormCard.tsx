import { Badge, Input } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import {
  COMMAND_FIELDS,
  type CommandField,
  type RepoFormDraft,
  validatePort,
} from "./repo-form";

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
    <fieldset
      data-testid={`repo-card-${draft.name}`}
      className="flex flex-col gap-[var(--kern-space-4)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-4)]"
    >
      <div className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)]">
        <div className="flex items-center gap-[var(--kern-space-2)]">
          <legend className="text-[length:var(--kern-font-size-md)] font-semibold text-[var(--kern-color-text)]">
            {draft.name}
          </legend>
          <Badge tone="info">{draft.stack}</Badge>
          {draft.packageManager !== null ? (
            <Badge tone="neutral">{draft.packageManager}</Badge>
          ) : null}
        </div>
        <span className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {draft.path}
        </span>
      </div>

      <div className="flex flex-col gap-[var(--kern-space-2)]">
        <p className="text-[length:var(--kern-font-size-xs)] font-medium uppercase tracking-wide text-[var(--kern-color-text-muted)]">
          {t("workspace.repo.commandsHeading")}
        </p>
        <div className="grid grid-cols-1 gap-[var(--kern-space-3)] sm:grid-cols-2">
          {COMMAND_FIELDS.map((field) => {
            const inputId = `${prefix}-cmd-${field}`;
            return (
              <div
                key={field}
                className="flex flex-col gap-[var(--kern-space-1)]"
              >
                <label
                  htmlFor={inputId}
                  className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
                >
                  {t(COMMAND_LABEL_KEYS[field])}
                </label>
                <Input
                  id={inputId}
                  value={draft.commands[field]}
                  className="font-[family-name:var(--kern-font-mono)]"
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
              </div>
            );
          })}
        </div>
      </div>

      <div className="grid grid-cols-1 gap-[var(--kern-space-3)] sm:grid-cols-2">
        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <label
            htmlFor={`${prefix}-port`}
            className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
          >
            {t("workspace.repo.portLabel")}
          </label>
          <Input
            id={`${prefix}-port`}
            inputMode="numeric"
            value={draft.portText}
            placeholder={t("workspace.repo.portPlaceholder")}
            aria-invalid={!portCheck.valid}
            className="font-[family-name:var(--kern-font-mono)]"
            onChange={(event) => {
              onChange({
                ...draft,
                portText: event.target.value,
              });
            }}
          />
          {!portCheck.valid ? (
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-danger)]">
              {t("workspace.repo.portInvalid")}
            </p>
          ) : null}
        </div>

        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
            {t("workspace.repo.envFiles")}
          </span>
          <div className="flex flex-wrap items-center gap-[var(--kern-space-1)] pt-[var(--kern-space-1)]">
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
        </div>
      </div>
    </fieldset>
  );
}
