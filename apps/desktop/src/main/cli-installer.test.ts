import {
  chmodSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  CLI_INSTALL_CHANNEL,
  CLI_STATUS_CHANNEL,
  inspectCliLink,
  installCliLink,
  registerCliIpc,
} from "./cli-installer";
import type { IpcRegistryLike } from "./ipc-registry";

let root: string;
let linkDir: string;
let bundled: string;
let input: { linkDir: string; bundledBinary: string };

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "kern-cli-installer-"));
  linkDir = join(root, "bin");
  mkdirSync(linkDir);
  bundled = join(root, "Kern.app", "kern");
  mkdirSync(join(root, "Kern.app"));
  writeFileSync(bundled, "#!/bin/sh\n");
  input = { linkDir, bundledBinary: bundled };
});

afterEach(() => {
  chmodSync(linkDir, 0o755);
  rmSync(root, { recursive: true, force: true });
});

describe("installing the kern command", () => {
  it("creates a symlink to the bundled binary and then reports it installed", async () => {
    const before = await inspectCliLink(input);
    expect(before.state).toBe("not_installed");

    const installed = await installCliLink(input);
    expect(installed).toEqual({
      state: "installed",
      linkPath: join(linkDir, "kern"),
    });
    expect(readlinkSync(join(linkDir, "kern"))).toBe(bundled);
    expect((await inspectCliLink(input)).state).toBe("installed");
    expect((await installCliLink(input)).state).toBe("installed");
  });

  it("never touches a regular file with that name", async () => {
    const foreign = join(linkDir, "kern");
    writeFileSync(foreign, "somebody else's tool");

    const result = await installCliLink(input);

    expect(result).toEqual({ state: "taken", linkPath: foreign, by: "file" });
    expect(readFileSync(foreign, "utf8")).toBe("somebody else's tool");
    expect(lstatSync(foreign).isSymbolicLink()).toBe(false);
  });

  it("never touches a symlink to another tool, and says where it points", async () => {
    const other = join(root, "other-kern");
    writeFileSync(other, "other tool");
    const foreign = join(linkDir, "kern");
    symlinkSync(other, foreign);

    const result = await installCliLink(input);

    expect(result).toEqual({
      state: "taken",
      linkPath: foreign,
      by: "symlink",
      target: other,
    });
    expect(readlinkSync(foreign)).toBe(other);
  });

  it("does not replace a dangling symlink or a directory", async () => {
    const foreign = join(linkDir, "kern");
    symlinkSync(join(root, "gone"), foreign);
    expect((await installCliLink(input)).state).toBe("taken");
    expect(readlinkSync(foreign)).toBe(join(root, "gone"));

    rmSync(foreign);
    mkdirSync(foreign);
    expect(await installCliLink(input)).toMatchObject({
      state: "taken",
      by: "directory",
    });
    expect(lstatSync(foreign).isDirectory()).toBe(true);
  });

  it("gives the command to run when the folder is not writable", async () => {
    chmodSync(linkDir, 0o555);

    const result = await installCliLink(input);

    expect(result.state).toBe("manual");
    if (result.state === "manual") {
      expect(result.command).toBe(
        `sudo ln -s '${bundled}' '${join(linkDir, "kern")}'`,
      );
    }
    expect(() => lstatSync(join(linkDir, "kern"))).toThrow();
  });

  it("also creates the folder in the command when it does not exist", async () => {
    const missing = {
      linkDir: join(root, "no", "bin"),
      bundledBinary: bundled,
    };
    const result = await installCliLink(missing);
    expect(result.state).toBe("manual");
    if (result.state === "manual") {
      expect(result.command).toContain("sudo mkdir -p");
    }
  });

  it("is unavailable when the bundled binary does not exist", async () => {
    const result = await installCliLink({
      linkDir,
      bundledBinary: join(root, "missing"),
    });
    expect(result).toEqual({ state: "unavailable" });
    expect(() => lstatSync(join(linkDir, "kern"))).toThrow();
  });

  it("only answers frames of the app through its IPC handlers", async () => {
    const handlers = new Map<
      string,
      (event: { senderFrame: { url: string } | null }) => unknown
    >();
    const ipc: IpcRegistryLike = {
      handle: (channel, listener) => {
        handlers.set(channel, listener as never);
      },
      removeHandler: (channel) => {
        handlers.delete(channel);
      },
    };
    const unregister = registerCliIpc({
      ...input,
      ipc,
      isAllowed: (event) => event.senderFrame?.url === "file:///app",
    });

    expect(
      await handlers.get(CLI_STATUS_CHANNEL)?.({ senderFrame: null }),
    ).toEqual({
      state: "unavailable",
    });
    expect(
      await handlers.get(CLI_INSTALL_CHANNEL)?.({
        senderFrame: { url: "https://evil.example" },
      }),
    ).toEqual({ state: "unavailable" });
    expect(() => lstatSync(join(linkDir, "kern"))).toThrow();

    const ok = await handlers.get(CLI_INSTALL_CHANNEL)?.({
      senderFrame: { url: "file:///app" },
    });
    expect(ok).toMatchObject({ state: "installed" });
    unregister();
    expect(handlers.size).toBe(0);
  });
});
