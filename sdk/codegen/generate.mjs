#!/usr/bin/env node
/**
 * Generate Myriad Plugin Protocol v1 SDK types, constants, and validation tables
 * directly from `protocol/plugin/v1/*.schema.json`.
 *
 * Usage:
 *   node sdk/codegen/generate.mjs           # Write generated files
 *   node sdk/codegen/generate.mjs --check   # Verify committed files match schemas byte-for-byte
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../..");
const SCHEMA_DIR = path.join(REPO_ROOT, "protocol/plugin/v1");

const TARGETS = {
  tsDts: path.join(REPO_ROOT, "sdk/typescript/src/generated.d.ts"),
  tsJs: path.join(REPO_ROOT, "sdk/typescript/src/generated.js"),
  py: path.join(REPO_ROOT, "sdk/python/src/myriad_plugin/_generated.py"),
  rust: path.join(REPO_ROOT, "sdk/rust/src/generated.rs"),
};

function toSnake(name) {
  return name
    .replaceAll("/", "_")
    .replaceAll("-", "_")
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .toLowerCase();
}

function toScreamingSnake(name) {
  return toSnake(name).toUpperCase();
}

function toPascal(name) {
  return name
    .split(/[^a-zA-Z0-9]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join("");
}

const RUST_KEYWORDS = new Set([
  "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn",
  "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
  "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe",
  "use", "where", "while", "async", "await", "dyn", "abstract", "become", "box", "do",
  "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
]);

function rustFieldIdent(prop) {
  const clean = prop.replace(/[^a-zA-Z0-9_]/g, "_");
  return RUST_KEYWORDS.has(clean) ? `r#${clean}` : clean;
}

const PYTHON_KEYWORDS = new Set([
  "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
  "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
  "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise",
  "return", "try", "while", "with", "yield",
]);

function pyIdent(prop) {
  const clean = prop.replace(/[^a-zA-Z0-9_]/g, "_");
  return PYTHON_KEYWORDS.has(clean) ? `${clean}_` : clean;
}

function readSchemas() {
  const index = JSON.parse(fs.readFileSync(path.join(SCHEMA_DIR, "index.schema.json"), "utf8"));
  const protocol = index["x-protocol"];
  const defs = new Map();

  for (const filename of protocol.schemas) {
    const doc = JSON.parse(fs.readFileSync(path.join(SCHEMA_DIR, filename), "utf8"));
    for (const [name, schema] of Object.entries(doc.$defs || {})) {
      if (name.endsWith("SchemaBundle")) continue;
      if (!defs.has(name)) {
        defs.set(name, schema);
      }
    }
    if (filename === "manifest.schema.json") {
      defs.set("PluginManifest", {
        type: "object",
        description: doc.description || "Plugin manifest (myriad-plugin.toml)",
        properties: doc.properties,
        required: doc.required || [],
      });
    } else if (filename === "plugins-lock.schema.json") {
      defs.set("PluginsLock", {
        type: "object",
        description: doc.description || "Plugins lockfile (plugins.lock)",
        properties: doc.properties,
        required: doc.required || [],
      });
    }
  }
  return { protocol, defs };
}

function isExtensibleEnum(schema) {
  return (
    Array.isArray(schema?.anyOf) &&
    schema.anyOf.length === 2 &&
    Array.isArray(schema.anyOf[0]?.enum) &&
    schema.anyOf[0]?.type === "string" &&
    schema.anyOf[1]?.type === "string"
  );
}

function unwrapNullableRef(prop) {
  if (
    Array.isArray(prop?.anyOf) &&
    prop.anyOf.length === 2 &&
    prop.anyOf.some((branch) => branch?.type === "null")
  ) {
    const nonNull = prop.anyOf.find((branch) => branch?.type !== "null");
    if (nonNull) return { schema: nonNull, nullable: true };
  }
  if (Array.isArray(prop?.type) && prop.type.includes("null")) {
    const nonNullTypes = prop.type.filter((t) => t !== "null");
    return {
      schema: { ...prop, type: nonNullTypes.length === 1 ? nonNullTypes[0] : nonNullTypes },
      nullable: true,
    };
  }
  return { schema: prop, nullable: false };
}

function refName(ref) {
  return ref.replace(/^#\/\$defs\//, "");
}

function propToTs(prop, defs) {
  if (prop === true) return "unknown";
  if (prop === false) return "never";
  const { schema, nullable } = unwrapNullableRef(prop);
  const wrapNull = (t) => (nullable ? `${t} | null` : t);

  if (schema.$ref) {
    return wrapNull(refName(schema.$ref));
  }
  if (schema.const !== undefined) {
    return wrapNull(JSON.stringify(schema.const));
  }
  if (Array.isArray(schema.enum)) {
    return wrapNull(schema.enum.map((v) => JSON.stringify(v)).join(" | "));
  }
  if (Array.isArray(schema.anyOf)) {
    return wrapNull(schema.anyOf.map((branch) => propToTs(branch, defs)).join(" | "));
  }
  if (Array.isArray(schema.oneOf)) {
    return wrapNull(schema.oneOf.map((branch) => propToTs(branch, defs)).join(" | "));
  }
  const t = schema.type;
  if (t === "string") return wrapNull("string");
  if (t === "integer" || t === "number") return wrapNull("number");
  if (t === "boolean") return wrapNull("boolean");
  if (t === "null") return "null";
  if (t === "array") {
    const itemType = schema.items ? propToTs(schema.items, defs) : "unknown";
    const needsParens = itemType.includes(" | ");
    return wrapNull(`${needsParens ? `(${itemType})` : itemType}[]`);
  }
  if (t === "object") {
    if (schema.additionalProperties && typeof schema.additionalProperties === "object") {
      const valType = propToTs(schema.additionalProperties, defs);
      return wrapNull(`Record<string, ${valType}>`);
    }
    return wrapNull("Record<string, unknown>");
  }
  return "unknown";
}

function propToPy(prop, defs) {
  if (prop === true) return "Any";
  if (prop === false) return "Never";
  const { schema, nullable } = unwrapNullableRef(prop);
  const wrapNull = (t) => (nullable ? `Optional[${t}]` : t);

  if (schema.$ref) {
    return wrapNull(refName(schema.$ref));
  }
  if (schema.const !== undefined) {
    return wrapNull(`Literal[${JSON.stringify(schema.const)}]`);
  }
  if (Array.isArray(schema.enum)) {
    return wrapNull(`Literal[${schema.enum.map((v) => JSON.stringify(v)).join(", ")}]`);
  }
  if (Array.isArray(schema.anyOf)) {
    return wrapNull(`Union[${schema.anyOf.map((b) => propToPy(b, defs)).join(", ")}]`);
  }
  if (Array.isArray(schema.oneOf)) {
    return wrapNull(`Union[${schema.oneOf.map((b) => propToPy(b, defs)).join(", ")}]`);
  }
  const t = schema.type;
  if (t === "string") return wrapNull("str");
  if (t === "integer") return wrapNull("int");
  if (t === "number") return wrapNull("float");
  if (t === "boolean") return wrapNull("bool");
  if (t === "null") return "None";
  if (t === "array") {
    const item = schema.items ? propToPy(schema.items, defs) : "Any";
    return wrapNull(`list[${item}]`);
  }
  if (t === "object") {
    if (schema.additionalProperties && typeof schema.additionalProperties === "object") {
      const valType = propToPy(schema.additionalProperties, defs);
      return wrapNull(`dict[str, ${valType}]`);
    }
    return wrapNull("dict[str, Any]");
  }
  return "Any";
}

function generateValidationRules(defs) {
  const rpcMessageNames = [
    "InitializeParams",
    "InitializeResult",
    "HookRunParams",
    "HookRunResult",
    "ObserverJudgeParams",
    "ObserverJudgeResult",
    "ChannelSendParams",
    "ChannelSendResult",
    "ChannelReceiveNotification",
    "ChannelStatusResult",
    "ModelListResult",
    "ModelCompleteParams",
    "ModelProgressData",
    "ModelCompleteResult",
    "MemoryPutParams",
    "MemoryQueryParams",
    "MemoryQueryResult",
    "MemoryDeleteParams",
    "CardShowParams",
    "CardShowResult",
    "CardUpdateParams",
    "HostNotifyParams",
    "HostArtifactGetParams",
    "HostArtifactGetResult",
    "HostArtifactPutParams",
    "HostArtifactPutResult",
    "HostTraceQueryParams",
    "HostTraceQueryResult",
    "HostConfigGetParams",
    "HostConfigGetResult",
  ];

  const rules = {};
  for (const name of rpcMessageNames) {
    const schema = defs.get(name);
    if (!schema) continue;
    const props = {};
    for (const [k, rawProp] of Object.entries(schema.properties || {})) {
      if (rawProp === true) {
        props[k] = { type: "any", nullable: true };
        continue;
      }
      const { schema: inner, nullable } = unwrapNullableRef(rawProp);
      let kind = "any";
      if (inner.$ref) {
        const ref = refName(inner.$ref);
        const refSchema = defs.get(ref);
        if (isExtensibleEnum(refSchema) || refSchema?.type === "string") {
          kind = "string";
        } else if (refSchema?.type === "array") {
          kind = "array";
        } else if (refSchema?.type === "object") {
          kind = "object";
        } else if (ref === "JsonRpcId") {
          kind = "rpc_id";
        }
      } else if (inner.type === "string") {
        kind = "string";
      } else if (inner.type === "integer") {
        kind = "integer";
      } else if (inner.type === "number") {
        kind = "number";
      } else if (inner.type === "boolean") {
        kind = "boolean";
      } else if (inner.type === "array") {
        kind = "array";
      } else if (inner.type === "object") {
        kind = "object";
      }
      const entry = { type: kind, nullable };
      if (typeof inner.minimum === "number") entry.minimum = inner.minimum;
      if (typeof inner.maximum === "number") entry.maximum = inner.maximum;
      props[k] = entry;
    }
    rules[name] = {
      required: schema.required || [],
      properties: props,
    };
  }
  return rules;
}

function renderTs(protocol, defs, rules) {
  const header = [
    "// DO NOT EDIT — generated from protocol/plugin/v1/*.schema.json by sdk/codegen/generate.mjs.",
    "",
  ];

  const dtsLines = [...header];
  const jsLines = [...header];

  jsLines.push(`export const PROTOCOL_VERSION = ${JSON.stringify(protocol.version)};`);
  jsLines.push(`export const PROTOCOL_MAJOR = ${protocol.major};`);
  jsLines.push(`export const PROTOCOL_MINOR = ${protocol.minor};`);
  jsLines.push(`export const MAX_MESSAGE_BYTES = ${protocol.max_message_bytes};`);
  jsLines.push(`export const ARTIFACT_HANDLE_THRESHOLD_BYTES = ${protocol.artifact_handle_threshold_bytes};`);
  jsLines.push(`export const HANDSHAKE_TIMEOUT_SECS = ${protocol.handshake_timeout_secs};`);
  jsLines.push(`export const HEARTBEAT_INTERVAL_SECS = ${protocol.heartbeat_interval_secs};`);
  jsLines.push(`export const HEARTBEAT_TIMEOUT_SECS = ${protocol.heartbeat_timeout_secs};`);
  jsLines.push(`export const HEARTBEAT_MAX_MISSES = ${protocol.heartbeat_max_misses};`);
  jsLines.push(`export const DEFAULT_HOOK_PRIORITY = ${protocol.default_hook_priority};`);
  jsLines.push(`export const DEFAULT_HOOK_TIMEOUT_SECS = ${protocol.default_hook_timeout_secs};`);
  jsLines.push(`export const MAX_HOOK_TIMEOUT_SECS = ${protocol.max_hook_timeout_secs};`);
  jsLines.push(`export const PLUGIN_NAME_PATTERN = ${JSON.stringify(protocol.plugin_name_regex)};`);
  jsLines.push("");

  dtsLines.push(`export declare const PROTOCOL_VERSION: ${JSON.stringify(protocol.version)};`);
  dtsLines.push(`export declare const PROTOCOL_MAJOR: ${protocol.major};`);
  dtsLines.push(`export declare const PROTOCOL_MINOR: ${protocol.minor};`);
  dtsLines.push(`export declare const MAX_MESSAGE_BYTES: ${protocol.max_message_bytes};`);
  dtsLines.push(`export declare const ARTIFACT_HANDLE_THRESHOLD_BYTES: ${protocol.artifact_handle_threshold_bytes};`);
  dtsLines.push(`export declare const HANDSHAKE_TIMEOUT_SECS: ${protocol.handshake_timeout_secs};`);
  dtsLines.push(`export declare const HEARTBEAT_INTERVAL_SECS: ${protocol.heartbeat_interval_secs};`);
  dtsLines.push(`export declare const HEARTBEAT_TIMEOUT_SECS: ${protocol.heartbeat_timeout_secs};`);
  dtsLines.push(`export declare const HEARTBEAT_MAX_MISSES: ${protocol.heartbeat_max_misses};`);
  dtsLines.push(`export declare const DEFAULT_HOOK_PRIORITY: ${protocol.default_hook_priority};`);
  dtsLines.push(`export declare const DEFAULT_HOOK_TIMEOUT_SECS: ${protocol.default_hook_timeout_secs};`);
  dtsLines.push(`export declare const MAX_HOOK_TIMEOUT_SECS: ${protocol.max_hook_timeout_secs};`);
  dtsLines.push(`export declare const PLUGIN_NAME_PATTERN: ${JSON.stringify(protocol.plugin_name_regex)};`);
  dtsLines.push("");

  const methodEntries = protocol.methods.map((m) => {
    const key = m === "$/cancel" ? "CANCEL" : m === "$/progress" ? "PROGRESS" : toScreamingSnake(m);
    return [key, m];
  });
  jsLines.push("export const METHODS = Object.freeze({");
  dtsLines.push("export declare const METHODS: Readonly<{");
  for (const [k, v] of methodEntries) {
    jsLines.push(`  ${k}: ${JSON.stringify(v)},`);
    dtsLines.push(`  readonly ${k}: ${JSON.stringify(v)};`);
  }
  jsLines.push("});");
  dtsLines.push("}>;");
  jsLines.push("");
  dtsLines.push("");

  jsLines.push("export const ERROR_CODES = Object.freeze({");
  dtsLines.push("export declare const ERROR_CODES: Readonly<{");
  for (const [k, v] of Object.entries(protocol.error_codes).sort(([a], [b]) => a.localeCompare(b))) {
    const key = k.toUpperCase();
    jsLines.push(`  ${key}: ${v},`);
    dtsLines.push(`  readonly ${key}: ${v};`);
  }
  jsLines.push("});");
  dtsLines.push("}>;");
  jsLines.push("");
  dtsLines.push("");

  const sortedNames = [...defs.keys()].sort();
  for (const name of sortedNames) {
    const schema = defs.get(name);
    if (schema.description) {
      dtsLines.push(`/** ${schema.description} */`);
    }
    if (isExtensibleEnum(schema)) {
      const constName = `${toScreamingSnake(name)}S`;
      const values = schema.anyOf[0].enum;
      jsLines.push(`export const ${constName} = Object.freeze(${JSON.stringify(values)});`);
      dtsLines.push(`export declare const ${constName}: readonly [${values.map((v) => JSON.stringify(v)).join(", ")}];`);
      dtsLines.push(`export type ${name} = (typeof ${constName})[number] | (string & {});`);
      dtsLines.push("");
      continue;
    }
    if (schema.type === "object") {
      const props = Object.entries(schema.properties || {}).sort(([a], [b]) => a.localeCompare(b));
      if (props.length === 0) {
        dtsLines.push(`export type ${name} = Record<string, unknown>;`);
        dtsLines.push("");
        continue;
      }
      const req = new Set(schema.required || []);
      dtsLines.push(`export interface ${name} {`);
      for (const [propName, propSchema] of props) {
        const tsType = propToTs(propSchema, defs);
        const optionalMark = req.has(propName) ? "" : "?";
        const quotedName = /^[a-zA-Z_$][a-zA-Z0-9_$]*$/.test(propName)
          ? propName
          : JSON.stringify(propName);
        dtsLines.push(`  ${quotedName}${optionalMark}: ${tsType};`);
      }
      if (schema.additionalProperties) {
        dtsLines.push("  [key: string]: unknown;");
      }
      dtsLines.push("}");
      dtsLines.push("");
      continue;
    }
    dtsLines.push(`export type ${name} = ${propToTs(schema, defs)};`);
    dtsLines.push("");
  }

  jsLines.push("");
  jsLines.push(`export const VALIDATION_RULES = Object.freeze(${JSON.stringify(rules, null, 2)});`);
  jsLines.push("");

  dtsLines.push("export interface PropertyRule {");
  dtsLines.push("  readonly type: string;");
  dtsLines.push("  readonly nullable: boolean;");
  dtsLines.push("  readonly minimum?: number;");
  dtsLines.push("  readonly maximum?: number;");
  dtsLines.push("}");
  dtsLines.push("export interface ObjectRule {");
  dtsLines.push("  readonly required: readonly string[];");
  dtsLines.push("  readonly properties: Readonly<Record<string, PropertyRule>>;");
  dtsLines.push("}");
  dtsLines.push("export declare const VALIDATION_RULES: Readonly<Record<string, ObjectRule>>;");
  dtsLines.push("");

  return {
    tsDts: `${dtsLines.join("\n")}`,
    tsJs: `${jsLines.join("\n")}`,
  };
}

function renderPy(protocol, defs, rules) {
  const lines = [
    '"""DO NOT EDIT — generated from protocol/plugin/v1/*.schema.json by sdk/codegen/generate.mjs."""',
    "",
    "from __future__ import annotations",
    "",
    "from typing import Any, Literal, Optional, TypedDict, Union",
    "",
    `PROTOCOL_VERSION: str = ${JSON.stringify(protocol.version)}`,
    `PROTOCOL_MAJOR: int = ${protocol.major}`,
    `PROTOCOL_MINOR: int = ${protocol.minor}`,
    `MAX_MESSAGE_BYTES: int = ${protocol.max_message_bytes}`,
    `ARTIFACT_HANDLE_THRESHOLD_BYTES: int = ${protocol.artifact_handle_threshold_bytes}`,
    `HANDSHAKE_TIMEOUT_SECS: int = ${protocol.handshake_timeout_secs}`,
    `HEARTBEAT_INTERVAL_SECS: int = ${protocol.heartbeat_interval_secs}`,
    `HEARTBEAT_TIMEOUT_SECS: int = ${protocol.heartbeat_timeout_secs}`,
    `HEARTBEAT_MAX_MISSES: int = ${protocol.heartbeat_max_misses}`,
    `DEFAULT_HOOK_PRIORITY: int = ${protocol.default_hook_priority}`,
    `DEFAULT_HOOK_TIMEOUT_SECS: int = ${protocol.default_hook_timeout_secs}`,
    `MAX_HOOK_TIMEOUT_SECS: int = ${protocol.max_hook_timeout_secs}`,
    `PLUGIN_NAME_PATTERN: str = ${JSON.stringify(protocol.plugin_name_regex)}`,
    "",
    "METHODS: dict[str, str] = {",
  ];

  for (const m of protocol.methods) {
    const key = m === "$/cancel" ? "CANCEL" : m === "$/progress" ? "PROGRESS" : toScreamingSnake(m);
    lines.push(`    ${JSON.stringify(key)}: ${JSON.stringify(m)},`);
  }
  lines.push("}");
  lines.push("");
  lines.push("ERROR_CODES: dict[str, int] = {");
  for (const [k, v] of Object.entries(protocol.error_codes).sort(([a], [b]) => a.localeCompare(b))) {
    lines.push(`    ${JSON.stringify(k.toUpperCase())}: ${v},`);
  }
  lines.push("}");
  lines.push("");

  // Emit topological order for TypedDict aliases where aliases refer to earlier classes/types.
  // With `from __future__ import annotations`, TypedDict class bodies evaluate annotations lazily,
  // EXCEPT functional TypedDict("Name", { ... }) and base type aliases inside TypeAlias.
  const sortedNames = [...defs.keys()].sort();
  const enumNames = [];
  const aliasNames = [];
  const classNames = [];
  for (const name of sortedNames) {
    const schema = defs.get(name);
    if (isExtensibleEnum(schema)) {
      enumNames.push(name);
    } else if (schema.type === "object" && Object.keys(schema.properties || {}).length > 0) {
      classNames.push(name);
    } else {
      aliasNames.push(name);
    }
  }

  for (const name of enumNames) {
    const schema = defs.get(name);
    const constName = `${toScreamingSnake(name)}S`;
    const values = schema.anyOf[0].enum;
    lines.push(`${constName}: tuple[str, ...] = (${values.map((v) => JSON.stringify(v)).join(", ")},)`);
    lines.push(`${name} = str`);
    lines.push("");
  }

  // Emit Empty object aliases before classes
  for (const name of aliasNames) {
    const schema = defs.get(name);
    if (schema.type === "object") {
      lines.push(`${name} = dict[str, Any]`);
      lines.push("");
    }
  }

  // Emit JsonRpcId early as well
  for (const name of aliasNames) {
    const schema = defs.get(name);
    if (schema.type !== "object" && name === "JsonRpcId") {
      lines.push(`${name} = ${propToPy(schema, defs)}`);
      lines.push("");
    }
  }

  for (const name of classNames) {
    const schema = defs.get(name);
    const props = Object.entries(schema.properties || {}).sort(([a], [b]) => a.localeCompare(b));
    const req = new Set(schema.required || []);
    const hasInvalidIdent = props.some(([k]) => !/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(k) || PYTHON_KEYWORDS.has(k));

    if (hasInvalidIdent) {
      const mapping = props
        .map(([k, v]) => `${JSON.stringify(k)}: ${JSON.stringify(propToPy(v, defs))}`)
        .join(", ");
      lines.push(`${name} = TypedDict(${JSON.stringify(name)}, {${mapping}}, total=False)`);
      lines.push("");
      continue;
    }

    const reqProps = props.filter(([k]) => req.has(k));
    const optProps = props.filter(([k]) => !req.has(k));

    if (reqProps.length > 0 && optProps.length > 0) {
      lines.push(`class _${name}Required(TypedDict):`);
      for (const [k, v] of reqProps) {
        lines.push(`    ${pyIdent(k)}: ${propToPy(v, defs)}`);
      }
      lines.push("");
      lines.push(`class ${name}(_${name}Required, total=False):`);
      for (const [k, v] of optProps) {
        lines.push(`    ${pyIdent(k)}: ${propToPy(v, defs)}`);
      }
      lines.push("");
    } else if (reqProps.length > 0) {
      lines.push(`class ${name}(TypedDict):`);
      for (const [k, v] of reqProps) {
        lines.push(`    ${pyIdent(k)}: ${propToPy(v, defs)}`);
      }
      lines.push("");
    } else {
      lines.push(`class ${name}(TypedDict, total=False):`);
      for (const [k, v] of optProps) {
        lines.push(`    ${pyIdent(k)}: ${propToPy(v, defs)}`);
      }
      lines.push("");
    }
  }

  // Emit remaining union aliases that might reference classes
  for (const name of aliasNames) {
    const schema = defs.get(name);
    if (schema.type !== "object" && name !== "JsonRpcId") {
      lines.push(`${name} = ${propToPy(schema, defs)}`);
      lines.push("");
    }
  }

  lines.push(`VALIDATION_RULES: dict[str, dict[str, Any]] = ${pyLiteral(rules)}`);
  lines.push("");
  return `${lines.join("\n")}`;
}

function pyLiteral(value, indent = 0) {
  if (value === null) return "None";
  if (value === true) return "True";
  if (value === false) return "False";
  if (typeof value === "number" || typeof value === "string") return JSON.stringify(value);
  const pad = "    ".repeat(indent);
  const innerPad = "    ".repeat(indent + 1);
  if (Array.isArray(value)) {
    if (value.length === 0) return "[]";
    return `[\n${value.map((v) => `${innerPad}${pyLiteral(v, indent + 1)}`).join(",\n")},\n${pad}]`;
  }
  const entries = Object.entries(value);
  if (entries.length === 0) return "{}";
  return `{\n${entries.map(([k, v]) => `${innerPad}${JSON.stringify(k)}: ${pyLiteral(v, indent + 1)}`).join(",\n")},\n${pad}}`;
}

function propToRust(prop, defs, required) {
  if (prop === true) {
    return required ? "JsonValue" : "Option<JsonValue>";
  }
  const { schema, nullable } = unwrapNullableRef(prop);
  const optWrap = (t) => (!required || nullable ? `Option<${t}>` : t);

  if (schema.$ref) {
    const target = refName(schema.$ref);
    if (defs.get(target)?.type === "object" && Object.keys(defs.get(target)?.properties || {}).length === 0) {
      return optWrap("BTreeMap<String, JsonValue>");
    }
    return optWrap(target);
  }
  if (Array.isArray(schema.anyOf) && schema.anyOf.length === 2) {
    const types = schema.anyOf.map((b) => b.type);
    if (types.includes("boolean") && types.includes("array")) {
      return optWrap("NetworkPermission");
    }
  }
  const t = schema.type;
  if (t === "string") return optWrap("String");
  if (t === "integer") {
    if (schema.format === "int32") return optWrap("i32");
    if (schema.format === "int64") return optWrap("i64");
    if (schema.format === "uint32") return optWrap("u32");
    return optWrap("u64");
  }
  if (t === "number") return optWrap("f64");
  if (t === "boolean") return optWrap("bool");
  if (t === "array") {
    const item = schema.items ? propToRust(schema.items, defs, true) : "JsonValue";
    if (!required && !nullable && schema.default !== undefined) {
      return `Vec<${item}>`;
    }
    return nullable ? `Option<Vec<${item}>>` : `Vec<${item}>`;
  }
  if (t === "object") {
    if (schema.additionalProperties && typeof schema.additionalProperties === "object") {
      const v = propToRust(schema.additionalProperties, defs, true);
      return (!required || nullable) && schema.default === undefined
        ? `Option<BTreeMap<String, ${v}>>`
        : `BTreeMap<String, ${v}>`;
    }
    return (!required || nullable) && schema.default === undefined
      ? "Option<BTreeMap<String, JsonValue>>"
      : "BTreeMap<String, JsonValue>";
  }
  return optWrap("JsonValue");
}

function renderRust(protocol, defs) {
  const lines = [
    "// DO NOT EDIT — generated from protocol/plugin/v1/*.schema.json by sdk/codegen/generate.mjs.",
    "#![allow(dead_code, clippy::all)]",
    "",
    "use crate::json::{FromJson, JsonObject, JsonValue, ToJson};",
    "use std::collections::BTreeMap;",
    "",
    `pub const PROTOCOL_VERSION: &str = ${JSON.stringify(protocol.version)};`,
    `pub const PROTOCOL_MAJOR: u32 = ${protocol.major};`,
    `pub const PROTOCOL_MINOR: u32 = ${protocol.minor};`,
    `pub const MAX_MESSAGE_BYTES: usize = ${protocol.max_message_bytes};`,
    `pub const ARTIFACT_HANDLE_THRESHOLD_BYTES: usize = ${protocol.artifact_handle_threshold_bytes};`,
    `pub const HANDSHAKE_TIMEOUT_SECS: u64 = ${protocol.handshake_timeout_secs};`,
    `pub const HEARTBEAT_INTERVAL_SECS: u64 = ${protocol.heartbeat_interval_secs};`,
    `pub const HEARTBEAT_TIMEOUT_SECS: u64 = ${protocol.heartbeat_timeout_secs};`,
    `pub const HEARTBEAT_MAX_MISSES: u32 = ${protocol.heartbeat_max_misses};`,
    `pub const DEFAULT_HOOK_PRIORITY: i32 = ${protocol.default_hook_priority};`,
    `pub const DEFAULT_HOOK_TIMEOUT_SECS: u64 = ${protocol.default_hook_timeout_secs};`,
    `pub const MAX_HOOK_TIMEOUT_SECS: u64 = ${protocol.max_hook_timeout_secs};`,
    `pub const PLUGIN_NAME_PATTERN: &str = ${JSON.stringify(protocol.plugin_name_regex)};`,
    "",
    "pub mod methods {",
  ];

  for (const m of protocol.methods) {
    const key = m === "$/cancel" ? "CANCEL" : m === "$/progress" ? "PROGRESS" : toScreamingSnake(m);
    lines.push(`    pub const ${key}: &str = ${JSON.stringify(m)};`);
  }
  lines.push("}");
  lines.push("");
  lines.push("pub mod error_code {");
  for (const [k, v] of Object.entries(protocol.error_codes).sort(([a], [b]) => a.localeCompare(b))) {
    lines.push(`    pub const ${k.toUpperCase()}: i32 = ${v};`);
  }
  lines.push("}");
  lines.push("");

  // JsonRpcId enum
  lines.push("#[derive(Debug, Clone, PartialEq, Eq, Hash)]");
  lines.push("pub enum JsonRpcId {");
  lines.push("    Number(i64),");
  lines.push("    String(String),");
  lines.push("}");
  lines.push("");
  lines.push("impl ToJson for JsonRpcId {");
  lines.push("    fn to_json(&self) -> JsonValue {");
  lines.push("        match self {");
  lines.push("            Self::Number(n) => JsonValue::from(*n),");
  lines.push("            Self::String(s) => JsonValue::String(s.clone()),");
  lines.push("        }");
  lines.push("    }");
  lines.push("}");
  lines.push("");
  lines.push("impl FromJson for JsonRpcId {");
  lines.push("    fn from_json(value: &JsonValue) -> Result<Self, String> {");
  lines.push("        match value {");
  lines.push("            JsonValue::Number(n) => n.as_i64().map(Self::Number).ok_or_else(|| \"expected integer id\".into()),");
  lines.push("            JsonValue::String(s) => Ok(Self::String(s.clone())),");
  lines.push("            _ => Err(\"expected integer or string JsonRpcId\".into()),");
  lines.push("        }");
  lines.push("    }");
  lines.push("}");
  lines.push("");

  const sortedNames = [...defs.keys()].sort();
  for (const name of sortedNames) {
    const schema = defs.get(name);
    if (!isExtensibleEnum(schema)) continue;
    const values = schema.anyOf[0].enum;
    lines.push("#[derive(Debug, Clone, PartialEq, Eq, Hash)]");
    lines.push(`pub enum ${name} {`);
    for (const val of values) {
      lines.push(`    ${toPascal(val)},`);
    }
    lines.push("    Other(String),");
    lines.push("}");
    lines.push("");
    lines.push(`impl ${name} {`);
    lines.push("    pub fn as_str(&self) -> &str {");
    lines.push("        match self {");
    for (const val of values) {
      lines.push(`            Self::${toPascal(val)} => ${JSON.stringify(val)},`);
    }
    lines.push("            Self::Other(s) => s.as_str(),");
    lines.push("        }");
    lines.push("    }");
    lines.push("");
    lines.push("    pub fn from_str_ext(raw: &str) -> Self {");
    lines.push("        match raw {");
    for (const val of values) {
      lines.push(`            ${JSON.stringify(val)} => Self::${toPascal(val)},`);
    }
    lines.push("            other => Self::Other(other.to_string()),");
    lines.push("        }");
    lines.push("    }");
    lines.push("}");
    lines.push("");
    lines.push(`impl ToJson for ${name} {`);
    lines.push("    fn to_json(&self) -> JsonValue {");
    lines.push("        JsonValue::String(self.as_str().to_string())");
    lines.push("    }");
    lines.push("}");
    lines.push("");
    lines.push(`impl FromJson for ${name} {`);
    lines.push("    fn from_json(value: &JsonValue) -> Result<Self, String> {");
    lines.push(`        match value.as_str() { Some(s) => Ok(Self::from_str_ext(s)), None => Err("expected string for ${name}".into()) }`);
    lines.push("    }");
    lines.push("}");
    lines.push("");
  }

  // Type aliases for EmptyCapability / EmptyParams
  lines.push("pub type EmptyCapability = BTreeMap<String, JsonValue>;");
  lines.push("pub type EmptyParams = BTreeMap<String, JsonValue>;");
  lines.push("");

  // Emit protocol RPC & host message structs (excluding manifest/lock TOML structs that have complex unions)
  const skipRust = new Set([
    "JsonRpcId",
    "JsonRpcRequest",
    "JsonRpcNotification",
    "JsonRpcResponse",
    "JsonRpcSuccessResponse",
    "JsonRpcErrorResponse",
    "EmptyCapability",
    "EmptyParams",
    "PluginManifest",
    "PluginMeta",
    "PluginRequires",
    "PluginProvides",
    "PluginPermissions",
    "PluginLimits",
    "ServiceEndpoint",
    "HookEndpoint",
    "HarnessEndpoint",
    "TracePermission",
    "NetworkPermission",
    "ConfigFieldSpec",
    "PluginsLock",
    "LockedPlugin",
  ]);

  for (const name of sortedNames) {
    if (skipRust.has(name)) continue;
    const schema = defs.get(name);
    if (schema.type !== "object") continue;
    const props = Object.entries(schema.properties || {}).sort(([a], [b]) => a.localeCompare(b));
    if (props.length === 0) continue;
    const req = new Set(schema.required || []);

    lines.push("#[derive(Debug, Clone, PartialEq)]");
    lines.push(`pub struct ${name} {`);
    for (const [propName, propSchema] of props) {
      const rustType = propToRust(propSchema, defs, req.has(propName));
      lines.push(`    pub ${rustFieldIdent(toSnake(propName))}: ${rustType},`);
    }
    lines.push("}");
    lines.push("");

    lines.push(`impl ToJson for ${name} {`);
    lines.push("    fn to_json(&self) -> JsonValue {");
    lines.push("        let mut obj = JsonObject::new();");
    for (const [propName, propSchema] of props) {
      const field = rustFieldIdent(toSnake(propName));
      const rustType = propToRust(propSchema, defs, req.has(propName));
      if (rustType.startsWith("Option<")) {
        lines.push(`        if let Some(ref v) = self.${field} { obj.insert(${JSON.stringify(propName)}.into(), v.to_json()); }`);
      } else {
        lines.push(`        obj.insert(${JSON.stringify(propName)}.into(), self.${field}.to_json());`);
      }
    }
    lines.push("        JsonValue::Object(obj)");
    lines.push("    }");
    lines.push("}");
    lines.push("");

    lines.push(`impl FromJson for ${name} {`);
    lines.push("    fn from_json(value: &JsonValue) -> Result<Self, String> {");
    lines.push(`        let obj = value.as_object().ok_or_else(|| "expected object for ${name}".to_string())?;`);
    for (const [propName, propSchema] of props) {
      const field = rustFieldIdent(toSnake(propName));
      const rustType = propToRust(propSchema, defs, req.has(propName));
      const isReq = req.has(propName);
      if (isReq) {
        lines.push(`        let ${field} = {`);
        lines.push(`            let raw = obj.get(${JSON.stringify(propName)}).ok_or_else(|| "missing required field '${propName}' in ${name}".to_string())?;`);
        lines.push(`            FromJson::from_json(raw).map_err(|e| format!("invalid field '${propName}' in ${name}: {e}"))?`);
        lines.push("        };");
      } else if (rustType.startsWith("Option<")) {
        lines.push(`        let ${field} = match obj.get(${JSON.stringify(propName)}) {`);
        lines.push("            None | Some(JsonValue::Null) => None,");
        lines.push(`            Some(raw) => Some(FromJson::from_json(raw).map_err(|e| format!("invalid field '${propName}' in ${name}: {e}"))?),`);
        lines.push("        };");
      } else if (rustType.startsWith("Vec<")) {
        lines.push(`        let ${field} = match obj.get(${JSON.stringify(propName)}) {`);
        lines.push("            None | Some(JsonValue::Null) => Vec::new(),");
        lines.push(`            Some(raw) => FromJson::from_json(raw).map_err(|e| format!("invalid field '${propName}' in ${name}: {e}"))?,`);
        lines.push("        };");
      } else if (rustType.startsWith("BTreeMap<")) {
        lines.push(`        let ${field} = match obj.get(${JSON.stringify(propName)}) {`);
        lines.push("            None | Some(JsonValue::Null) => BTreeMap::new(),");
        lines.push(`            Some(raw) => FromJson::from_json(raw).map_err(|e| format!("invalid field '${propName}' in ${name}: {e}"))?,`);
        lines.push("        };");
      } else {
        // primitive with default
        let fallback = rustType === "bool" ? "false" : rustType === "u64" || rustType === "i32" || rustType === "i64" || rustType === "u32" ? "0" : "Default::default()";
        lines.push(`        let ${field} = match obj.get(${JSON.stringify(propName)}) {`);
        lines.push(`            None | Some(JsonValue::Null) => ${fallback},`);
        lines.push(`            Some(raw) => FromJson::from_json(raw).map_err(|e| format!("invalid field '${propName}' in ${name}: {e}"))?,`);
        lines.push("        };");
      }
    }
    lines.push("        Ok(Self {");
    for (const [propName] of props) {
      lines.push(`            ${rustFieldIdent(toSnake(propName))},`);
    }
    lines.push("        })");
    lines.push("    }");
    lines.push("}");
    lines.push("");
  }

  return `${lines.join("\n")}`;
}

function formatRust(src) {
  try {
    return execFileSync("rustfmt", ["--edition", "2021"], {
      input: src,
      encoding: "utf8",
    }).replaceAll("\r\n", "\n");
  } catch {
    return src.replaceAll("\r\n", "\n");
  }
}

function main() {
  const checkOnly = process.argv.includes("--check");
  const { protocol, defs } = readSchemas();
  const rules = generateValidationRules(defs);
  const { tsDts, tsJs } = renderTs(protocol, defs, rules);
  const py = renderPy(protocol, defs, rules);
  const rust = formatRust(renderRust(protocol, defs));

  const outputs = [
    [TARGETS.tsDts, tsDts],
    [TARGETS.tsJs, tsJs],
    [TARGETS.py, py],
    [TARGETS.rust, rust],
  ];

  if (checkOnly) {
    const stale = [];
    for (const [filePath, expected] of outputs) {
      const actual = fs.existsSync(filePath)
        ? fs.readFileSync(filePath, "utf8").replaceAll("\r\n", "\n")
        : null;
      if (actual !== expected) {
        stale.push(path.relative(REPO_ROOT, filePath));
      }
    }
    if (stale.length > 0) {
      console.error(
        `SDK generated files are out of date with protocol/plugin/v1 schemas:\n  ${stale.join("\n  ")}\nRun: node sdk/codegen/generate.mjs`
      );
      process.exit(1);
    }
    console.log("SDK generated files match protocol/plugin/v1 schemas.");
    return;
  }

  for (const [filePath, content] of outputs) {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    fs.writeFileSync(filePath, content, "utf8");
    console.log(`Generated ${path.relative(REPO_ROOT, filePath)}`);
  }
}

main();
