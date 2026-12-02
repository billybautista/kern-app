import { describe, expect, it } from "vitest";
import { webEndpointDefine } from "./web-endpoint-define";

describe("webEndpointDefine @AC-15", () => {
  it("returns endpoint in serve when env is set", () => {
    const endpoint = webEndpointDefine("serve", {
      KERND_URL: "ws://127.0.0.1:1234/ws",
      KERND_TOKEN: "secret",
    });
    expect(endpoint).toEqual({
      url: "ws://127.0.0.1:1234/ws",
      token: "secret",
    });
  });

  it("returns null in build mode", () => {
    const endpoint = webEndpointDefine("build", {
      KERND_URL: "ws://127.0.0.1:1234/ws",
      KERND_TOKEN: "secret",
    });
    expect(endpoint).toBeNull();
  });

  it("returns null in serve without env", () => {
    expect(webEndpointDefine("serve", {})).toBeNull();
  });
});
