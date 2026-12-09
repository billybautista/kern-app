import { Check, Copy } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "ui";
import { useI18n } from "../i18n";

const COPIED_MS = 1500;

/** Copies the text of an answer; the check shows for a moment as feedback. */
export function CopyMessageButton({ text }: { text: string }) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) {
      return;
    }
    const timer = setTimeout(() => setCopied(false), COPIED_MS);
    return () => clearTimeout(timer);
  }, [copied]);

  const Icon = copied ? Check : Copy;
  return (
    <Button
      size="sm"
      variant="ghost"
      data-testid="chat-message-copy"
      aria-label={t(copied ? "chat.message.copied" : "chat.message.copy")}
      className="text-[var(--kern-color-text-muted)]"
      onClick={() => {
        void navigator.clipboard
          .writeText(text)
          .then(() => setCopied(true))
          .catch(() => undefined);
      }}
    >
      <Icon aria-hidden size={14} strokeWidth={1.75} />
    </Button>
  );
}
