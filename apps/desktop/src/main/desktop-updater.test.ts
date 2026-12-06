import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import {
  createServer,
  type IncomingMessage,
  type ServerResponse,
} from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { offerPendingUpdate } from "./update-install";

/** Must stay equal to scripts/mac-update-manifests.ts. The release test locks the constants. */
const MAC_STABLE_MANIFEST = "latest-mac.yml";
const MAC_BETA_MANIFEST = "beta-mac.yml";

const native = vi.hoisted(() => {
  const { EventEmitter: Emitter } =
    require("node:events") as typeof import("node:events");
  const http = require("node:http") as typeof import("node:http");
  const https = require("node:https") as typeof import("node:https");
  const { createRequire } =
    require("node:module") as typeof import("node:module");
  const autoUpdater = new Emitter() as InstanceType<typeof Emitter> & {
    setFeedURL: ReturnType<typeof vi.fn>;
    checkForUpdates: ReturnType<typeof vi.fn>;
    quitAndInstall: ReturnType<typeof vi.fn>;
  };
  autoUpdater.setFeedURL = vi.fn();
  autoUpdater.checkForUpdates = vi.fn();
  autoUpdater.quitAndInstall = vi.fn();
  const electron = {
    autoUpdater,
    app: {
      isPackaged: true,
      getVersion: () => "0.0.0",
      getName: () => "Kern",
      whenReady: () => Promise.resolve(),
      getPath: () => "/tmp",
      getAppPath: () => "/tmp",
      quit: () => {},
      relaunch: () => {},
      once: () => {},
    },
    session: {
      fromPartition: () => ({}),
    },
    net: {
      request(options: {
        protocol?: string;
        session?: unknown;
        redirect?: unknown;
      }) {
        const protocol = options.protocol ?? "http:";
        const lib = protocol === "https:" ? https : http;
        const requestOptions = { ...options };
        delete requestOptions.session;
        delete requestOptions.redirect;
        return lib.request(requestOptions);
      },
    },
  };
  // electron-updater loads Electron with Node's require, which does not see vi.mock.
  const nodeRequire = createRequire(import.meta.url);
  const electronPath = nodeRequire.resolve("electron");
  nodeRequire.cache[electronPath] = {
    id: electronPath,
    filename: electronPath,
    loaded: true,
    exports: electron,
  } as NodeModule;
  return { autoUpdater, electron };
});

vi.mock("electron", () => native.electron);

import {
  channelForVersion,
  createDesktopUpdater,
  type DesktopUpdater,
  shouldEnableDesktopUpdater,
  type TestFeed,
} from "./desktop-updater";

const closers: Array<() => Promise<void> | void> = [];

afterEach(async () => {
  native.autoUpdater.checkForUpdates.mockClear();
  const pending = closers.splice(0).reverse();
  for (const close of pending) {
    await close();
  }
});

function sha512(body: Buffer): string {
  return createHash("sha512").update(body).digest("base64");
}

function manifest(
  version: string,
  file: string,
  digest: string,
  size: number,
): string {
  return [
    `version: ${version}`,
    "files:",
    `  - url: ${file}`,
    `    sha512: ${digest}`,
    `    size: ${size}`,
    `path: ${file}`,
    `sha512: ${digest}`,
    "releaseDate: '2026-01-01T00:00:00.000Z'",
    "",
  ].join("\n");
}

function atom(entries: Array<{ tag: string; title: string }>): string {
  const body = entries
    .map(
      (entry) =>
        `<entry><title>${entry.title}</title><link href="https://github.com/kern/desktop/releases/tag/${entry.tag}"/><content>notes</content></entry>`,
    )
    .join("");
  return `<?xml version="1.0" encoding="UTF-8"?><feed>${body}</feed>`;
}

function sendBytes(
  req: IncomingMessage,
  res: ServerResponse,
  body: Buffer,
  type: string,
): void {
  const header = req.headers.range;
  if (header === undefined) {
    res.writeHead(200, { "Content-Type": type, "Content-Length": body.length });
    res.end(body);
    return;
  }
  const match = /^bytes=(\d+)-(\d*)$/.exec(header);
  if (match === null || match[1] === undefined) {
    res.writeHead(416);
    res.end();
    return;
  }
  const start = Number(match[1]);
  const end =
    match[2] === undefined || match[2] === ""
      ? body.length - 1
      : Number(match[2]);
  const slice = body.subarray(start, end + 1);
  res.writeHead(206, {
    "Content-Type": type,
    "Content-Length": slice.length,
    "Content-Range": `bytes ${start}-${end}/${body.length}`,
  });
  res.end(slice);
}

async function serve(
  handler: (req: IncomingMessage, res: ServerResponse) => void,
): Promise<{
  port: number;
  requests: string[];
  close: () => Promise<void>;
}> {
  const requests: string[] = [];
  const server = createServer((req, res) => {
    requests.push((req.url ?? "").split("?")[0] ?? "");
    handler(req, res);
  });
  await new Promise<void>((resolve) => {
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const address = server.address();
  if (address === null || typeof address === "string") {
    throw new Error("test server has no port");
  }
  const close = () =>
    new Promise<void>((resolve, reject) => {
      server.closeAllConnections();
      server.close((error) => (error ? reject(error) : resolve()));
    });
  closers.push(close);
  return { port: address.port, requests, close };
}

function track(updater: DesktopUpdater, directory: string): void {
  closers.push(() => {
    updater.close();
    rmSync(directory, { recursive: true, force: true });
  });
}

function updaterFor(
  version: string,
  feed: TestFeed,
  autoDownload = true,
): DesktopUpdater {
  const root = mkdtempSync(join(tmpdir(), "kern-updater-"));
  writeFileSync(
    join(root, "app-update.yml"),
    "provider: generic\nurl: http://127.0.0.1:9/\nupdaterCacheDirName: kern-test\n",
  );
  const updater = createDesktopUpdater({
    version,
    platform: "darwin",
    isPackaged: true,
    resourcesPath: root,
    userDataPath: join(root, "user"),
    cachePath: join(root, "cache"),
    testFeed: feed,
    autoDownload,
  });
  track(updater, root);
  return updater;
}

describe("update channel", () => {
  it("uses latest for a stable version and beta for a numbered beta", () => {
    expect(channelForVersion("1.2.3")).toEqual({
      channel: "latest",
      allowPrerelease: false,
    });
    expect(channelForVersion("1.2.3-beta.0")).toEqual({
      channel: "beta",
      allowPrerelease: true,
    });
    expect(channelForVersion("1.2.3-beta")).toEqual({
      channel: "latest",
      allowPrerelease: false,
    });
  });

  it("stays off unless the macOS app is packaged with an update config", () => {
    expect(
      shouldEnableDesktopUpdater({
        platform: "darwin",
        isPackaged: false,
        resourcesPath: "/missing",
      }),
    ).toBe(false);
    expect(
      shouldEnableDesktopUpdater({
        platform: "linux",
        isPackaged: true,
        resourcesPath: "/missing",
      }),
    ).toBe(false);
    const root = mkdtempSync(join(tmpdir(), "kern-update-config-"));
    try {
      expect(
        shouldEnableDesktopUpdater({
          platform: "darwin",
          isPackaged: true,
          resourcesPath: root,
        }),
      ).toBe(false);
      writeFileSync(join(root, "app-update.yml"), "provider: github\n");
      expect(
        shouldEnableDesktopUpdater({
          platform: "darwin",
          isPackaged: true,
          resourcesPath: root,
        }),
      ).toBe(true);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

describe.skipIf(process.platform !== "darwin")("loopback updater", () => {
  const savedToken = process.env.GH_TOKEN;
  const savedGithubToken = process.env.GITHUB_TOKEN;

  beforeEach(() => {
    delete process.env.GH_TOKEN;
    delete process.env.GITHUB_TOKEN;
  });

  afterEach(() => {
    if (savedToken === undefined) {
      delete process.env.GH_TOKEN;
    } else {
      process.env.GH_TOKEN = savedToken;
    }
    if (savedGithubToken === undefined) {
      delete process.env.GITHUB_TOKEN;
    } else {
      process.env.GITHUB_TOKEN = savedGithubToken;
    }
  });

  it("downloads a verified zip and waits for an explicit install", async () => {
    const zip = Buffer.from("kern-universal-zip");
    const digest = sha512(zip);
    const file = "Kern-1.1.0-universal-mac.zip";
    const server = await serve((req, res) => {
      const path = (req.url ?? "").split("?")[0];
      if (path === "/updates/latest-mac.yml") {
        sendBytes(
          req,
          res,
          Buffer.from(manifest("1.1.0", file, digest, zip.length)),
          "text/yaml",
        );
        return;
      }
      if (path === `/updates/${file}`) {
        sendBytes(req, res, zip, "application/zip");
        return;
      }
      res.writeHead(404);
      res.end();
    });
    const updater = updaterFor("1.0.0", {
      provider: "generic",
      url: `http://127.0.0.1:${server.port}/updates/`,
    });
    await updater.check();
    expect(updater.getPhase()).toEqual({
      phase: "downloaded",
      version: "1.1.0",
    });
    expect(updater.pendingVersion()).toBe("1.1.0");
    expect(updater.installsOnQuit).toBe(false);
    expect(native.autoUpdater.checkForUpdates).not.toHaveBeenCalled();

    const order: string[] = [];
    const outcome = await offerPendingUpdate({
      version: updater.pendingVersion(),
      warning: null,
      queryActivity: () => Promise.resolve({ kind: "idle" }),
      showDialog: () => Promise.resolve("confirm"),
      shutdownOnce: async () => {
        order.push("shutdown");
      },
      install: () => {
        order.push("install");
        updater.install();
      },
    });
    expect(outcome.result).toBe("installed");
    expect(order).toEqual(["shutdown", "install"]);
    expect(native.autoUpdater.checkForUpdates).toHaveBeenCalledOnce();
  });

  it("rejects a zip whose checksum does not match and does not install it", async () => {
    const zip = Buffer.from("not-the-bytes-in-the-manifest");
    const file = "Kern-1.1.0-universal-mac.zip";
    const server = await serve((req, res) => {
      const path = (req.url ?? "").split("?")[0];
      if (path === "/updates/latest-mac.yml") {
        sendBytes(
          req,
          res,
          Buffer.from(
            manifest("1.1.0", file, sha512(Buffer.from("other")), zip.length),
          ),
          "text/yaml",
        );
        return;
      }
      if (path === `/updates/${file}`) {
        sendBytes(req, res, zip, "application/zip");
        return;
      }
      res.writeHead(404);
      res.end();
    });
    const updater = updaterFor("1.0.0", {
      provider: "generic",
      url: `http://127.0.0.1:${server.port}/updates/`,
    });
    await updater.check();
    expect(updater.getPhase().phase).toBe("error");
    expect(updater.pendingVersion()).toBeNull();
    expect(native.autoUpdater.checkForUpdates).not.toHaveBeenCalled();
    expect(() => updater.install()).toThrow(/ready to install/);
  });

  it("keeps working after a feed error and downloads on a later check", async () => {
    const zip = Buffer.from("retry-zip");
    const digest = sha512(zip);
    const file = "Kern-1.2.0-universal-mac.zip";
    let fail = true;
    const server = await serve((req, res) => {
      const path = (req.url ?? "").split("?")[0];
      if (path === "/updates/latest-mac.yml") {
        if (fail) {
          res.writeHead(500);
          res.end("unavailable");
          return;
        }
        sendBytes(
          req,
          res,
          Buffer.from(manifest("1.2.0", file, digest, zip.length)),
          "text/yaml",
        );
        return;
      }
      if (path === `/updates/${file}`) {
        sendBytes(req, res, zip, "application/zip");
        return;
      }
      res.writeHead(404);
      res.end();
    });
    const updater = updaterFor("1.0.0", {
      provider: "generic",
      url: `http://127.0.0.1:${server.port}/updates/`,
    });
    await updater.check();
    expect(updater.getPhase().phase).toBe("error");
    expect(updater.pendingVersion()).toBeNull();
    fail = false;
    await updater.check();
    expect(updater.pendingVersion()).toBe("1.2.0");
    expect(native.autoUpdater.checkForUpdates).not.toHaveBeenCalled();
  });

  it("does not download a version older than the one installed", async () => {
    const zip = Buffer.from("old-zip");
    const file = "Kern-1.0.0-universal-mac.zip";
    const server = await serve((req, res) => {
      const path = (req.url ?? "").split("?")[0];
      if (path === "/updates/latest-mac.yml") {
        sendBytes(
          req,
          res,
          Buffer.from(manifest("1.0.0", file, sha512(zip), zip.length)),
          "text/yaml",
        );
        return;
      }
      if (path === `/updates/${file}`) {
        sendBytes(req, res, zip, "application/zip");
        return;
      }
      res.writeHead(404);
      res.end();
    });
    const updater = updaterFor("1.2.0", {
      provider: "generic",
      url: `http://127.0.0.1:${server.port}/updates/`,
    });
    await updater.check();
    expect(updater.pendingVersion()).toBeNull();
    expect(server.requests.some((path) => path.endsWith(".zip"))).toBe(false);
    expect(native.autoUpdater.checkForUpdates).not.toHaveBeenCalled();
  });

  it("gives a stable install only the stable release", async () => {
    const server = await serve((req, res) => {
      const path = (req.url ?? "").split("?")[0] ?? "";
      if (path.endsWith("/releases.atom")) {
        sendBytes(
          req,
          res,
          Buffer.from(
            atom([
              { tag: "v1.4.0-beta.1", title: "beta" },
              { tag: "v1.3.0", title: "stable" },
              { tag: "v1.5.0-alpha.1", title: "alpha" },
            ]),
          ),
          "application/xml",
        );
        return;
      }
      if (path.endsWith("/releases/latest")) {
        sendBytes(
          req,
          res,
          Buffer.from(JSON.stringify({ tag_name: "v1.3.0" })),
          "application/json",
        );
        return;
      }
      if (path.endsWith(`/${MAC_STABLE_MANIFEST}`)) {
        sendBytes(
          req,
          res,
          Buffer.from(
            manifest(
              "1.3.0",
              "Kern-1.3.0-universal-mac.zip",
              sha512(Buffer.from("x")),
              1,
            ),
          ),
          "text/yaml",
        );
        return;
      }
      res.writeHead(404);
      res.end();
    });
    const updater = updaterFor(
      "1.2.0",
      {
        provider: "github",
        owner: "kern",
        repo: "desktop",
        protocol: "http",
        host: `127.0.0.1:${server.port}`,
      },
      false,
    );
    await updater.check();
    expect(updater.remoteVersion()).toBe("1.3.0");
    expect(
      server.requests.some((path) => path.endsWith(MAC_BETA_MANIFEST)),
    ).toBe(false);
    expect(
      server.requests.some((path) => path.endsWith(MAC_STABLE_MANIFEST)),
    ).toBe(true);
    expect(updater.pendingVersion()).toBeNull();
  });

  it("lets a beta install take the first eligible beta and fall back to latest-mac.yml", async () => {
    const server = await serve((req, res) => {
      const path = (req.url ?? "").split("?")[0] ?? "";
      if (path.endsWith("/releases.atom")) {
        sendBytes(
          req,
          res,
          Buffer.from(
            atom([
              { tag: "v1.4.0-alpha.1", title: "alpha" },
              { tag: "v1.3.0-beta.2", title: "beta" },
              { tag: "v9.0.0", title: "stable later in the feed" },
            ]),
          ),
          "application/xml",
        );
        return;
      }
      if (path.endsWith(`/${MAC_BETA_MANIFEST}`)) {
        sendBytes(
          req,
          res,
          Buffer.from(
            manifest(
              "1.3.0-beta.2",
              "Kern-1.3.0-beta.2-universal-mac.zip",
              sha512(Buffer.from("x")),
              1,
            ),
          ),
          "text/yaml",
        );
        return;
      }
      res.writeHead(404);
      res.end();
    });
    const beta = updaterFor(
      "1.2.0-beta.1",
      {
        provider: "github",
        owner: "kern",
        repo: "desktop",
        protocol: "http",
        host: `127.0.0.1:${server.port}`,
      },
      false,
    );
    await beta.check();
    expect(beta.remoteVersion()).toBe("1.3.0-beta.2");
    const betaFile = server.requests.find((path) => path.endsWith(".yml"));
    expect(betaFile?.endsWith(MAC_BETA_MANIFEST)).toBe(true);
    expect(betaFile).toContain("/v1.3.0-beta.2/");

    const fallback = await serve((req, res) => {
      const path = (req.url ?? "").split("?")[0] ?? "";
      if (path.endsWith("/releases.atom")) {
        sendBytes(
          req,
          res,
          Buffer.from(atom([{ tag: "v1.3.0", title: "stable" }])),
          "application/xml",
        );
        return;
      }
      if (path.endsWith(MAC_BETA_MANIFEST)) {
        res.writeHead(404);
        res.end();
        return;
      }
      if (path.endsWith(MAC_STABLE_MANIFEST)) {
        sendBytes(
          req,
          res,
          Buffer.from(
            manifest(
              "1.3.0",
              "Kern-1.3.0-universal-mac.zip",
              sha512(Buffer.from("x")),
              1,
            ),
          ),
          "text/yaml",
        );
        return;
      }
      res.writeHead(404);
      res.end();
    });
    const stableForBeta = updaterFor(
      "1.2.0-beta.5",
      {
        provider: "github",
        owner: "kern",
        repo: "desktop",
        protocol: "http",
        host: `127.0.0.1:${fallback.port}`,
      },
      false,
    );
    await stableForBeta.check();
    const yml = fallback.requests.filter((path) => path.endsWith(".yml"));
    expect(yml.map((path) => path.split("/").pop())).toEqual([
      MAC_BETA_MANIFEST,
      MAC_STABLE_MANIFEST,
    ]);
    expect(stableForBeta.remoteVersion()).toBe("1.3.0");
  });
});
