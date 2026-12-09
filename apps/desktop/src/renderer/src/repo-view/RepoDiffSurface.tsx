import type { DiffFileInfo, DiffSource } from "protocol-ts";
import { useEffect, useMemo, useState } from "react";
import { Badge, Button, Input, Textarea } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";
import { usePanelFocus } from "../state/right-panel-focus";
import { DiffEditor } from "./DiffEditor";
import {
  buildChangeRequests,
  filterDiffFiles,
  type LineComment,
  lineOfFile,
} from "./line-comments-model";
import { RepoPicker } from "./RepoPicker";
import { useFeatureRepos } from "./use-feature-repos";
import { usePolledView } from "./use-polled-view";

const SOURCES: Array<{
  id: DiffSource;
  labelKey:
    | "diff.source.feature"
    | "diff.source.lastStep"
    | "diff.source.uncommitted";
}> = [
  { id: "feature", labelKey: "diff.source.feature" },
  { id: "last_step", labelKey: "diff.source.lastStep" },
  { id: "uncommitted", labelKey: "diff.source.uncommitted" },
];

export interface RepoDiffSurfaceProps {
  workspaceId: string | null;
  featureId: string | null;
  /** Repos of the open project; used when there is no feature. */
  repoIds?: readonly string[] | null;
}

export function RepoDiffSurface({
  workspaceId,
  featureId,
  repoIds = null,
}: RepoDiffSurfaceProps) {
  const { t } = useI18n();
  const panelFocus = usePanelFocus();
  const { repos, deliveryRevision } = useFeatureRepos(
    workspaceId,
    featureId,
    repoIds,
  );
  const [chosenRepo, setChosenRepo] = useState<string | null>(null);
  const [source, setSource] = useState<DiffSource>("feature");
  const [query, setQuery] = useState("");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const focusPath = panelFocus.diffPath;
  // A file picked in the chat wins over the one chosen before.
  // biome-ignore lint/correctness/useExhaustiveDependencies: `focusPath` is the trigger
  useEffect(() => setSelectedPath(null), [focusPath]);
  const [comments, setComments] = useState<LineComment[]>([]);
  const [draft, setDraft] = useState<{
    path: string;
    line: number;
    text: string;
  } | null>(null);
  const [sending, setSending] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [sendError, setSendError] = useState<string | null>(null);

  const repoId =
    repos.find((repo) => repo.id === chosenRepo)?.id ?? repos[0]?.id ?? null;
  const repoNames = useMemo(
    () => Object.fromEntries(repos.map((repo) => [repo.id, repo.name])),
    [repos],
  );

  const view = usePolledView(
    (knownVersion) => {
      if (workspaceId === null || repoId === null) {
        return Promise.reject(new Error("no feature"));
      }
      return getKerndClient().request("git.diff", {
        workspaceId,
        ...(featureId !== null ? { featureId } : {}),
        repoId,
        source: featureId === null ? "uncommitted" : source,
        ...(knownVersion !== null ? { knownVersion } : {}),
      });
    },
    [workspaceId, featureId, repoId, source],
  );

  const files = view.data?.files ?? [];
  const visible = filterDiffFiles(files, query);
  const current: DiffFileInfo | null =
    visible.find((file) => file.path === selectedPath) ??
    (focusPath === null
      ? undefined
      : visible.find(
          (file) =>
            file.path === focusPath ||
            focusPath.endsWith(`/${file.path}`) ||
            file.path.endsWith(`/${focusPath}`),
        )) ??
    visible[0] ??
    null;
  const repoComments = comments.filter((comment) => comment.repoId === repoId);
  const canSend = deliveryRevision !== null;

  function addComment(): void {
    if (draft === null || repoId === null || draft.text.trim().length === 0) {
      return;
    }
    setComments((list) => [
      ...list,
      {
        id: `${list.length}-${Date.now()}`,
        repoId,
        path: draft.path,
        line: draft.line,
        text: draft.text,
      },
    ]);
    setDraft(null);
  }

  async function send(): Promise<void> {
    if (featureId === null || deliveryRevision === null || sending) {
      return;
    }
    const filesByRepo = new Map<string, DiffFileInfo[]>();
    if (repoId !== null) {
      filesByRepo.set(repoId, files);
    }
    const requests = buildChangeRequests(
      comments,
      repoNames,
      (repo, path, line) => {
        const file = filesByRepo
          .get(repo)
          ?.find((candidate) => candidate.path === path);
        return file === undefined ? null : lineOfFile(file, line);
      },
    );
    setSending(true);
    setSendError(null);
    setNotice(null);
    try {
      for (const request of requests) {
        await getKerndClient().request("feature.request_change", {
          featureId,
          revision: deliveryRevision,
          description: request.description,
          repoId: request.repoId,
        });
      }
      setNotice(
        t("diff.sent", {
          repo: requests
            .map((request) => repoNames[request.repoId] ?? request.repoId)
            .join(", "),
        }),
      );
      setComments([]);
    } catch (error) {
      setSendError(t(mapKerndErrorToI18nKey(error)));
    } finally {
      setSending(false);
    }
  }

  return (
    <div className="flex flex-col gap-[var(--kern-space-3)]">
      <RepoPicker
        repos={repos}
        value={repoId}
        onChange={setChosenRepo}
        label={t("repoView.repoLabel")}
      />
      {featureId !== null ? (
        <fieldset
          aria-label={t("diff.sourceLabel")}
          className="m-0 flex min-w-0 flex-wrap gap-[var(--kern-space-1)] border-0 p-0"
        >
          {SOURCES.map((entry) => (
            <Button
              key={entry.id}
              size="sm"
              variant={entry.id === source ? "secondary" : "ghost"}
              aria-pressed={entry.id === source}
              onClick={() => {
                setSource(entry.id);
                setSelectedPath(null);
              }}
            >
              {t(entry.labelKey)}
            </Button>
          ))}
        </fieldset>
      ) : null}
      <Input
        aria-label={t("diff.search")}
        placeholder={t("diff.search")}
        value={query}
        onChange={(event) => setQuery(event.target.value)}
      />
      {view.errorKey !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(view.errorKey)}
        </p>
      ) : null}
      {view.loading && view.data === null ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("repoView.loading")}
        </p>
      ) : null}
      {view.data !== null && files.length === 0 ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("diff.empty")}
        </p>
      ) : null}
      {visible.length > 0 ? (
        <ul
          aria-label={t("diff.files")}
          className="flex max-h-40 flex-col overflow-y-auto"
        >
          {visible.map((file) => (
            <li key={file.path}>
              <button
                type="button"
                aria-current={file.path === current?.path}
                onClick={() => setSelectedPath(file.path)}
                className="flex w-full cursor-pointer items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-1 text-left text-[length:var(--kern-font-size-xs)] hover:bg-[var(--kern-color-surface)] aria-[current=true]:bg-[var(--kern-color-accent-soft)]"
              >
                <span className="truncate">{file.path}</span>
                <span className="shrink-0 text-[var(--kern-color-text-muted)]">
                  +{file.additions} −{file.deletions}
                </span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      {current !== null ? (
        current.binary ? (
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("diff.binary")}
          </p>
        ) : current.truncated ? (
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("diff.truncated")}
          </p>
        ) : (
          <DiffEditor
            original={current.original}
            modified={current.modified}
            onLineClick={
              featureId === null
                ? undefined
                : (line) => setDraft({ path: current.path, line, text: "" })
            }
          />
        )
      ) : null}
      {draft !== null ? (
        <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border)] p-[var(--kern-space-2)]">
          <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
            {t("diff.commentOn", { path: draft.path, line: draft.line })}
          </span>
          <Textarea
            aria-label={t("diff.commentLabel")}
            value={draft.text}
            onChange={(event) =>
              setDraft({ ...draft, text: event.target.value })
            }
          />
          <div className="flex gap-[var(--kern-space-2)]">
            <Button
              size="sm"
              onClick={addComment}
              disabled={draft.text.trim().length === 0}
            >
              {t("diff.commentAdd")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>
              {t("diff.commentCancel")}
            </Button>
          </div>
        </div>
      ) : null}
      {comments.length > 0 ? (
        <section
          aria-label={t("diff.comments", { count: comments.length })}
          className="flex flex-col gap-[var(--kern-space-2)]"
        >
          <div className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]">
            <strong>{t("diff.comments", { count: comments.length })}</strong>
            {repoComments.length !== comments.length ? (
              <Badge>{t("diff.otherRepos")}</Badge>
            ) : null}
          </div>
          <ul className="flex flex-col gap-[var(--kern-space-1)]">
            {comments.map((comment) => (
              <li
                key={comment.id}
                className="flex items-start justify-between gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)]"
              >
                <span>
                  <code>
                    {comment.path}:{comment.line}
                  </code>{" "}
                  — {comment.text}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={t("diff.commentRemove", {
                    path: comment.path,
                    line: comment.line,
                  })}
                  onClick={() =>
                    setComments((list) =>
                      list.filter((item) => item.id !== comment.id),
                    )
                  }
                >
                  ×
                </Button>
              </li>
            ))}
          </ul>
          <Button
            size="sm"
            onClick={() => void send()}
            disabled={!canSend || sending}
          >
            {sending ? t("diff.sending") : t("diff.send")}
          </Button>
          {!canSend ? (
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("diff.needsDelivery")}
            </p>
          ) : null}
        </section>
      ) : null}
      {sendError !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {sendError}
        </p>
      ) : null}
      {notice !== null ? (
        <p role="status" className="text-[length:var(--kern-font-size-sm)]">
          {notice}
        </p>
      ) : null}
    </div>
  );
}
