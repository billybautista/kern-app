import type { ProjectNoteInfo } from "protocol-ts";
import { useEffect, useState } from "react";
import { Badge, Button, Input, Textarea } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { useProjectKnowledge } from "../kernd-data";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";
const LIST =
  "flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)]";
const TITLE = "text-[length:var(--kern-font-size-md)] font-medium";

function ContextEditor({
  value,
  onSave,
}: {
  value: string;
  onSave: (text: string) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const changed = draft.trim() !== value;
  return (
    <section
      aria-labelledby="project-context"
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      <h3 id="project-context" className={TITLE}>
        {t("project.context.title")}
      </h3>
      <p className={MUTED}>{t("project.context.hint")}</p>
      <Textarea
        data-testid="project-context"
        value={draft}
        rows={5}
        maxLength={8000}
        placeholder={t("project.context.placeholder")}
        onChange={(event) => setDraft(event.target.value)}
      />
      <div>
        <Button
          size="sm"
          data-testid="project-context-save"
          disabled={!changed}
          onClick={() => void onSave(draft)}
        >
          {t("project.context.save")}
        </Button>
      </div>
    </section>
  );
}

function MemoryList({
  memories,
  onDecide,
  onAdd,
}: {
  memories: readonly { id: string; text: string; proposed: boolean }[];
  onDecide: (id: string, accept: boolean) => void;
  onAdd: (text: string) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const [text, setText] = useState("");
  const proposed = memories.filter((memory) => memory.proposed);
  const accepted = memories.filter((memory) => !memory.proposed);
  const submit = async () => {
    if (text.trim() !== "" && (await onAdd(text))) {
      setText("");
    }
  };
  return (
    <section
      aria-labelledby="project-memory"
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      <h3 id="project-memory" className={TITLE}>
        {t("project.memory.title")}
      </h3>
      <p className={MUTED}>{t("project.memory.hint")}</p>
      {proposed.length > 0 ? (
        <ul data-testid="project-memory-proposed" className={LIST}>
          {proposed.map((memory) => (
            <li
              key={memory.id}
              className="flex items-center gap-[var(--kern-space-3)] px-[var(--kern-space-2)] py-[var(--kern-space-2)]"
            >
              <Badge tone="info">{t("project.memory.proposed")}</Badge>
              <span className="min-w-0 flex-1">{memory.text}</span>
              <Button
                size="sm"
                variant="primary"
                onClick={() => onDecide(memory.id, true)}
              >
                {t("project.memory.keep")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => onDecide(memory.id, false)}
              >
                {t("project.memory.discard")}
              </Button>
            </li>
          ))}
        </ul>
      ) : null}
      {accepted.length > 0 ? (
        <ul data-testid="project-memory-list" className={LIST}>
          {accepted.map((memory) => (
            <li
              key={memory.id}
              className="flex items-center gap-[var(--kern-space-3)] px-[var(--kern-space-2)] py-[var(--kern-space-2)]"
            >
              <span className="min-w-0 flex-1">{memory.text}</span>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => onDecide(memory.id, false)}
              >
                {t("project.memory.remove")}
              </Button>
            </li>
          ))}
        </ul>
      ) : proposed.length === 0 ? (
        <p className={MUTED}>{t("project.memory.empty")}</p>
      ) : null}
      <form
        className="flex gap-[var(--kern-space-2)]"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <Input
          data-testid="project-memory-input"
          value={text}
          maxLength={400}
          aria-label={t("project.memory.add")}
          placeholder={t("project.memory.placeholder")}
          onChange={(event) => setText(event.target.value)}
        />
        <Button size="sm" type="submit" disabled={text.trim() === ""}>
          {t("project.memory.add")}
        </Button>
      </form>
    </section>
  );
}

interface NoteDraft {
  id: string | null;
  title: string;
  body: string;
  shared: boolean;
}

function NoteEditor({
  draft,
  onChange,
  onSave,
  onCancel,
}: {
  draft: NoteDraft;
  onChange: (draft: NoteDraft) => void;
  onSave: () => void;
  onCancel: () => void;
}) {
  const { t } = useI18n();
  return (
    <div
      data-testid="project-note-editor"
      className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] p-[var(--kern-space-3)]"
    >
      <Input
        value={draft.title}
        aria-label={t("project.notes.titleLabel")}
        placeholder={t("project.notes.titleLabel")}
        onChange={(event) => onChange({ ...draft, title: event.target.value })}
      />
      <Textarea
        value={draft.body}
        rows={6}
        maxLength={20000}
        aria-label={t("project.notes.bodyLabel")}
        placeholder={t("project.notes.bodyLabel")}
        onChange={(event) => onChange({ ...draft, body: event.target.value })}
      />
      <label className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]">
        <input
          type="checkbox"
          checked={draft.shared}
          onChange={(event) =>
            onChange({ ...draft, shared: event.target.checked })
          }
        />
        {t("project.notes.share")}
      </label>
      <div className="flex gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="primary"
          data-testid="project-note-save"
          disabled={draft.title.trim() === ""}
          onClick={onSave}
        >
          {t("project.notes.save")}
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel}>
          {t("project.notes.cancel")}
        </Button>
      </div>
    </div>
  );
}

function NotesSection({
  notes,
  onSave,
  onDelete,
}: {
  notes: readonly ProjectNoteInfo[];
  onSave: (draft: NoteDraft) => Promise<boolean>;
  onDelete: (id: string) => void;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState<NoteDraft | null>(null);
  return (
    <section
      aria-labelledby="project-notes"
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      <div className="flex items-center justify-between">
        <h3 id="project-notes" className={TITLE}>
          {t("project.notes.title")}
        </h3>
        <Button
          size="sm"
          variant="ghost"
          data-testid="project-note-new"
          onClick={() =>
            setDraft({ id: null, title: "", body: "", shared: false })
          }
        >
          {t("project.notes.new")}
        </Button>
      </div>
      {draft !== null ? (
        <NoteEditor
          draft={draft}
          onChange={setDraft}
          onCancel={() => setDraft(null)}
          onSave={() =>
            void onSave(draft).then((saved) => {
              if (saved) {
                setDraft(null);
              }
            })
          }
        />
      ) : null}
      {notes.length > 0 ? (
        <ul data-testid="project-notes" className={LIST}>
          {notes.map((note) => (
            <li
              key={note.id}
              className="flex items-center gap-[var(--kern-space-3)] px-[var(--kern-space-2)] py-[var(--kern-space-2)]"
            >
              <button
                type="button"
                className="kern-focus-ring min-w-0 flex-1 cursor-pointer truncate text-left"
                onClick={() =>
                  setDraft({
                    id: note.id,
                    title: note.title,
                    body: note.body,
                    shared: note.shared,
                  })
                }
              >
                {note.title}
              </button>
              {note.shared ? (
                <Badge tone="info">{t("project.notes.shared")}</Badge>
              ) : null}
              <Button
                size="sm"
                variant="ghost"
                onClick={() => onDelete(note.id)}
              >
                {t("project.notes.delete")}
              </Button>
            </li>
          ))}
        </ul>
      ) : draft === null ? (
        <p className={MUTED}>{t("project.notes.empty")}</p>
      ) : null}
    </section>
  );
}

function KnowledgeError({ error }: { error: I18nKey | null }) {
  const { t } = useI18n();
  return error !== null ? (
    <p role="alert" className="text-[var(--kern-color-danger)]">
      {t(error)}
    </p>
  ) : null;
}

/** The context and the notes of the project, for the panel of a session. */
export function ProjectContextPanel({ projectId }: { projectId: string }) {
  const { knowledge, error, run } = useProjectKnowledge(projectId);
  return (
    <div
      data-testid="project-context-panel"
      className="flex flex-col gap-[var(--kern-space-6)]"
    >
      <KnowledgeError error={error} />
      {knowledge !== null ? (
        <>
          <ContextEditor
            value={knowledge.context}
            onSave={(context) =>
              run((client) =>
                client.request("project.context.set", { projectId, context }),
              )
            }
          />
          <NotesSection
            notes={knowledge.notes}
            onSave={(draft) =>
              run((client) =>
                client.request("project.note.save", {
                  projectId,
                  noteId: draft.id,
                  title: draft.title,
                  body: draft.body,
                  shared: draft.shared,
                }),
              )
            }
            onDelete={(noteId) =>
              void run((client) =>
                client.request("project.note.delete", { noteId }),
              )
            }
          />
        </>
      ) : null}
    </div>
  );
}

/** The memories of the project, for the panel of a session. */
export function ProjectMemoryPanel({ projectId }: { projectId: string }) {
  const { knowledge, error, run } = useProjectKnowledge(projectId);
  return (
    <div
      data-testid="project-memory-panel"
      className="flex flex-col gap-[var(--kern-space-4)]"
    >
      <KnowledgeError error={error} />
      {knowledge !== null ? (
        <MemoryList
          memories={knowledge.memories}
          onAdd={(text) =>
            run((client) =>
              client.request("project.memory.add", { projectId, text }),
            )
          }
          onDecide={(memoryId, accept) =>
            void run((client) =>
              client.request("project.memory.decide", { memoryId, accept }),
            )
          }
        />
      ) : null}
    </div>
  );
}

/** What the project knows: the context, the memories the agents propose, and notes. */
export function ProjectKnowledge({ projectId }: { projectId: string }) {
  const { t } = useI18n();
  const { knowledge, error, run } = useProjectKnowledge(projectId);
  return (
    <div
      data-testid="project-knowledge"
      className="flex flex-col gap-[var(--kern-space-6)]"
    >
      {error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(error)}
        </p>
      ) : null}
      {knowledge !== null ? (
        <>
          <ContextEditor
            value={knowledge.context}
            onSave={(context) =>
              run((client) =>
                client.request("project.context.set", { projectId, context }),
              )
            }
          />
          <MemoryList
            memories={knowledge.memories}
            onAdd={(text) =>
              run((client) =>
                client.request("project.memory.add", { projectId, text }),
              )
            }
            onDecide={(memoryId, accept) =>
              void run((client) =>
                client.request("project.memory.decide", { memoryId, accept }),
              )
            }
          />
          <NotesSection
            notes={knowledge.notes}
            onSave={(draft) =>
              run((client) =>
                client.request("project.note.save", {
                  projectId,
                  noteId: draft.id,
                  title: draft.title,
                  body: draft.body,
                  shared: draft.shared,
                }),
              )
            }
            onDelete={(noteId) =>
              void run((client) =>
                client.request("project.note.delete", { noteId }),
              )
            }
          />
        </>
      ) : null}
    </div>
  );
}
