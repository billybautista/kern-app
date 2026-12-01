export interface KernVersions {
  electron: string;
  chrome: string;
  node: string;
  app: string;
}

export interface KernApi {
  platform: string;
  versions: KernVersions;
}
