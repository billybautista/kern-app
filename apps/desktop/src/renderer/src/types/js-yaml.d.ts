declare module "js-yaml" {
  export function load(input: string): unknown;

  export class YAMLException extends Error {
    readonly reason: string;
    readonly mark: { line: number; column: number };
  }
}
