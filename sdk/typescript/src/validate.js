import { ERROR_CODES, VALIDATION_RULES } from "./generated.js";

export class PluginRpcError extends Error {
  /**
   * @param {number} code
   * @param {string} message
   * @param {{ retryAfterMs?: number, data?: Record<string, unknown> }} [options]
   */
  constructor(code, message, options = {}) {
    super(message);
    this.name = "PluginRpcError";
    this.code = code;
    this.data = options.data ? { ...options.data } : {};
    if (options.retryAfterMs !== undefined) {
      this.data.retry_after_ms = options.retryAfterMs;
    }
  }
}

function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function matchesType(value, rule) {
  switch (rule.type) {
    case "any":
      return true;
    case "string":
      return typeof value === "string";
    case "integer":
      return typeof value === "number" && Number.isInteger(value);
    case "number":
      return typeof value === "number" && Number.isFinite(value);
    case "boolean":
      return typeof value === "boolean";
    case "array":
      return Array.isArray(value);
    case "object":
      return isPlainObject(value);
    case "rpc_id":
      return (typeof value === "number" && Number.isInteger(value)) || typeof value === "string";
    default:
      return true;
  }
}

/**
 * Validate a payload against a named schema rule generated from `protocol/plugin/v1/*.schema.json`.
 * Throws `PluginRpcError(-32602, ...)` when input parameters fail validation.
 * @param {string} ruleName
 * @param {unknown} value
 * @param {number} [errorCode]
 */
export function assertMatchesRule(ruleName, value, errorCode = ERROR_CODES.INVALID_PARAMS) {
  const rule = VALIDATION_RULES[ruleName];
  if (!rule) return;
  if (!isPlainObject(value)) {
    throw new PluginRpcError(errorCode, `${ruleName} must be an object`);
  }
  for (const req of rule.required) {
    if (!Object.prototype.hasOwnProperty.call(value, req) || value[req] === undefined) {
      throw new PluginRpcError(errorCode, `${ruleName} missing required field '${req}'`);
    }
  }
  for (const [key, propRule] of Object.entries(rule.properties)) {
    const propVal = value[key];
    if (propVal === undefined) {
      continue;
    }
    if (propVal === null) {
      if (!propRule.nullable) {
        throw new PluginRpcError(errorCode, `${ruleName}.${key} cannot be null`);
      }
      continue;
    }
    if (!matchesType(propVal, propRule)) {
      throw new PluginRpcError(
        errorCode,
        `${ruleName}.${key} expected ${propRule.type}`
      );
    }
    if (typeof propVal === "number") {
      if (propRule.minimum !== undefined && propVal < propRule.minimum) {
        throw new PluginRpcError(errorCode, `${ruleName}.${key} must be >= ${propRule.minimum}`);
      }
      if (propRule.maximum !== undefined && propVal > propRule.maximum) {
        throw new PluginRpcError(errorCode, `${ruleName}.${key} must be <= ${propRule.maximum}`);
      }
    }
  }
  if (
    ruleName === "HookRunResult" &&
    value.decision === "block" &&
    (typeof value.message !== "string" || value.message.trim().length === 0)
  ) {
    throw new PluginRpcError(
      errorCode,
      "HookRunResult with decision 'block' requires a non-empty 'message'"
    );
  }
}
