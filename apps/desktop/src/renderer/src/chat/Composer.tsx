import { Paperclip } from "lucide-react";
import type { ChatPermission, ProviderInfo } from "protocol-ts";
import {
  type ClipboardEvent,
  type DragEvent,
  memo,
  type KeyboardEvent as ReactKeyboardEvent,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { Button, Input, Select, Tabs, Textarea } from "ui";
import { useCommands } from "../commands/command-registry";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import {
  attachmentFromFile,
  composeChatText,
  type DraftAttachment,
  filesFromList,
  hasBlockingAttachment,
  isOversizedTextPaste,
  toFeatureAttachments,
  utf8ByteLength,
} from "./attachments";
import type {
  BuilderCreateOutcome,
  UncertainFeatureMatch,
} from "./create-feature";

const INLINE_SELECT =
  "h-7 max-w-48 border-transparent! text-[var(--kern-color-text-muted)]!";
const NO_REPO = "__none__";
const DEFAULT_MODEL = "__default__";

export interface ComposerRepository {
  id: string;
  name: string;
}

export interface LockedChatConfig {
  provider: string;
  model: string | null;
  repoId: string | null;
  permission: ChatPermission;
}

export interface ComposerSubmit {
  text: string;
  provider: string | null;
  model: string | null;
  repoId: string | null;
  permission: ChatPermission;
}

export interface ComposerProps {
  providers: readonly ProviderInfo[];
  repositories: readonly ComposerRepository[];
  lockedConfig: LockedChatConfig | null;
  running: boolean;
  disabled: boolean;
  sending: boolean;
  onSubmit: (payload: ComposerSubmit) => Promise<boolean>;
  onStartNewChat: () => void;
  onCreateFeature: (
    input: {
      title: string;
      description: string;
      attachments: ReturnType<typeof toFeatureAttachments>;
    },
    signal?: AbortSignal,
  ) => Promise<BuilderCreateOutcome>;
  onResolveUncertainFeature?: (
    title: string,
    onResolved: (matches: UncertainFeatureMatch[]) => void,
  ) => () => void;
  onOpenFeature: (featureId: string) => void;
}

interface MenuTrigger {
  kind: "slash" | "mention";
  query: string;
}

function triggerOf(text: string): MenuTrigger | null {
  if (text.startsWith("/") && !text.includes(" ") && !text.includes("\n")) {
    return { kind: "slash", query: text.slice(1) };
  }
  if (text.startsWith("@") && !text.includes(" ") && !text.includes("\n")) {
    return { kind: "mention", query: text.slice(1) };
  }
  return null;
}

function isManualRelativePath(query: string): boolean {
  if (query.length === 0) {
    return false;
  }
  if (query.startsWith("/") || query.startsWith("~") || query.includes("://")) {
    return false;
  }
  return !query.includes("\\");
}

function mentionReference(query: string): string | null {
  if (isManualRelativePath(query)) {
    return query;
  }
  if (/^https?:\/\/\S+$/i.test(query)) {
    return query;
  }
  return null;
}

function isImeEnter(event: ReactKeyboardEvent<HTMLTextAreaElement>): boolean {
  return event.nativeEvent.isComposing || event.keyCode === 229;
}

function permissionLabelKey(
  permission: ChatPermission,
):
  | "composer.permission.readOnly"
  | "composer.permission.writeWorktree"
  | "composer.permission.writeCheckout" {
  if (permission === "write_worktree") {
    return "composer.permission.writeWorktree";
  }
  if (permission === "write_checkout") {
    return "composer.permission.writeCheckout";
  }
  return "composer.permission.readOnly";
}

export const Composer = memo(function Composer({
  providers,
  repositories,
  lockedConfig,
  running,
  disabled,
  sending,
  onSubmit,
  onStartNewChat,
  onCreateFeature,
  onResolveUncertainFeature,
  onOpenFeature,
}: ComposerProps) {
  const { t } = useI18n();
  const commands = useCommands();
  const fileInputId = useId();
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [mode, setMode] = useState<"chat" | "builder">("chat");
  const [chatDraft, setChatDraft] = useState("");
  const [builderTitle, setBuilderTitle] = useState("");
  const [builderDescription, setBuilderDescription] = useState("");
  const [chatAttachments, setChatAttachments] = useState<DraftAttachment[]>([]);
  const [builderAttachments, setBuilderAttachments] = useState<
    DraftAttachment[]
  >([]);
  const [creating, setCreating] = useState(false);
  const [builderError, setBuilderError] = useState<I18nKey | null>(null);
  const [uncertainMatches, setUncertainMatches] = useState<
    Extract<BuilderCreateOutcome, { status: "uncertain" }>["matches"] | null
  >(null);
  const [uncertainPendingTitle, setUncertainPendingTitle] = useState<
    string | null
  >(null);
  const creatingRef = useRef(false);
  const createAbortRef = useRef<AbortController | null>(null);
  useEffect(() => {
    return () => {
      createAbortRef.current?.abort();
      createAbortRef.current = null;
    };
  }, []);
  useEffect(() => {
    if (
      uncertainPendingTitle === null ||
      onResolveUncertainFeature === undefined
    ) {
      return;
    }
    return onResolveUncertainFeature(uncertainPendingTitle, (matches) => {
      setUncertainMatches(matches);
      setUncertainPendingTitle(null);
    });
  }, [onResolveUncertainFeature, uncertainPendingTitle]);
  const [providerId, setProviderId] = useState<string | null>(null);
  const [modelId, setModelId] = useState(DEFAULT_MODEL);
  const [repoId, setRepoId] = useState(NO_REPO);
  const [permission, setPermission] = useState<ChatPermission>("read_only");
  const [menuIndex, setMenuIndex] = useState(0);
  const [dismissedFor, setDismissedFor] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const pasteCount = useRef(0);

  useEffect(() => {
    if (providerId !== null) {
      return;
    }
    const first = providers.find((provider) => provider.installed);
    if (first !== undefined) {
      setProviderId(first.id);
    }
  }, [providerId, providers]);

  const activeText = mode === "chat" ? chatDraft : builderDescription;
  const attachments = mode === "chat" ? chatAttachments : builderAttachments;
  const [indexedDraft, setIndexedDraft] = useState(activeText);
  if (indexedDraft !== activeText) {
    setIndexedDraft(activeText);
    setMenuIndex(0);
  }

  const selectedProvider =
    providers.find((provider) => provider.id === providerId) ?? null;
  const repoSelected = repoId !== NO_REPO;
  const permissionOptions = repoSelected
    ? [
        { value: "read_only", label: t("composer.permission.readOnly") },
        {
          value: "write_worktree",
          label: t("composer.permission.writeWorktree"),
        },
        {
          value: "write_checkout",
          label: t("composer.permission.writeCheckout"),
        },
      ]
    : [{ value: "read_only", label: t("composer.permission.readOnly") }];

  const modelOptions = [
    { value: DEFAULT_MODEL, label: t("composer.model.default") },
    ...(selectedProvider?.models ?? []).map((model) => ({
      value: model.id,
      label: model.name,
    })),
  ];

  const dismissKey = `${mode}:${activeText}`;
  const trigger = dismissedFor === dismissKey ? null : triggerOf(activeText);
  const slashCommands =
    trigger?.kind === "slash"
      ? commands.filter((command) => {
          if (command.when !== undefined && !command.when()) {
            return false;
          }
          const title = t(command.titleKey, command.titleVars).toLowerCase();
          const query = trigger.query.toLowerCase();
          return (
            query.length === 0 ||
            title.includes(query) ||
            command.id.toLowerCase().includes(query)
          );
        })
      : [];

  const blocking = hasBlockingAttachment(attachments);
  const outgoing = composeChatText(chatDraft, attachments);
  const canSend =
    !disabled &&
    !sending &&
    !blocking &&
    outgoing.length > 0 &&
    (lockedConfig !== null || providerId !== null);

  function updateAttachments(
    recipe: (current: DraftAttachment[]) => DraftAttachment[],
  ): void {
    if (mode === "chat") {
      setChatAttachments(recipe);
      return;
    }
    setBuilderAttachments(recipe);
  }

  async function addFiles(list: FileList | readonly File[]): Promise<void> {
    const files = filesFromList(list);
    const next: DraftAttachment[] = [];
    for (const file of files) {
      const id = crypto.randomUUID();
      next.push(await attachmentFromFile(file, id));
    }
    if (next.length > 0) {
      updateAttachments((current) => [...current, ...next]);
    }
  }

  function addPastedText(text: string): void {
    pasteCount.current += 1;
    const index = pasteCount.current;
    updateAttachments((current) => [
      ...current,
      {
        id: crypto.randomUUID(),
        name: t("composer.attach.pastedName", { index }),
        kind: "text",
        byteSize: new TextEncoder().encode(text).length,
        binaryBlocked: false,
        text,
      },
    ]);
  }

  async function submitChat(): Promise<void> {
    if (!canSend || mode !== "chat") {
      return;
    }
    const repo = repoId === NO_REPO ? null : repoId;
    const accepted = await onSubmit({
      text: outgoing,
      provider: lockedConfig?.provider ?? providerId,
      model:
        lockedConfig !== null
          ? lockedConfig.model
          : modelId === DEFAULT_MODEL
            ? null
            : modelId,
      repoId: lockedConfig !== null ? lockedConfig.repoId : repo,
      permission:
        lockedConfig !== null
          ? lockedConfig.permission
          : repo === null
            ? "read_only"
            : permission,
    });
    if (accepted) {
      setChatDraft("");
      setChatAttachments([]);
      setDismissedFor(null);
    }
  }

  async function submitBuilder(): Promise<void> {
    if (creatingRef.current || mode !== "builder") {
      return;
    }
    const title = builderTitle.trim();
    const description = builderDescription.trim();
    if (title.length === 0 || description.length === 0) {
      setBuilderError("composer.builder.missingFields");
      setUncertainMatches(null);
      return;
    }
    if (hasBlockingAttachment(builderAttachments)) {
      return;
    }
    creatingRef.current = true;
    setCreating(true);
    setBuilderError(null);
    setUncertainMatches(null);
    setUncertainPendingTitle(null);
    createAbortRef.current?.abort();
    const controller = new AbortController();
    createAbortRef.current = controller;
    try {
      const outcome = await onCreateFeature(
        {
          title,
          description,
          attachments: toFeatureAttachments(builderAttachments),
        },
        controller.signal,
      );
      if (controller.signal.aborted) {
        return;
      }
      if (outcome.status === "created") {
        setBuilderTitle("");
        setBuilderDescription("");
        setBuilderAttachments([]);
        setDismissedFor(null);
        onOpenFeature(outcome.featureId);
        return;
      }
      if (outcome.status === "uncertain") {
        setUncertainMatches(outcome.matches);
        setUncertainPendingTitle(outcome.pendingReconnect ? title : null);
        return;
      }
      setBuilderError(outcome.messageKey);
    } finally {
      if (createAbortRef.current === controller) {
        createAbortRef.current = null;
      }
      creatingRef.current = false;
      setCreating(false);
    }
  }

  function runSlash(index: number): void {
    const command = slashCommands[index];
    if (command === undefined) {
      return;
    }
    command.run();
    if (mode === "chat") {
      setChatDraft((current) => current.replace(/^\/\S*/, "").trimStart());
    } else {
      setBuilderDescription((current) =>
        current.replace(/^\/\S*/, "").trimStart(),
      );
    }
    setDismissedFor(null);
  }

  function confirmMention(): void {
    if (trigger?.kind !== "mention") {
      return;
    }
    const reference =
      mode === "builder"
        ? mentionReference(trigger.query)
        : isManualRelativePath(trigger.query)
          ? trigger.query
          : null;
    if (reference === null) {
      return;
    }
    if (mode === "builder") {
      updateAttachments((current) => {
        if (current.some((item) => item.reference === reference)) {
          return current;
        }
        return [
          ...current,
          {
            id: crypto.randomUUID(),
            name: reference,
            kind: "file",
            byteSize: utf8ByteLength(reference),
            binaryBlocked: false,
            reference,
          },
        ];
      });
    }
    setDismissedFor(dismissKey);
  }

  function onChatKeyDown(event: ReactKeyboardEvent<HTMLTextAreaElement>): void {
    if (event.key === "Escape" && trigger !== null) {
      event.preventDefault();
      setDismissedFor(dismissKey);
      return;
    }
    if (
      trigger !== null &&
      (event.key === "ArrowDown" ||
        event.key === "ArrowUp" ||
        event.key === "Home" ||
        event.key === "End")
    ) {
      event.preventDefault();
      const count = trigger.kind === "slash" ? slashCommands.length : 1;
      if (count === 0) {
        return;
      }
      setMenuIndex((current) => {
        if (event.key === "Home") {
          return 0;
        }
        if (event.key === "End") {
          return count - 1;
        }
        if (event.key === "ArrowDown") {
          return (current + 1) % count;
        }
        return (current - 1 + count) % count;
      });
      return;
    }
    if (event.key !== "Enter" || event.shiftKey || isImeEnter(event)) {
      return;
    }
    event.preventDefault();
    if (trigger?.kind === "slash") {
      runSlash(menuIndex);
      return;
    }
    if (trigger?.kind === "mention") {
      confirmMention();
      return;
    }
    if (mode === "builder") {
      void submitBuilder();
      return;
    }
    void submitChat();
  }

  function onPaste(event: ClipboardEvent<HTMLTextAreaElement>): void {
    const data = event.clipboardData;
    if (data === null) {
      return;
    }
    const files = filesFromList(data.files);
    if (files.length > 0) {
      event.preventDefault();
      void addFiles(files);
      return;
    }
    const text = data.getData("text/plain");
    if (isOversizedTextPaste(text)) {
      event.preventDefault();
      addPastedText(text);
    }
  }

  function onDrop(event: DragEvent<HTMLDivElement>): void {
    event.preventDefault();
    setDragging(false);
    const files = event.dataTransfer?.files;
    if (files !== undefined && files.length > 0) {
      void addFiles(files);
    }
  }

  const lockedRepoName =
    lockedConfig === null
      ? null
      : (repositories.find((repo) => repo.id === lockedConfig.repoId)?.name ??
        t("composer.repo.none"));

  return (
    // The composer surface is the drop target for files the user drags in.
    // biome-ignore lint/a11y/noStaticElementInteractions: drop target for user-provided files
    <div
      className="relative mx-auto w-full max-w-3xl px-[var(--kern-space-6)] pb-[var(--kern-space-5)] pt-[var(--kern-space-2)]"
      onDragEnter={(event) => {
        event.preventDefault();
        setDragging(true);
      }}
      onDragOver={(event) => {
        event.preventDefault();
        setDragging(true);
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={onDrop}
    >
      {dragging ? (
        <div className="pointer-events-none absolute inset-[var(--kern-space-2)] z-10 flex items-center justify-center rounded-[var(--kern-radius-md)] border border-dashed border-[var(--kern-color-accent-text)] bg-[var(--kern-color-bg)] text-[length:var(--kern-font-size-sm)]">
          {t("composer.attach.dropOverlay")}
        </div>
      ) : null}

      <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] transition-colors focus-within:border-[var(--kern-color-text-muted)]">
        <Tabs.Root
          className="px-[var(--kern-space-2)] pt-[var(--kern-space-2)]"
          value={mode}
          onValueChange={(value) => {
            if (value === "chat" || value === "builder") {
              setMode(value);
            }
          }}
        >
          <Tabs.List aria-label={t("composer.modeAria")}>
            <Tabs.Trigger value="chat">{t("composer.mode.chat")}</Tabs.Trigger>
            <Tabs.Trigger value="builder">
              {t("composer.mode.builder")}
            </Tabs.Trigger>
          </Tabs.List>
        </Tabs.Root>

        {mode === "builder" ? (
          <div className="flex flex-col gap-[var(--kern-space-3)] px-[var(--kern-space-3)]">
            <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
              <span>{t("composer.builder.titleLabel")}</span>
              <Input
                aria-label={t("composer.builder.titleLabel")}
                value={builderTitle}
                placeholder={t("composer.builder.titlePlaceholder")}
                onChange={(event) => {
                  setBuilderTitle(event.target.value);
                  setBuilderError(null);
                }}
              />
            </div>
            <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
              <span>{t("composer.builder.descriptionLabel")}</span>
              <Textarea
                data-testid="composer-builder-description"
                aria-label={t("composer.builder.descriptionLabel")}
                value={builderDescription}
                placeholder={t("composer.builder.descriptionPlaceholder")}
                onChange={(event) => {
                  setBuilderDescription(event.target.value);
                  setBuilderError(null);
                }}
                onKeyDown={onChatKeyDown}
                onPaste={onPaste}
              />
            </div>
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("composer.builder.pendingNotice")}
            </p>
          </div>
        ) : (
          <div className="flex flex-col gap-[var(--kern-space-1)] px-[var(--kern-space-3)]">
            {lockedConfig !== null ? (
              <div className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)]">
                <p
                  data-testid="composer-existing-config"
                  className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
                >
                  {t("composer.existingConfig.label")}
                  {": "}
                  {lockedConfig.provider}
                  {" · "}
                  {lockedConfig.model ?? t("composer.model.default")}
                  {" · "}
                  {lockedRepoName}
                  {" · "}
                  {t(permissionLabelKey(lockedConfig.permission))}
                </p>
                <Button size="sm" variant="ghost" onClick={onStartNewChat}>
                  {t("composer.existingConfig.startNew")}
                </Button>
              </div>
            ) : null}

            <Textarea
              data-testid="composer-chat-textarea"
              className="resize-none border-0! bg-transparent! p-0! outline-none!"
              aria-label={t("composer.chat.inputAria")}
              value={chatDraft}
              disabled={disabled}
              placeholder={
                running
                  ? t("composer.chat.steerPlaceholder")
                  : t("composer.chat.placeholder")
              }
              onChange={(event) => setChatDraft(event.target.value)}
              onKeyDown={onChatKeyDown}
              onPaste={onPaste}
            />
            {!repoSelected && lockedConfig === null ? (
              <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                {t("composer.permission.readOnlyHint")}
              </p>
            ) : null}
          </div>
        )}

        {trigger?.kind === "slash" ? (
          <div
            role="listbox"
            aria-label={t("composer.slashMenu.aria")}
            className="mx-[var(--kern-space-2)] flex flex-col gap-[var(--kern-space-1)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-1)]"
          >
            {slashCommands.length === 0 ? (
              <p className="px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                {t("composer.slashMenu.empty")}
              </p>
            ) : (
              slashCommands.map((command, index) => (
                <button
                  key={command.id}
                  type="button"
                  role="option"
                  aria-selected={index === menuIndex}
                  className={`kern-focus-ring rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-left text-[length:var(--kern-font-size-sm)] ${
                    index === menuIndex ? "bg-[var(--kern-color-surface)]" : ""
                  }`}
                  onMouseEnter={() => setMenuIndex(index)}
                  onClick={() => runSlash(index)}
                >
                  {t(command.titleKey, command.titleVars)}
                </button>
              ))
            )}
          </div>
        ) : null}

        {trigger?.kind === "mention" ? (
          <div
            role="listbox"
            aria-label={t("composer.mentionMenu.aria")}
            className="mx-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-2)]"
          >
            <p className="text-[length:var(--kern-font-size-sm)]">
              {t("composer.mentionMenu.unavailable")}
            </p>
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("composer.mentionMenu.example")}
            </p>
            {(
              mode === "builder"
                ? mentionReference(trigger.query) !== null
                : isManualRelativePath(trigger.query)
            ) ? (
              <button
                type="button"
                role="option"
                aria-selected={menuIndex === 0}
                className="kern-focus-ring rounded-[var(--kern-radius-sm)] bg-[var(--kern-color-surface)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-left text-[length:var(--kern-font-size-sm)]"
                onClick={confirmMention}
              >
                {t("composer.mentionMenu.insertPath", {
                  path: trigger.query,
                })}
              </button>
            ) : null}
          </div>
        ) : null}

        {attachments.length > 0 ? (
          <ul
            aria-label={t("composer.attach.listAria")}
            className="mx-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-1)]"
          >
            {attachments.map((attachment) => (
              <li
                key={attachment.id}
                data-testid="composer-attachment"
                className="flex items-center justify-between gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] py-[var(--kern-space-1)]"
              >
                <span className="min-w-0 truncate text-[length:var(--kern-font-size-sm)]">
                  {attachment.name}
                  {" · "}
                  {attachment.binaryBlocked
                    ? t("composer.attach.binaryBlocked")
                    : t("composer.attach.includedAsText")}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={t("composer.attach.removeAria", {
                    name: attachment.name,
                  })}
                  onClick={() =>
                    updateAttachments((current) =>
                      current.filter((item) => item.id !== attachment.id),
                    )
                  }
                >
                  ×
                </Button>
              </li>
            ))}
          </ul>
        ) : null}

        {blocking ? (
          <p
            role="alert"
            className="px-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(
              mode === "builder"
                ? "composer.builder.binaryBlockingAlert"
                : "composer.attach.binaryBlockingAlert",
              {
                names: attachments
                  .filter((attachment) => attachment.binaryBlocked)
                  .map((attachment) => attachment.name)
                  .join(", "),
              },
            )}
          </p>
        ) : null}

        <div className="flex items-end justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-2)] pb-[var(--kern-space-2)]">
          <div className="flex min-w-0 flex-wrap items-center gap-[var(--kern-space-1)]">
            <input
              id={fileInputId}
              ref={fileInputRef}
              data-testid="composer-file-input"
              type="file"
              multiple
              className="sr-only"
              disabled={mode === "chat" && disabled}
              onChange={(event) => {
                const files = event.target.files;
                if (files !== null && files.length > 0) {
                  void addFiles(files);
                }
                event.target.value = "";
              }}
            />
            <Button
              size="sm"
              variant="ghost"
              className="w-7 px-0!"
              aria-label={t("composer.attach.button")}
              title={t("composer.attach.button")}
              disabled={mode === "chat" && disabled}
              onClick={() => fileInputRef.current?.click()}
            >
              <Paperclip aria-hidden size={16} strokeWidth={1.75} />
            </Button>
            {mode === "chat" && lockedConfig === null ? (
              <>
                <Select
                  className={INLINE_SELECT}
                  aria-label={t("composer.provider.label")}
                  value={providerId ?? "__none_provider__"}
                  options={[
                    ...(providerId === null
                      ? [
                          {
                            value: "__none_provider__",
                            label: t("composer.provider.empty"),
                            disabled: true,
                          },
                        ]
                      : []),
                    ...providers.map((provider) => ({
                      value: provider.id,
                      label: provider.name,
                      disabled: !provider.installed,
                    })),
                  ]}
                  onValueChange={(value) => {
                    if (value === "__none_provider__") {
                      return;
                    }
                    setProviderId(value);
                    setModelId(DEFAULT_MODEL);
                  }}
                />
                <Select
                  className={INLINE_SELECT}
                  aria-label={t("composer.model.label")}
                  value={modelId}
                  options={modelOptions}
                  onValueChange={setModelId}
                />
                <Select
                  className={INLINE_SELECT}
                  aria-label={t("composer.repo.label")}
                  value={repoId}
                  options={[
                    { value: NO_REPO, label: t("composer.repo.none") },
                    ...repositories.map((repo) => ({
                      value: repo.id,
                      label: repo.name,
                    })),
                  ]}
                  onValueChange={(value) => {
                    setRepoId(value);
                    if (value === NO_REPO) {
                      setPermission("read_only");
                    }
                  }}
                />
                <Select
                  className={INLINE_SELECT}
                  aria-label={t("composer.permission.label")}
                  value={permission}
                  options={permissionOptions}
                  onValueChange={(value) => {
                    if (
                      value === "read_only" ||
                      value === "write_worktree" ||
                      value === "write_checkout"
                    ) {
                      setPermission(value);
                    }
                  }}
                />
              </>
            ) : null}
          </div>
          {mode === "builder" ? (
            <Button
              size="sm"
              variant="primary"
              data-testid="composer-builder-submit"
              disabled={creating || hasBlockingAttachment(builderAttachments)}
              onClick={() => void submitBuilder()}
            >
              {creating
                ? t("composer.builder.submitting")
                : t("composer.builder.submitButton")}
            </Button>
          ) : (
            <Button
              size="sm"
              variant="primary"
              disabled={!canSend}
              onClick={() => void submitChat()}
            >
              {sending
                ? t("composer.chat.sending")
                : running
                  ? t("composer.chat.steer")
                  : t("composer.chat.send")}
            </Button>
          )}
        </div>
      </div>
      {mode === "builder" && builderError !== null ? (
        <p
          role="alert"
          data-testid="composer-builder-error"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(builderError)}
        </p>
      ) : null}
      {mode === "builder" && uncertainMatches !== null ? (
        <div
          data-testid="composer-builder-uncertain"
          className="flex flex-col gap-[var(--kern-space-2)]"
        >
          <p className="text-[length:var(--kern-font-size-sm)]">
            {t("composer.builder.uncertain")}
          </p>
          {uncertainPendingTitle !== null ? (
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("composer.builder.uncertainPending")}
            </p>
          ) : uncertainMatches.length === 0 ? (
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("composer.builder.uncertainEmpty")}
            </p>
          ) : (
            uncertainMatches.map((match) => (
              <Button
                key={match.id}
                size="sm"
                variant="secondary"
                onClick={() => onOpenFeature(match.id)}
              >
                {t("composer.builder.uncertainMatch", {
                  readableId: match.readableId,
                  title: match.title,
                })}
              </Button>
            ))
          )}
        </div>
      ) : null}
    </div>
  );
});
