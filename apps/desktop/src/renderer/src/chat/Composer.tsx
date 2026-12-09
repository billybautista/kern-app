import {
  ArrowUp,
  Eye,
  Folder,
  FolderPen,
  GitBranch,
  type LucideIcon,
  Paperclip,
  X,
} from "lucide-react";
import type { ChatPermission, ProviderInfo } from "protocol-ts";
import {
  type ClipboardEvent,
  type DragEvent,
  memo,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { Button, Select, Textarea } from "ui";
import { useCommands } from "../commands/command-registry";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { useDraftSeed } from "../state/composer-draft-seed";
import { modelChoiceStore } from "../state/model-choice-store";
import { usePersistedStore } from "../state/persisted-store";
import {
  attachmentFromFile,
  composeChatText,
  type DraftAttachment,
  filesFromList,
  hasBlockingAttachment,
  isOversizedTextPaste,
  mentionedReferences,
  toFeatureAttachments,
} from "./attachments";
import type {
  TaskCreateInput,
  TaskCreateOutcome,
  UncertainTaskMatch,
} from "./create-task";
import { ModelPicker } from "./ModelPicker";
import { currentChoice, effortLabel } from "./model-choice";
import { ProviderIcon } from "./ProviderIcon";
import { titleFromText } from "./thread-title";

/** Selects of the line below the box. */
export const CONTEXT_SELECT =
  "h-7! min-w-0 max-w-48 gap-[var(--kern-space-1)]! border-transparent! text-[length:var(--kern-font-size-xs)]! text-[var(--kern-color-text-muted)]!";
const PERMISSION_ICONS: Record<ChatPermission, LucideIcon> = {
  read_only: Eye,
  write_worktree: GitBranch,
  write_checkout: FolderPen,
};
const NO_REPO = "__none__";

export interface ComposerRepository {
  id: string;
  name: string;
}

export interface LockedChatConfig {
  provider: string;
  model: string | null;
  effort: string | null;
  repoId: string | null;
  permission: ChatPermission;
}

export interface ComposerSubmit {
  text: string;
  provider: string | null;
  model: string | null;
  effort: string | null;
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
  onCreateTask: (
    input: TaskCreateInput,
    signal?: AbortSignal,
  ) => Promise<TaskCreateOutcome>;
  onResolveUncertainTask?: (
    title: string,
    onResolved: (matches: UncertainTaskMatch[]) => void,
  ) => () => void;
  onOpenFeature: (featureId: string) => void;
  onTaskCreated: (featureId: string) => void;
  /** False in a session without a conversation: it only takes tasks. */
  canChat: boolean;
  /** False until the open conversation knows its thread. */
  taskReady: boolean;
  /** Names the task when it comes from the conversation alone. */
  conversationTitle: string | null;
  /** Goes first in the line below the box of a new thread. */
  projectPicker?: ReactNode;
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

/** The menu scrolls, so the arrow keys can reach an option out of sight. */
function keepInView(option: HTMLButtonElement | null): void {
  option?.scrollIntoView?.({ block: "nearest" });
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
  onCreateTask,
  onResolveUncertainTask,
  onOpenFeature,
  onTaskCreated,
  canChat,
  taskReady,
  conversationTitle,
  projectPicker,
}: ComposerProps) {
  const { t } = useI18n();
  const commands = useCommands();
  const fileInputId = useId();
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [draft, setDraft] = useState("");
  const [attachments, setAttachments] = useState<DraftAttachment[]>([]);
  const draftSeed = useDraftSeed();
  const [takenSeed, setTakenSeed] = useState<number | null>(null);
  if (draftSeed !== null && draftSeed.id !== takenSeed) {
    setTakenSeed(draftSeed.id);
    setDraft(draftSeed.text);
  }
  const [creating, setCreating] = useState(false);
  const [taskError, setTaskError] = useState<I18nKey | null>(null);
  const [uncertainMatches, setUncertainMatches] = useState<
    UncertainTaskMatch[] | null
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
      onResolveUncertainTask === undefined
    ) {
      return;
    }
    return onResolveUncertainTask(uncertainPendingTitle, (matches) => {
      setUncertainMatches(matches);
      setUncertainPendingTitle(null);
    });
  }, [onResolveUncertainTask, uncertainPendingTitle]);
  const [repoId, setRepoId] = useState(NO_REPO);
  const [permission, setPermission] = useState<ChatPermission>("read_only");
  const [menuIndex, setMenuIndex] = useState(0);
  const [dismissedFor, setDismissedFor] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const pasteCount = useRef(0);

  const [indexedDraft, setIndexedDraft] = useState(draft);
  if (indexedDraft !== draft) {
    setIndexedDraft(draft);
    setMenuIndex(0);
  }

  const modelChoice = currentChoice(
    usePersistedStore(modelChoiceStore),
    providers,
  );
  // Another project may not have the repository that was chosen.
  if (
    repoId !== NO_REPO &&
    lockedConfig === null &&
    !repositories.some((repo) => repo.id === repoId)
  ) {
    setRepoId(NO_REPO);
    setPermission("read_only");
  }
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

  const trigger = dismissedFor === draft ? null : triggerOf(draft);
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
  const outgoing = composeChatText(draft, attachments);
  const canSend =
    !disabled &&
    !sending &&
    !blocking &&
    outgoing.length > 0 &&
    (lockedConfig !== null || modelChoice !== null);
  const canCreateTask =
    !disabled &&
    taskReady &&
    !creating &&
    !blocking &&
    (draft.trim().length > 0 || conversationTitle !== null);

  async function addFiles(list: FileList | readonly File[]): Promise<void> {
    const files = filesFromList(list);
    const next: DraftAttachment[] = [];
    for (const file of files) {
      const id = crypto.randomUUID();
      next.push(await attachmentFromFile(file, id));
    }
    if (next.length > 0) {
      setAttachments((current) => [...current, ...next]);
    }
  }

  function addPastedText(text: string): void {
    pasteCount.current += 1;
    const index = pasteCount.current;
    setAttachments((current) => [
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
    if (!canSend) {
      return;
    }
    const repo = repoId === NO_REPO ? null : repoId;
    const agent = lockedConfig ?? modelChoice;
    const accepted = await onSubmit({
      text: outgoing,
      provider: agent?.provider ?? null,
      model: agent?.model ?? null,
      effort: agent?.effort ?? null,
      repoId: lockedConfig !== null ? lockedConfig.repoId : repo,
      permission:
        lockedConfig !== null
          ? lockedConfig.permission
          : repo === null
            ? "read_only"
            : permission,
    });
    if (accepted) {
      setDraft("");
      setAttachments([]);
      setDismissedFor(null);
    }
  }

  async function submitTask(): Promise<void> {
    if (creatingRef.current || !canCreateTask) {
      return;
    }
    const description = draft.trim();
    const title = titleFromText(description) || (conversationTitle ?? "");
    creatingRef.current = true;
    setCreating(true);
    setTaskError(null);
    setUncertainMatches(null);
    setUncertainPendingTitle(null);
    createAbortRef.current?.abort();
    const controller = new AbortController();
    createAbortRef.current = controller;
    try {
      const outcome = await onCreateTask(
        {
          title,
          description,
          attachments: [
            ...toFeatureAttachments(attachments),
            ...mentionedReferences(description),
          ],
        },
        controller.signal,
      );
      if (controller.signal.aborted) {
        return;
      }
      if (outcome.status === "created") {
        setDraft("");
        setAttachments([]);
        setDismissedFor(null);
        onTaskCreated(outcome.featureId);
        return;
      }
      if (outcome.status === "uncertain") {
        setUncertainMatches(outcome.matches);
        setUncertainPendingTitle(outcome.pendingReconnect ? title : null);
        return;
      }
      setTaskError(outcome.messageKey);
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
    setDraft((current) => current.replace(/^\/\S*/, "").trimStart());
    setDismissedFor(null);
  }

  function confirmMention(): void {
    if (trigger?.kind === "mention" && isManualRelativePath(trigger.query)) {
      setDismissedFor(draft);
    }
  }

  function onKeyDown(event: ReactKeyboardEvent<HTMLTextAreaElement>): void {
    if (event.key === "Escape" && trigger !== null) {
      event.preventDefault();
      setDismissedFor(draft);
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
    if (event.metaKey || event.ctrlKey || !canChat) {
      void submitTask();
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

  const lockedProvider = providers.find(
    (provider) => provider.id === lockedConfig?.provider,
  );
  const lockedRepoName =
    lockedConfig === null
      ? null
      : (repositories.find((repo) => repo.id === lockedConfig.repoId)?.name ??
        t("composer.repo.none"));

  const PermissionIcon = PERMISSION_ICONS[permission];
  const sendLabel = sending
    ? t("composer.chat.sending")
    : running
      ? t("composer.chat.steer")
      : t("composer.chat.send");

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

      <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg-sunken)] pt-[var(--kern-space-3)] transition-colors focus-within:border-[var(--kern-color-text-muted)]">
        {attachments.length > 0 ? (
          <ul
            aria-label={t("composer.attach.listAria")}
            className="flex flex-wrap gap-[var(--kern-space-2)] px-[var(--kern-space-4)]"
          >
            {attachments.map((attachment) => (
              <li
                key={attachment.id}
                data-testid="composer-attachment"
                className={`flex h-7 max-w-full items-center gap-[var(--kern-space-1)] rounded-[var(--kern-radius-md)] border pl-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] ${
                  attachment.binaryBlocked
                    ? "border-[var(--kern-color-danger)]"
                    : "border-[var(--kern-color-border-strong)]"
                }`}
              >
                <span className="min-w-0 truncate">{attachment.name}</span>
                <span className="shrink-0 text-[var(--kern-color-text-muted)]">
                  {attachment.binaryBlocked
                    ? t("composer.attach.binaryBlocked")
                    : t("composer.attach.includedAsText")}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  className="h-6! w-6 px-0!"
                  aria-label={t("composer.attach.removeAria", {
                    name: attachment.name,
                  })}
                  onClick={() =>
                    setAttachments((current) =>
                      current.filter((item) => item.id !== attachment.id),
                    )
                  }
                >
                  <X aria-hidden size={14} strokeWidth={1.75} />
                </Button>
              </li>
            ))}
          </ul>
        ) : null}

        <div className="px-[var(--kern-space-4)]">
          <Textarea
            data-testid="composer-chat-textarea"
            className="font-[family-name:var(--kern-font-chat)] max-h-72 min-h-12! resize-none border-0! bg-transparent! p-0! text-[length:var(--kern-font-size-chat)]! outline-none! [field-sizing:content]"
            aria-label={t("composer.chat.inputAria")}
            value={draft}
            disabled={disabled}
            placeholder={
              !canChat
                ? t("composer.task.placeholder")
                : running
                  ? t("composer.chat.steerPlaceholder")
                  : t("composer.chat.placeholder")
            }
            onChange={(event) => {
              setDraft(event.target.value);
              setTaskError(null);
            }}
            onKeyDown={onKeyDown}
            onPaste={onPaste}
          />
        </div>

        {trigger?.kind === "slash" ? (
          <div
            role="listbox"
            aria-label={t("composer.slashMenu.aria")}
            className="mx-[var(--kern-space-2)] flex max-h-56 flex-col gap-[var(--kern-space-1)] overflow-y-auto border-t border-[var(--kern-color-border)] pt-[var(--kern-space-1)]"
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
                  ref={index === menuIndex ? keepInView : undefined}
                  className={`kern-focus-ring shrink-0 rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-left text-[length:var(--kern-font-size-sm)] ${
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
            className="mx-[var(--kern-space-4)] flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-2)]"
          >
            <p className="text-[length:var(--kern-font-size-sm)]">
              {t("composer.mentionMenu.unavailable")}
            </p>
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("composer.mentionMenu.example")}
            </p>
            {isManualRelativePath(trigger.query) ? (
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

        {blocking ? (
          <p
            role="alert"
            className="px-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t("composer.attach.binaryBlockingAlert", {
              names: attachments
                .filter((attachment) => attachment.binaryBlocked)
                .map((attachment) => attachment.name)
                .join(", "),
            })}
          </p>
        ) : null}

        <div className="flex items-end justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-2)] pb-[var(--kern-space-2)]">
          <div className="flex h-8 shrink-0 items-center">
            <input
              id={fileInputId}
              ref={fileInputRef}
              data-testid="composer-file-input"
              type="file"
              multiple
              className="sr-only"
              disabled={disabled}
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
              className="w-7 rounded-[var(--kern-radius-full)]! px-0!"
              aria-label={t("composer.attach.button")}
              title={t("composer.attach.button")}
              disabled={disabled}
              onClick={() => fileInputRef.current?.click()}
            >
              <Paperclip aria-hidden size={16} strokeWidth={1.75} />
            </Button>
          </div>
          <div className="flex min-w-0 items-center justify-end gap-[var(--kern-space-1)]">
            {lockedConfig === null && canChat ? (
              <ModelPicker
                providers={providers}
                value={modelChoice}
                onChange={modelChoiceStore.set}
              />
            ) : null}
            {/* With a chat, the agent decides what is a task; the button is the way out when there is none. */}
            {!canChat ? (
              <Button
                size="sm"
                variant="secondary"
                data-testid="composer-create-task"
                className="mx-[var(--kern-space-1)]"
                title={t("composer.task.hint")}
                disabled={!canCreateTask}
                onClick={() => void submitTask()}
              >
                {creating
                  ? t("composer.task.submitting")
                  : t("composer.task.submit")}
              </Button>
            ) : null}
            {canChat ? (
              <Button
                variant="primary"
                className="w-8 rounded-[var(--kern-radius-full)]! px-0!"
                aria-label={sendLabel}
                title={sendLabel}
                disabled={!canSend}
                onClick={() => void submitChat()}
              >
                <ArrowUp aria-hidden size={16} strokeWidth={2} />
              </Button>
            ) : null}
          </div>
        </div>
      </div>

      {canChat ? (
        <div className="flex min-h-7 flex-wrap items-center justify-between gap-[var(--kern-space-1)] px-[var(--kern-space-2)] pt-[var(--kern-space-1)]">
          {lockedConfig === null ? (
            <>
              <div className="flex min-w-0 flex-wrap items-center">
                {projectPicker}
                <Select
                  className={CONTEXT_SELECT}
                  icon={<Folder size={14} strokeWidth={1.75} />}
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
              </div>
              <Select
                className={CONTEXT_SELECT}
                icon={<PermissionIcon size={14} strokeWidth={1.75} />}
                title={
                  repoSelected
                    ? undefined
                    : t("composer.permission.readOnlyHint")
                }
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
          ) : (
            <>
              <p
                data-testid="composer-existing-config"
                className="flex min-w-0 flex-wrap items-center gap-x-[var(--kern-space-1)] px-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
              >
                <span className="sr-only">
                  {t("composer.existingConfig.label")}
                  {": "}
                </span>
                <ProviderIcon provider={lockedConfig.provider} size={14} />
                {lockedProvider?.name ?? lockedConfig.provider}
                {" · "}
                {lockedConfig.model === null
                  ? t("composer.model.default")
                  : (lockedProvider?.models.find(
                      (model) => model.id === lockedConfig.model,
                    )?.name ?? lockedConfig.model)}
                {lockedConfig.effort === null
                  ? null
                  : ` · ${effortLabel(lockedConfig.effort, t)}`}
                {" · "}
                {lockedRepoName}
                {" · "}
                {t(permissionLabelKey(lockedConfig.permission))}
              </p>
              <Button
                size="sm"
                variant="ghost"
                className="text-[length:var(--kern-font-size-xs)]!"
                onClick={onStartNewChat}
              >
                {t("composer.existingConfig.startNew")}
              </Button>
            </>
          )}
        </div>
      ) : null}
      {taskError !== null ? (
        <p
          role="alert"
          data-testid="composer-task-error"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(taskError)}
        </p>
      ) : null}
      {uncertainMatches !== null ? (
        <div
          data-testid="composer-task-uncertain"
          className="flex flex-col gap-[var(--kern-space-2)]"
        >
          <p className="text-[length:var(--kern-font-size-sm)]">
            {t("composer.task.uncertain")}
          </p>
          {uncertainPendingTitle !== null ? (
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("composer.task.uncertainPending")}
            </p>
          ) : uncertainMatches.length === 0 ? (
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("composer.task.uncertainEmpty")}
            </p>
          ) : (
            uncertainMatches.map((match) => (
              <Button
                key={match.id}
                size="sm"
                variant="secondary"
                onClick={() => onOpenFeature(match.id)}
              >
                {t("composer.task.uncertainMatch", { title: match.title })}
              </Button>
            ))
          )}
        </div>
      ) : null}
      <p
        data-testid="composer-key-tip"
        className="mt-[var(--kern-space-2)] text-center text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
      >
        <kbd className={KEY_CAP}>Enter</kbd> {t("composer.tip.send")}
        {" · "}
        <kbd className={KEY_CAP}>Shift</kbd>+
        <kbd className={KEY_CAP}>Enter</kbd> {t("composer.tip.newline")}
      </p>
    </div>
  );
});

const KEY_CAP =
  "rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border)] px-[var(--kern-space-1)] font-[family-name:var(--kern-font-sans)]";
