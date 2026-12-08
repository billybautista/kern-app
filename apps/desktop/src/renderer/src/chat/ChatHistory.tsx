import { useVirtualizer } from "@tanstack/react-virtual";
import type { ChatMessage } from "protocol-ts";
import { memo, useLayoutEffect, useRef } from "react";
import { Button } from "ui";
import { useI18n } from "../i18n";
import { MarkdownMessage } from "./MarkdownMessage";
import { scrollTopAfterPrepend } from "./message-merge";

const ChatMessageRow = memo(function ChatMessageRow({
  message,
}: {
  message: ChatMessage;
}) {
  const { t } = useI18n();
  const roleKey =
    message.role === "assistant"
      ? "chat.role.assistant"
      : message.role === "system"
        ? "chat.role.system"
        : "chat.role.user";

  return (
    <article
      data-testid="chat-message-row"
      data-message-seq={message.seq}
      className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-1)] px-[var(--kern-space-6)] py-[var(--kern-space-3)]"
    >
      <div className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
        <span className="font-medium">{t(roleKey)}</span>
        {message.state === "queued" ? (
          <span data-testid="chat-message-queued">
            {t("chat.message.queued")}
          </span>
        ) : null}
      </div>
      <MarkdownMessage text={message.text} />
    </article>
  );
});

export interface ChatHistoryProps {
  messages: readonly ChatMessage[];
  loading: boolean;
  loadingOlder: boolean;
  nextBeforeSeq: number | null;
  loadOlder: () => Promise<boolean>;
}

export function ChatHistory({
  messages,
  loading,
  loadingOlder,
  nextBeforeSeq,
  loadOlder,
}: ChatHistoryProps) {
  const { t } = useI18n();
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pinnedRef = useRef(true);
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

  function onScroll(): void {
    const element = scrollRef.current;
    if (element === null) {
      return;
    }
    const distance =
      element.scrollHeight - element.scrollTop - element.clientHeight;
    pinnedRef.current = distance < 64;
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

  const first = messages[0];
  const last = messages[messages.length - 1];

  return (
    <div className="flex min-h-0 flex-1 flex-col">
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
        className="min-h-0 flex-1 overflow-y-auto"
        onScroll={onScroll}
      >
        {loading && messages.length === 0 ? (
          <p className="px-[var(--kern-space-4)] py-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("chat.loading")}
          </p>
        ) : null}
        {!loading && messages.length === 0 ? (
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
                <ChatMessageRow message={message} />
              </div>
            );
          })}
        </div>
      </section>
    </div>
  );
}
