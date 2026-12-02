export declare class PluginRpcError extends Error {
  readonly code: number;
  readonly data: Record<string, unknown>;
  constructor(
    code: number,
    message: string,
    options?: {
      retryAfterMs?: number;
      data?: Record<string, unknown>;
    }
  );
}

export declare function assertMatchesRule(
  ruleName: string,
  value: unknown,
  errorCode?: number
): void;
