import { useEffect, useRef } from "react";
import type { TerminalBackend } from "./terminal-backend";

export interface TerminalPaneProps {
  text: string;
  query: string;
  readOnly: boolean;
  createBackend: () => TerminalBackend;
  onData?: ((data: string) => void) | undefined;
  onResize?: ((size: { cols: number; rows: number }) => void) | undefined;
}

export function TerminalPane({
  text,
  query,
  readOnly,
  createBackend,
  onData,
  onResize,
}: TerminalPaneProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const seen = useRef("");
  const backendRef = useRef<TerminalBackend | null>(null);
  const onResizeRef = useRef(onResize);
  const createRef = useRef(createBackend);
  onResizeRef.current = onResize;
  createRef.current = createBackend;

  useEffect(() => {
    const element = hostRef.current;
    if (element === null) {
      return;
    }
    const backend = createRef.current();
    backendRef.current = backend;
    backend.open(element);
    const size = backend.fit();
    if (size !== null) {
      onResizeRef.current?.(size);
    }
    seen.current = "";
    return () => {
      backend.dispose();
      if (backendRef.current === backend) {
        backendRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    const backend = backendRef.current;
    if (backend === null) {
      return;
    }
    const previous = seen.current;
    if (previous.length > 0 && text.startsWith(previous)) {
      const delta = text.slice(previous.length);
      if (delta.length > 0) {
        backend.write(delta);
      }
    } else {
      backend.reset();
      if (text.length > 0) {
        backend.write(text);
      }
    }
    seen.current = text;
  }, [text]);

  useEffect(() => {
    backendRef.current?.find(query);
  }, [query]);

  return (
    <div
      ref={hostRef}
      role="application"
      aria-label="terminal"
      data-testid="terminal-host"
      data-readonly={readOnly ? "true" : "false"}
      className="min-h-40 flex-1 overflow-hidden rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)]"
      onKeyDown={(event) => {
        if (readOnly || onData === undefined) {
          return;
        }
        if (event.key === "Enter") {
          event.preventDefault();
          onData("\n");
        } else if (event.key.length === 1 && !event.metaKey && !event.ctrlKey) {
          event.preventDefault();
          onData(event.key);
        }
      }}
      tabIndex={readOnly ? -1 : 0}
    />
  );
}
