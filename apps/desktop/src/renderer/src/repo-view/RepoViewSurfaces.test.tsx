import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { KerndClient } from "client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import { renderWithProviders } from "../testing/render-app";
import { FilesSurface } from "./FilesSurface";
import { RepoDiffSurface } from "./RepoDiffSurface";

// CodeMirror needs a real layout engine; a stand-in lets the test click a line.
vi.mock("./DiffEditor", () => ({
  DiffEditor: ({
    modified,
    onLineClick,
  }: {
    modified: string;
    onLineClick?: (line: number) => void;
  }) => (
    <div>
      <pre>{modified}</pre>
      {onLineClick === undefined ? null : (
        <button type="button" onClick={() => onLineClick(2)}>
          line 2
        </button>
      )}
    </div>
  ),
}));

afterEach(() => {
  cleanup();
  setKerndClientForTests(null);
});

interface Call {
  method: string;
  params: Record<string, unknown>;
}

function createClient(options: { deliveryRevision?: number | null } = {}) {
  const calls: Call[] = [];
  const diffs: Record<string, unknown[]> = {
    "repo-api": [
      {
        path: "src/api.rs",
        status: "modified",
        additions: 1,
        deletions: 0,
        binary: false,
        truncated: false,
        original: "fn a() {}\n",
        modified: "fn a() {}\nfn b() {}\n",
      },
    ],
    "repo-web": [
      {
        path: "src/web.ts",
        status: "added",
        additions: 1,
        deletions: 0,
        binary: false,
        truncated: false,
        original: "",
        modified: "export const web = 1;\n",
      },
    ],
  };
  const client = {
    start() {},
    close: async () => {},
    getStatus: () => "connected" as const,
    onStatus: () => () => {},
    getServerVersion: () => null,
    subscribe: () => () => {},
    on: () => () => {},
    reconnectNow() {},
    request: async (method: string, params: Record<string, unknown>) => {
      calls.push({ method, params });
      switch (method) {
        case "workspace.get":
          return {
            id: "ws-1",
            name: "Kern",
            repositories: [
              { id: "repo-api", workspaceId: "ws-1", name: "api", path: "/a" },
              { id: "repo-web", workspaceId: "ws-1", name: "web", path: "/w" },
            ],
          };
        case "feature.get":
          return {
            id: "feat-1",
            deliveryRevision:
              options.deliveryRevision === undefined
                ? 3
                : options.deliveryRevision,
            worktrees: [
              {
                repoId: "repo-api",
                path: "/wt/a",
                branch: "kern/x",
                state: "active",
              },
              {
                repoId: "repo-web",
                path: "/wt/w",
                branch: "kern/x",
                state: "active",
              },
            ],
          };
        case "git.diff":
          return {
            source: params.source,
            version: `v-${String(params.repoId)}-${String(params.source)}`,
            unchanged: false,
            files: diffs[String(params.repoId)] ?? [],
          };
        case "feature.request_change":
          return { id: "feat-1" };
        case "files.tree":
          return {
            version: "t1",
            unchanged: false,
            truncated: false,
            paths: ["README.md", "src/main.rs", "src/lib/util.rs"],
          };
        case "files.read":
          return {
            path: params.path,
            kind: String(params.path).endsWith(".md") ? "markdown" : "text",
            size: 10,
            content: String(params.path).endsWith(".md")
              ? "# Hello"
              : "fn main() {}",
          };
        default:
          throw new Error(`unexpected ${method}`);
      }
    },
  };
  setKerndClientForTests(client as unknown as KerndClient);
  return calls;
}

describe("diff surface", () => {
  it("shows the files of the repo, switches repo and source", async () => {
    const calls = createClient();
    renderWithProviders(
      <RepoDiffSurface workspaceId="ws-1" featureId="feat-1" />,
    );

    expect(await screen.findByText("src/api.rs")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "web" }));
    expect(await screen.findByText("src/web.ts")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Sin commitear" }));
    await waitFor(() =>
      expect(
        calls.some(
          (call) =>
            call.method === "git.diff" &&
            call.params.repoId === "repo-web" &&
            call.params.source === "uncommitted",
        ),
      ).toBe(true),
    );
  });

  it("turns a comment on a line into a change request for that repo's Developer", async () => {
    const calls = createClient();
    renderWithProviders(
      <RepoDiffSurface workspaceId="ws-1" featureId="feat-1" />,
    );
    await screen.findByText("src/api.rs");

    fireEvent.click(screen.getByRole("button", { name: "line 2" }));
    fireEvent.change(screen.getByLabelText("Comentario"), {
      target: { value: "Rename b to build" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Agregar comentario" }));
    fireEvent.click(
      screen.getByRole("button", { name: "Pedir cambio al Developer" }),
    );

    await waitFor(() =>
      expect(
        calls.some((call) => call.method === "feature.request_change"),
      ).toBe(true),
    );
    const request = calls.find(
      (call) => call.method === "feature.request_change",
    );
    expect(request?.params).toMatchObject({
      featureId: "feat-1",
      revision: 3,
      repoId: "repo-api",
    });
    const description = String(request?.params.description);
    expect(description).toContain("src/api.rs:2");
    expect(description).toContain("fn b() {}");
    expect(description).toContain("Rename b to build");
    expect(await screen.findByRole("status")).toBeTruthy();
  });

  it("cannot send comments before there is a delivery to review", async () => {
    const calls = createClient({ deliveryRevision: null });
    renderWithProviders(
      <RepoDiffSurface workspaceId="ws-1" featureId="feat-1" />,
    );
    await screen.findByText("src/api.rs");
    fireEvent.click(screen.getByRole("button", { name: "line 2" }));
    fireEvent.change(screen.getByLabelText("Comentario"), {
      target: { value: "x" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Agregar comentario" }));

    const send = screen.getByRole("button", {
      name: "Pedir cambio al Developer",
    });
    expect((send as HTMLButtonElement).disabled).toBe(true);
    expect(calls.some((call) => call.method === "feature.request_change")).toBe(
      false,
    );
  });

  it("without a task shows the uncommitted changes of the project's repos and offers no comments", async () => {
    const calls = createClient();
    renderWithProviders(
      <RepoDiffSurface
        workspaceId="ws-1"
        featureId={null}
        repoIds={["repo-web"]}
      />,
    );
    expect(await screen.findByText("src/web.ts")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "api" })).toBeNull();
    expect(screen.queryByRole("group", { name: "Fuente del diff" })).toBeNull();
    expect(screen.queryByRole("button", { name: "line 2" })).toBeNull();
    const diff = calls.find((call) => call.method === "git.diff");
    expect(diff?.params).toMatchObject({
      repoId: "repo-web",
      source: "uncommitted",
    });
    expect("featureId" in (diff?.params ?? {})).toBe(false);
  });
});

describe("files surface", () => {
  it("lists the tree, opens folders and shows a file", async () => {
    const calls = createClient();
    renderWithProviders(<FilesSurface workspaceId="ws-1" featureId="feat-1" />);

    fireEvent.click(await screen.findByRole("button", { name: /src/ }));
    fireEvent.click(await screen.findByRole("button", { name: "main.rs" }));
    await waitFor(() =>
      expect(screen.getByTestId("file-code").textContent).toBe("fn main() {}"),
    );
    expect(
      calls.find((call) => call.method === "files.read")?.params,
    ).toMatchObject({
      repoId: "repo-api",
      featureId: "feat-1",
      path: "src/main.rs",
    });
  });

  it("searches by path and renders Markdown", async () => {
    createClient();
    renderWithProviders(<FilesSurface workspaceId="ws-1" featureId="feat-1" />);
    await screen.findByRole("button", { name: "README.md" });

    fireEvent.change(screen.getByLabelText("Buscar archivo"), {
      target: { value: "util" },
    });
    expect(screen.queryByRole("button", { name: "README.md" })).toBeNull();
    expect(screen.getByRole("button", { name: "util.rs" })).toBeTruthy();

    fireEvent.change(screen.getByLabelText("Buscar archivo"), {
      target: { value: "readme" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "README.md" }));
    expect(await screen.findByRole("heading", { name: "Hello" })).toBeTruthy();
  });
});
