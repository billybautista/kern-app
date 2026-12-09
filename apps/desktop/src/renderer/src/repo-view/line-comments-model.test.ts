import type { DiffFileInfo } from "protocol-ts";
import { describe, expect, it } from "vitest";
import { buildFileTree, filterPaths } from "./file-tree-model";
import {
  buildChangeRequests,
  filterDiffFiles,
  lineOfFile,
} from "./line-comments-model";

function file(path: string, original: string, modified: string): DiffFileInfo {
  return {
    path,
    status: "modified",
    additions: 1,
    deletions: 0,
    binary: false,
    truncated: false,
    original,
    modified,
  };
}

describe("buildChangeRequests", () => {
  it("makes one request per repo, so each reaches its own Developer", () => {
    const requests = buildChangeRequests(
      [
        { id: "1", repoId: "api", path: "src/a.rs", line: 3, text: "rename" },
        { id: "2", repoId: "web", path: "src/b.ts", line: 1, text: "type it" },
        { id: "3", repoId: "api", path: "src/a.rs", line: 1, text: "doc" },
      ],
      { api: "API", web: "Web" },
      (_repo, path, line) => `${path}#${line}`,
    );
    expect(requests.map((request) => request.repoId)).toEqual(["api", "web"]);
    const api = requests[0]?.description ?? "";
    expect(api).toContain("diff of API");
    expect(api.indexOf("src/a.rs:1")).toBeLessThan(api.indexOf("src/a.rs:3"));
    expect(api).toContain("> src/a.rs#3");
    expect(requests[1]?.description).not.toContain("rename");
  });

  it("works without the quoted line when it no longer exists", () => {
    const [request] = buildChangeRequests(
      [{ id: "1", repoId: "api", path: "a", line: 9, text: "gone" }],
      {},
      () => null,
    );
    expect(request?.description).toContain("a:9\n  gone");
  });
});

describe("diff helpers", () => {
  it("reads a line of the new side", () => {
    const changed = file("a.ts", "x", "one\n  two  \nthree");
    expect(lineOfFile(changed, 2)).toBe("two");
    expect(lineOfFile(changed, 9)).toBeNull();
  });

  it("filters files by path or content on either side", () => {
    const files = [file("a.ts", "", "needle"), file("b.ts", "old thing", "x")];
    expect(filterDiffFiles(files, "needle").map((f) => f.path)).toEqual([
      "a.ts",
    ]);
    expect(filterDiffFiles(files, "OLD").map((f) => f.path)).toEqual(["b.ts"]);
    expect(filterDiffFiles(files, "").length).toBe(2);
  });
});

describe("file tree", () => {
  it("nests paths, with folders before files", () => {
    const tree = buildFileTree([
      "z.txt",
      "src/b.ts",
      "src/a.ts",
      "src/lib/x.ts",
    ]);
    expect(tree.map((node) => `${node.kind}:${node.name}`)).toEqual([
      "folder:src",
      "file:z.txt",
    ]);
    const src = tree[0];
    expect(src?.children.map((node) => node.name)).toEqual([
      "lib",
      "a.ts",
      "b.ts",
    ]);
    expect(src?.children[0]?.children[0]?.path).toBe("src/lib/x.ts");
  });

  it("filters paths without caring about case", () => {
    expect(filterPaths(["src/App.tsx", "README.md"], "app")).toEqual([
      "src/App.tsx",
    ]);
  });
});
