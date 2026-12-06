export interface TerminalBackend {
  open(element: HTMLElement): void;
  write(text: string): void;
  reset(): void;
  dispose(): void;
  fit(): { cols: number; rows: number } | null;
  find(query: string): void;
  getSelection(): string;
  focus(): void;
}

export type TerminalBackendFactory = () => TerminalBackend;
