export interface FileTreeNode {
  name: string;
  /** Path from the worktree root; for a folder, without a trailing slash. */
  path: string;
  kind: "file" | "folder";
  children: FileTreeNode[];
}

/** Folders first, then files, each in alphabetical order. */
export function buildFileTree(paths: readonly string[]): FileTreeNode[] {
  const root: FileTreeNode = {
    name: "",
    path: "",
    kind: "folder",
    children: [],
  };
  for (const path of paths) {
    const parts = path.split("/").filter((part) => part.length > 0);
    let node = root;
    parts.forEach((name, index) => {
      const isFile = index === parts.length - 1;
      const childPath = parts.slice(0, index + 1).join("/");
      let child = node.children.find(
        (candidate) =>
          candidate.name === name &&
          candidate.kind === (isFile ? "file" : "folder"),
      );
      if (child === undefined) {
        child = {
          name,
          path: childPath,
          kind: isFile ? "file" : "folder",
          children: [],
        };
        node.children.push(child);
      }
      node = child;
    });
  }
  sortTree(root);
  return root.children;
}

function sortTree(node: FileTreeNode): void {
  node.children.sort((a, b) =>
    a.kind === b.kind
      ? a.name.localeCompare(b.name)
      : a.kind === "folder"
        ? -1
        : 1,
  );
  for (const child of node.children) {
    sortTree(child);
  }
}

/** Case-insensitive match on any part of the path. Empty query keeps all. */
export function filterPaths(paths: readonly string[], query: string): string[] {
  const needle = query.trim().toLowerCase();
  if (needle.length === 0) {
    return [...paths];
  }
  return paths.filter((path) => path.toLowerCase().includes(needle));
}
