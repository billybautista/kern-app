import type { FilesReadResult } from "protocol-ts";
import { useEffect, useMemo, useState } from "react";
import { Input } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";
import { FileViewer } from "./FileViewer";
import {
  buildFileTree,
  type FileTreeNode,
  filterPaths,
} from "./file-tree-model";
import { RepoPicker } from "./RepoPicker";
import { useFeatureRepos } from "./use-feature-repos";
import { usePolledView } from "./use-polled-view";

function TreeNodes({
  nodes,
  depth,
  open,
  toggle,
  selected,
  select,
}: {
  nodes: readonly FileTreeNode[];
  depth: number;
  open: ReadonlySet<string>;
  toggle: (path: string) => void;
  selected: string | null;
  select: (path: string) => void;
}) {
  return (
    <ul>
      {nodes.map((node) => (
        <li key={`${node.kind}:${node.path}`}>
          <button
            type="button"
            style={{ paddingLeft: `${depth * 12 + 8}px` }}
            onClick={() =>
              node.kind === "folder" ? toggle(node.path) : select(node.path)
            }
            className="w-full cursor-pointer truncate rounded-[var(--kern-radius-sm)] py-0.5 text-left text-[length:var(--kern-font-size-xs)] hover:bg-[var(--kern-color-surface)] aria-[current=true]:bg-[var(--kern-color-accent-soft)]"
            aria-current={node.path === selected}
            aria-expanded={
              node.kind === "folder" ? open.has(node.path) : undefined
            }
          >
            {node.kind === "folder" ? (open.has(node.path) ? "▾ " : "▸ ") : ""}
            {node.name}
          </button>
          {node.kind === "folder" && open.has(node.path) ? (
            <TreeNodes
              nodes={node.children}
              depth={depth + 1}
              open={open}
              toggle={toggle}
              selected={selected}
              select={select}
            />
          ) : null}
        </li>
      ))}
    </ul>
  );
}

export interface FilesSurfaceProps {
  workspaceId: string | null;
  featureId: string | null;
  repoIds?: readonly string[] | null;
}

export function FilesSurface({
  workspaceId,
  featureId,
  repoIds = null,
}: FilesSurfaceProps) {
  const { t } = useI18n();
  const { repos } = useFeatureRepos(workspaceId, featureId, repoIds);
  const [chosenRepo, setChosenRepo] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const [selected, setSelected] = useState<string | null>(null);
  const [file, setFile] = useState<FilesReadResult | null>(null);
  const [fileError, setFileError] = useState<string | null>(null);

  const repoId =
    repos.find((repo) => repo.id === chosenRepo)?.id ?? repos[0]?.id ?? null;

  const tree = usePolledView(
    (knownVersion) => {
      if (workspaceId === null || repoId === null) {
        return Promise.reject(new Error("no repo"));
      }
      return getKerndClient().request("files.tree", {
        workspaceId,
        repoId,
        ...(featureId !== null ? { featureId } : {}),
        ...(knownVersion !== null ? { knownVersion } : {}),
      });
    },
    [workspaceId, repoId, featureId],
    2500,
  );

  // The open file is read again whenever the tree version changes: an edit
  // anywhere in the worktree moves it.
  const treeVersion = tree.data?.version ?? null;
  // biome-ignore lint/correctness/useExhaustiveDependencies: `treeVersion` is the refresh signal
  useEffect(() => {
    if (selected === null || workspaceId === null || repoId === null) {
      setFile(null);
      return;
    }
    let stop = false;
    void getKerndClient()
      .request("files.read", {
        workspaceId,
        repoId,
        ...(featureId !== null ? { featureId } : {}),
        path: selected,
      })
      .then((result) => {
        if (!stop) {
          setFile(result);
          setFileError(null);
        }
      })
      .catch((error: unknown) => {
        if (!stop) {
          setFile(null);
          setFileError(t(mapKerndErrorToI18nKey(error)));
        }
      });
    return () => {
      stop = true;
    };
  }, [selected, workspaceId, repoId, featureId, treeVersion, t]);

  const paths = tree.data?.paths ?? [];
  const searching = query.trim().length > 0;
  const matches = useMemo(() => filterPaths(paths, query), [paths, query]);
  const nodes = useMemo(
    () => buildFileTree(searching ? matches : paths),
    [paths, matches, searching],
  );
  const expanded = useMemo(() => {
    if (!searching) {
      return open;
    }
    const all = new Set<string>();
    for (const path of matches) {
      const parts = path.split("/");
      for (let index = 1; index < parts.length; index += 1) {
        all.add(parts.slice(0, index).join("/"));
      }
    }
    return all;
  }, [open, searching, matches]);

  function toggle(path: string): void {
    setOpen((current) => {
      const next = new Set(current);
      if (!next.delete(path)) {
        next.add(path);
      }
      return next;
    });
  }

  return (
    <div className="flex flex-col gap-[var(--kern-space-3)]">
      <RepoPicker
        repos={repos}
        value={repoId}
        onChange={(id) => {
          setChosenRepo(id);
          setSelected(null);
        }}
        label={t("repoView.repoLabel")}
      />
      <Input
        aria-label={t("files.search")}
        placeholder={t("files.search")}
        value={query}
        onChange={(event) => setQuery(event.target.value)}
      />
      {tree.errorKey !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(tree.errorKey)}
        </p>
      ) : null}
      {tree.loading && tree.data === null ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("repoView.loading")}
        </p>
      ) : null}
      {tree.data !== null && paths.length === 0 ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("files.empty")}
        </p>
      ) : null}
      {tree.data?.truncated === true ? (
        <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("files.truncatedTree")}
        </p>
      ) : null}
      <div className="max-h-64 overflow-y-auto">
        <TreeNodes
          nodes={nodes}
          depth={0}
          open={expanded}
          toggle={toggle}
          selected={selected}
          select={setSelected}
        />
      </div>
      {fileError !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {fileError}
        </p>
      ) : null}
      {file !== null ? (
        <FileViewer file={file} />
      ) : selected === null && paths.length > 0 ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("files.pickFile")}
        </p>
      ) : null}
    </div>
  );
}
