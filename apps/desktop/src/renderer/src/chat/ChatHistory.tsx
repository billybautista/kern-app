import { useVirtualizer } from "@tanstack/react-virtual";
import { ChevronDown } from "lucide-react";
import type { ChatChangesResult, ChatMessage } from "protocol-ts";
import {
  memo,
  type ReactNode,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Button } from "ui";
import { useI18n } from "../i18n";
import {
  CoordinatorNotices,
  KERN_SUMMARY,
  parseCoordinatorNotices,
} from "./CoordinatorNotices";
import { CopyMessageButton } from "./CopyMessageButton";
import type { LiveTurn } from "./live-turn";
import { MarkdownMessage } from "./MarkdownMessage";
import { scrollTopAfterPrepend } from "./message-merge";
import { splitReplyOptions } from "./reply-options";
import { EditedFilesCard, WorkedSummary } from "./TurnWork";

/** Time and copy button, shown only while the pointer is over the message. */
function MessageHoverActions({ message }: { message: ChatMessage }) {
  const { locale } = useI18n();
  const time = new Date(message.createdAt).toLocaleTimeString(locale, {
    hour: "numeric",
    minute: "2-digit",
  });
  return (
    <div className="mt-[var(--kern-space-1)] flex items-center gap-[var(--kern-space-2)] opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
      <CopyMessageButton text={message.text} />
      <time
        dateTime={message.createdAt}
        data-testid="chat-message-time"
        className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
      >
        {time}
      </time>
    </div>
  );
}

const ChatMessageRow = memo(function ChatMessageRow({
  message,
  turn,
  changes,
  onChoose,
  onOpenFeature,
}: {
  message: ChatMessage;
  /** Opens a task of the session, from a notice of the Coordinator. */
  onOpenFeature: ((featureId: string) => void) | null;
  /** Set on the last message while the user can answer it with one tap. */
  onChoose: ((option: string) => void) | null;
  /** The work that ended in this answer, when it is the last one. */
  turn: LiveTurn | null;
  changes: ChatChangesResult | null;
}) {
  const { t } = useI18n();
  const roleKey =
    message.role === "assistant"
      ? "chat.role.assistant"
      : message.role === "system"
        ? "chat.role.system"
        : "chat.role.user";
  const isUser = message.role === "user";
  const isSystem = message.role === "system";
  const notices = isSystem ? parseCoordinatorNotices(message.text) : null;
  const reply =
    message.role === "assistant"
      ? splitReplyOptions(message.text)
      : { text: message.text, options: [] as string[] };

  return (
    <article
      data-testid="chat-message-row"
      data-message-seq={message.seq}
      data-role={message.role}
      className={`group mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-1)] px-[var(--kern-space-6)] py-[var(--kern-space-3)] ${
        isUser ? "items-end" : "items-stretch"
      }`}
    >
      <span className="sr-only">{t(roleKey)}</span>
      {isUser ? (
        <>
          <div className="font-[family-name:var(--kern-font-chat)] max-w-[85%] whitespace-pre-wrap break-words rounded-[var(--kern-radius-md)] bg-[var(--kern-color-surface)] px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-chat)] leading-relaxed">
            {message.text}
          </div>
          <MessageHoverActions message={message} />
        </>
      ) : (
        <div className={isSystem ? "text-[var(--kern-color-text-muted)]" : ""}>
          {turn !== null ? <WorkedSummary turn={turn} /> : null}
          {notices !== null ? (
            <CoordinatorNotices items={notices} onOpenFeature={onOpenFeature} />
          ) : (
            <MarkdownMessage text={reply.text} />
          )}
          {onChoose !== null && reply.options.length > 0 ? (
            <div
              data-testid="chat-reply-options"
              className="mt-[var(--kern-space-2)] flex flex-wrap gap-[var(--kern-space-2)]"
            >
              {reply.options.map((option) => (
                <Button
                  key={option}
                  size="sm"
                  variant="secondary"
                  data-testid="chat-reply-option"
                  onClick={() => onChoose(option)}
                >
                  {option}
                </Button>
              ))}
            </div>
          ) : null}
          {turn !== null ? (
            <EditedFilesCard files={turn.files} changes={changes} />
          ) : null}
          {message.role === "assistant" && message.state === "final" ? (
            <MessageHoverActions message={message} />
          ) : null}
        </div>
      )}
      {message.state === "queued" ? (
        <span
          data-testid="chat-message-queued"
          className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
        >
          {t("chat.message.queued")}
        </span>
      ) : null}
    </article>
  );
});

export interface ChatHistoryProps {
  messages: readonly ChatMessage[];
  loading: boolean;
  loadingOlder: boolean;
  nextBeforeSeq: number | null;
  loadOlder: () => Promise<boolean>;
  /** The turn that just ended, to show its work with the last answer. */
  finishedTurn?: LiveTurn | null;
  /** What git says the chat changed, for the line counts. */
  changes?: ChatChangesResult | null;
  /** Answers the question the last message asks with one of its options. */
  onChoose?: ((option: string) => void) | null;
  /** Opens a task of the session, from a notice of the Coordinator. */
  onOpenFeature?: ((featureId: string) => void) | null;
  /**
   * Content that belongs to the conversation after the last message, such as
   * the plan of a session. It scrolls with the messages, it is not a box apart.
   */
  footer?: ReactNode;
  /**
   * Content that belongs after one message, by its id, such as a plan proposed
   * then: it reads in its place and what was said later stays below it.
   */
  afterMessage?: ReadonlyMap<string, ReactNode> | undefined;
}

function ChatHistoryList({
  messages,
  loading,
  loadingOlder,
  nextBeforeSeq,
  loadOlder,
  finishedTurn = null,
  changes = null,
  onChoose = null,
  onOpenFeature = null,
  footer = null,
  afterMessage,
}: ChatHistoryProps) {
  const { t } = useI18n();
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pinnedRef = useRef(true);
  const [away, setAway] = useState(false);
  const anchorRef = useRef<{ height: number; top: number } | null>(null);
  const loadingOlderRef = useRef(false);
  const loadingLockRef = useRef(false);
  loadingOlderRef.current = loadingOlder;
  const virtualizerRef = useRef<{
    scrollToOffset: (offset: number) => void;
    scrollToIndex: (
      index: number,
      options?: { align?: "start" | "center" | "end" },
    ) => void;
  } | null>(null);

  const virtualizer = useVirtualizer({
    count: messages.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 96,
    overscan: 3,
    // A synchronous flush of each scroll frame walks the mounted rows on the
    // same task. The 2,000-message history then exceeds the 50 ms budget.
    useFlushSync: false,
    getItemKey: (index) => messages[index]?.id ?? index,
    measureElement: (element) => {
      const height = element.getBoundingClientRect().height;
      return height > 0 ? height : 96;
    },
    observeElementRect: (instance, callback) => {
      const notify = (): void => {
        const element = instance.scrollElement;
        if (!(element instanceof HTMLElement)) {
          callback({ width: 640, height: 640 });
          return;
        }
        callback({
          width: element.clientWidth > 0 ? element.clientWidth : 640,
          height: element.clientHeight > 0 ? element.clientHeight : 640,
        });
      };
      notify();
      if (!(instance.scrollElement instanceof HTMLElement)) {
        return () => undefined;
      }
      const observer = new ResizeObserver(notify);
      observer.observe(instance.scrollElement);
      return () => observer.disconnect();
    },
  });
  virtualizerRef.current = virtualizer;

  useLayoutEffect(() => {
    const current = virtualizerRef.current;
    if (current === null) {
      return;
    }
    const anchor = anchorRef.current;
    const element = scrollRef.current;
    if (anchor !== null && element !== null) {
      anchorRef.current = null;
      const nextTop = scrollTopAfterPrepend(
        anchor.height,
        anchor.top,
        element.scrollHeight,
      );
      current.scrollToOffset(nextTop);
      return;
    }
    if (pinnedRef.current && messages.length > 0) {
      current.scrollToIndex(messages.length - 1, { align: "end" });
    }
  }, [messages]);

  // A footer that grows (the plan gets steps, tasks), or a chat that gets
  // shorter (a bar over the composer), keeps the end in view for a reader who
  // was already at the end.
  const footerRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    const box = footerRef.current;
    if (box === null) {
      return;
    }
    const observer = new ResizeObserver(() => {
      const element = scrollRef.current;
      if (element !== null && pinnedRef.current) {
        element.scrollTop = element.scrollHeight;
      }
    });
    observer.observe(box);
    if (scrollRef.current !== null) {
      observer.observe(scrollRef.current);
    }
    return () => observer.disconnect();
  }, []);

  function onScroll(): void {
    const element = scrollRef.current;
    if (element === null) {
      return;
    }
    const distance =
      element.scrollHeight - element.scrollTop - element.clientHeight;
    pinnedRef.current = distance < 64;
    setAway(distance > 240);
    if (
      element.scrollTop < 48 &&
      nextBeforeSeq !== null &&
      !loadingOlderRef.current &&
      !loadingLockRef.current
    ) {
      void beginLoadOlder();
    }
  }

  async function beginLoadOlder(): Promise<void> {
    const element = scrollRef.current;
    if (
      element === null ||
      nextBeforeSeq === null ||
      loadingOlderRef.current ||
      loadingLockRef.current
    ) {
      return;
    }
    loadingLockRef.current = true;
    anchorRef.current = {
      height: element.scrollHeight,
      top: element.scrollTop,
    };
    pinnedRef.current = false;
    try {
      const loaded = await loadOlder();
      if (!loaded) {
        anchorRef.current = null;
      }
    } finally {
      loadingLockRef.current = false;
    }
  }

  function scrollToEnd(): void {
    pinnedRef.current = true;
    setAway(false);
    if (messages.length > 0) {
      virtualizerRef.current?.scrollToIndex(messages.length - 1, {
        align: "end",
      });
    }
  }

  const lastAssistantIndex = messages.findLastIndex(
    (message) => message.role === "assistant",
  );
  const first = messages[0];
  const last = messages[messages.length - 1];

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      {nextBeforeSeq !== null ? (
        <div className="flex justify-center px-[var(--kern-space-4)] py-[var(--kern-space-2)]">
          <Button
            size="sm"
            variant="secondary"
            data-testid="chat-load-older-button"
            disabled={loadingOlder}
            onClick={() => void beginLoadOlder()}
          >
            {loadingOlder
              ? t("chat.history.loadingOlder")
              : t("chat.history.loadOlder")}
          </Button>
        </div>
      ) : null}
      <section
        ref={scrollRef}
        data-testid="chat-scroll-container"
        data-history-count={messages.length}
        data-history-first-seq={first?.seq ?? ""}
        data-history-last-seq={last?.seq ?? ""}
        aria-label={t("chat.history.aria")}
        className="min-h-0 flex-1 overflow-y-auto pr-[var(--kern-chat-gutter,0px)] pb-[var(--kern-space-5)]"
        onScroll={onScroll}
      >
        {loading && messages.length === 0 ? (
          <p className="px-[var(--kern-space-4)] py-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("chat.loading")}
          </p>
        ) : null}
        {!loading && messages.length === 0 && footer === null ? (
          <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-2)] px-[var(--kern-space-6)] py-[var(--kern-space-8)]">
            <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium">
              {t("chat.empty.title")}
            </h2>
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("chat.empty.subtitle")}
            </p>
          </div>
        ) : null}
        <div
          style={{
            height: virtualizer.getTotalSize(),
            position: "relative",
            width: "100%",
          }}
        >
          {virtualizer.getVirtualItems().map((item) => {
            const message = messages[item.index];
            if (message === undefined) {
              return null;
            }
            return (
              <div
                key={item.key}
                data-index={item.index}
                ref={virtualizer.measureElement}
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  transform: `translateY(${item.start}px)`,
                }}
              >
                <ChatMessageRow
                  message={message}
                  turn={item.index === lastAssistantIndex ? finishedTurn : null}
                  changes={changes}
                  onChoose={
                    item.index === messages.length - 1 ? onChoose : null
                  }
                  onOpenFeature={onOpenFeature}
                />
                {afterMessage?.get(message.id) ?? null}
              </div>
            );
          })}
        </div>
        <div ref={footerRef}>{footer}</div>
      </section>
      {away ? (
        <button
          type="button"
          data-testid="chat-scroll-to-end"
          onClick={scrollToEnd}
          className="kern-focus-ring absolute bottom-[calc(var(--kern-space-6)+var(--kern-space-3))] left-1/2 flex -translate-x-1/2 items-center gap-[var(--kern-space-1)] rounded-[var(--kern-radius-full)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg-elevated)] px-[var(--kern-space-3)] py-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] shadow-[var(--kern-shadow-md)] hover:bg-[var(--kern-color-surface)]"
        >
          <ChevronDown aria-hidden size={14} strokeWidth={1.75} />
          {t("chat.history.scrollToEnd")}
        </button>
      ) : null}
    </div>
  );
}

/** The line Kern sends the agent to start a solo task is not for the reader. */
export const KERN_PROCEED = "[kern:proceed]";

export function ChatHistory(props: ChatHistoryProps) {
  const { messages } = props;
  const visible = useMemo(
    () =>
      messages.filter(
        (message) =>
          !(
            message.role === "user" &&
            (message.text.startsWith(KERN_PROCEED) ||
              message.text.startsWith(KERN_SUMMARY))
          ),
      ),
    [messages],
  );
  const { afterMessage } = props;
  // What follows a message the list hides goes after the one shown before it.
  const placed = useMemo(() => {
    if (afterMessage === undefined || visible.length === messages.length) {
      return afterMessage;
    }
    const moved = new Map<string, ReactNode>();
    let shownBefore: string | null = null;
    for (const message of messages) {
      const hidden = !visible.includes(message);
      if (!hidden) {
        shownBefore = message.id;
      }
      const content = afterMessage.get(message.id);
      const target = hidden ? shownBefore : message.id;
      if (content !== undefined && target !== null) {
        const before = moved.get(target);
        moved.set(
          target,
          before === undefined ? (
            content
          ) : (
            <>
              {before}
              {content}
            </>
          ),
        );
      }
    }
    return moved;
  }, [afterMessage, messages, visible]);
  return (
    <ChatHistoryList {...props} messages={visible} afterMessage={placed} />
  );
}
