import type { KerndEndpoint } from "../shared/kern-api";

export function webEndpointDefine(
  command: "build" | "serve",
  env: NodeJS.ProcessEnv,
): KerndEndpoint | null {
  if (command !== "serve") {
    return null;
  }
  const url = env.KERND_URL;
  const token = env.KERND_TOKEN;
  if (url === undefined || url.length === 0) {
    return null;
  }
  if (token === undefined || token.length === 0) {
    return null;
  }
  return { url, token };
}
