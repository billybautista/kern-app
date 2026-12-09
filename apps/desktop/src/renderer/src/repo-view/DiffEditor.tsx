import { unifiedMergeView } from "@codemirror/merge";
import { EditorState } from "@codemirror/state";
import { EditorView, lineNumbers } from "@codemirror/view";
import { useEffect, useRef } from "react";

export interface DiffEditorProps {
  original: string;
  modified: string;
  /** Called with the line (from 1) of the new version that was clicked. */
  onLineClick?: ((line: number) => void) | undefined;
}

const diffTheme = EditorView.theme({
  "&": {
    backgroundColor: "var(--kern-color-bg-sunken)",
    color: "var(--kern-color-text)",
    fontSize: "var(--kern-font-size-xs)",
  },
  ".cm-content": {
    fontFamily: "var(--kern-font-mono, ui-monospace, monospace)",
  },
  ".cm-gutters": {
    backgroundColor: "var(--kern-color-bg-elevated)",
    color: "var(--kern-color-text-muted)",
    border: "none",
  },
  ".cm-lineNumbers .cm-gutterElement": { cursor: "pointer" },
  ".cm-changedLine": {
    backgroundColor:
      "color-mix(in srgb, var(--kern-color-success) 14%, transparent)",
  },
  ".cm-deletedChunk": {
    backgroundColor:
      "color-mix(in srgb, var(--kern-color-danger) 14%, transparent)",
  },
  ".cm-insertedLine, .cm-changedText": {
    backgroundColor:
      "color-mix(in srgb, var(--kern-color-success) 28%, transparent)",
  },
  ".cm-deletedLine, .cm-deletedText": {
    backgroundColor:
      "color-mix(in srgb, var(--kern-color-danger) 28%, transparent)",
  },
});

/**
 * Read-only diff of one file: the new text with the removed lines shown inline.
 * CodeMirror draws only the visible lines, so a long diff opens fast.
 */
export function DiffEditor({
  original,
  modified,
  onLineClick,
}: DiffEditorProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const clickRef = useRef(onLineClick);
  clickRef.current = onLineClick;

  useEffect(() => {
    const host = hostRef.current;
    if (host === null) {
      return;
    }
    const view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: modified,
        extensions: [
          EditorState.readOnly.of(true),
          EditorView.editable.of(false),
          lineNumbers({
            domEventHandlers: {
              click: (editor, block) => {
                clickRef.current?.(editor.state.doc.lineAt(block.from).number);
                return true;
              },
            },
          }),
          unifiedMergeView({
            original,
            mergeControls: false,
            gutter: true,
            highlightChanges: true,
          }),
          diffTheme,
        ],
      }),
    });
    return () => view.destroy();
  }, [original, modified]);

  return (
    <div ref={hostRef} data-testid="diff-editor" className="overflow-auto" />
  );
}
