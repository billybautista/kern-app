import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, expect, it } from "vitest";
import {
  isAllowedExternalUrl,
  isAllowedRendererNavigation,
  isPathInsideRoot,
} from "./url-policy";

const ROOT = "/tmp/kern-app-renderer";
const CHILD = join(ROOT, "assets", "index.html");
const OUTSIDE = "/tmp/other-place/secret.txt";

describe("isAllowedExternalUrl", () => {
  it("allows http, https, and mailto for openExternal @AC-1", () => {
    expect(isAllowedExternalUrl("https://example.com/path")).toBe(true);
    expect(isAllowedExternalUrl("http://localhost:5173")).toBe(true);
    expect(isAllowedExternalUrl("mailto:user@example.com")).toBe(true);
  });

  it("rejects javascript, file, smb, custom, and malformed URLs for openExternal @AC-1", () => {
    expect(isAllowedExternalUrl("javascript:alert(1)")).toBe(false);
    expect(isAllowedExternalUrl("file:///etc/passwd")).toBe(false);
    expect(isAllowedExternalUrl("smb://server/share")).toBe(false);
    expect(isAllowedExternalUrl("myapp://open")).toBe(false);
    expect(isAllowedExternalUrl("not a url")).toBe(false);
    expect(isAllowedExternalUrl("")).toBe(false);
  });

  it("treats protocol capitalization canonically via URL.protocol @AC-1", () => {
    expect(isAllowedExternalUrl("HTTP://example.com")).toBe(true);
    expect(isAllowedExternalUrl("Https://example.com/x")).toBe(true);
    expect(isAllowedExternalUrl("Mailto:user@example.com")).toBe(true);
    expect(isAllowedExternalUrl("FILE:///tmp/x")).toBe(false);
  });
});

describe("isPathInsideRoot", () => {
  it("allows the root itself and descendants @AC-2", () => {
    expect(isPathInsideRoot(ROOT, ROOT)).toBe(true);
    expect(isPathInsideRoot(CHILD, ROOT)).toBe(true);
  });

  it("blocks paths outside the root including .. escapes @AC-2", () => {
    expect(isPathInsideRoot(OUTSIDE, ROOT)).toBe(false);
    expect(isPathInsideRoot(join(ROOT, "..", "escape.txt"), ROOT)).toBe(false);
    expect(isPathInsideRoot(join(ROOT, "a", "..", "..", "escape"), ROOT)).toBe(
      false,
    );
  });
});

describe("isAllowedRendererNavigation", () => {
  const rendererDevUrl = "http://localhost:5173";

  it("allows same-origin navigation when rendererDevUrl is set @AC-2", () => {
    expect(
      isAllowedRendererNavigation("http://localhost:5173/", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(true);
    expect(
      isAllowedRendererNavigation("http://localhost:5173/app", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(true);
  });

  it("blocks cross-origin and userinfo http(s) navigation @AC-2", () => {
    expect(
      isAllowedRendererNavigation("https://evil.example/", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(false);
    expect(
      isAllowedRendererNavigation("http://127.0.0.1:5173@evil.com/", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(false);
    expect(
      isAllowedRendererNavigation("http://user:pass@localhost:5173/", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(false);
  });

  it("blocks http(s) in-app navigation when rendererDevUrl is absent @AC-2", () => {
    expect(
      isAllowedRendererNavigation("http://localhost:5173/", {
        allowedFileRoot: ROOT,
      }),
    ).toBe(false);
    expect(
      isAllowedRendererNavigation("http://localhost:5173/", {
        allowedFileRoot: ROOT,
        rendererDevUrl: null,
      }),
    ).toBe(false);
    expect(
      isAllowedRendererNavigation("http://localhost:5173/", {
        allowedFileRoot: ROOT,
        rendererDevUrl: "",
      }),
    ).toBe(false);
  });

  it("allows file: URLs inside the allowed root and blocks outside and .. escapes @AC-2", () => {
    const insideUrl = pathToFileURL(CHILD).href;
    const rootUrl = pathToFileURL(ROOT).href;
    const outsideUrl = pathToFileURL(OUTSIDE).href;
    const escapeUrl = pathToFileURL(join(ROOT, "..", "escape.txt")).href;

    expect(
      isAllowedRendererNavigation(insideUrl, {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(true);
    expect(
      isAllowedRendererNavigation(rootUrl, {
        allowedFileRoot: ROOT,
      }),
    ).toBe(true);
    expect(
      isAllowedRendererNavigation(outsideUrl, {
        allowedFileRoot: ROOT,
      }),
    ).toBe(false);
    expect(
      isAllowedRendererNavigation(escapeUrl, {
        allowedFileRoot: ROOT,
      }),
    ).toBe(false);
  });

  it("rejects non-http(s)/file protocols and malformed URLs @AC-2", () => {
    expect(
      isAllowedRendererNavigation("javascript:alert(1)", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(false);
    expect(
      isAllowedRendererNavigation("mailto:user@example.com", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(false);
    expect(
      isAllowedRendererNavigation("not a url", {
        allowedFileRoot: ROOT,
        rendererDevUrl,
      }),
    ).toBe(false);
  });
});
