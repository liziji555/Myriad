export interface AvatarEngine {
  pet(on: boolean, side?: number): void;
  poke(): void;
}

export interface LiveMarkOptions {
  look?: { shape: string; color: string };
  def?: unknown;
  size?: number;
  seed?: number;
  live?: boolean;
  state?: string;
  canvas?: boolean;
  follow?: boolean;
}

export class LiveMark {
  constructor(host: HTMLElement, options: LiveMarkOptions);
  inkEpoch: number;
  update(options: LiveMarkOptions): void;
  act(fn: (engine: AvatarEngine) => void): void;
  destroy(): void;
}
