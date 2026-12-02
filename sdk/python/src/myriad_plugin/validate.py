"""Runtime payload validation against rules generated from `protocol/plugin/v1/*.schema.json`."""

from __future__ import annotations

from typing import Any

from ._generated import ERROR_CODES, VALIDATION_RULES
from .errors import PluginRpcError


def _matches_type(value: Any, kind: str) -> bool:
    if kind == "any":
        return True
    if kind == "string":
        return isinstance(value, str)
    if kind == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if kind == "number":
        return isinstance(value, (int, float)) and not isinstance(value, bool)
    if kind == "boolean":
        return isinstance(value, bool)
    if kind == "array":
        return isinstance(value, list)
    if kind == "object":
        return isinstance(value, dict)
    if kind == "rpc_id":
        return isinstance(value, str) or (isinstance(value, int) and not isinstance(value, bool))
    return True


def assert_matches_rule(
    rule_name: str,
    value: Any,
    error_code: int = ERROR_CODES["INVALID_PARAMS"],
) -> None:
    rule = VALIDATION_RULES.get(rule_name)
    if not rule:
        return
    if not isinstance(value, dict):
        raise PluginRpcError(error_code, f"{rule_name} must be an object")

    required: list[str] = rule["required"]
    for req in required:
        if req not in value or value[req] is None:
            raise PluginRpcError(error_code, f"{rule_name} missing required field '{req}'")

    props: dict[str, dict[str, Any]] = rule["properties"]
    for key, prop_rule in props.items():
        if key not in value or value[key] is None:
            if key in value and value[key] is None and not prop_rule["nullable"] and key in required:
                raise PluginRpcError(error_code, f"{rule_name}.{key} cannot be null")
            continue
        prop_val = value[key]
        if not _matches_type(prop_val, prop_rule["type"]):
            raise PluginRpcError(error_code, f"{rule_name}.{key} expected {prop_rule['type']}")
        if isinstance(prop_val, (int, float)) and not isinstance(prop_val, bool):
            minimum = prop_rule.get("minimum")
            maximum = prop_rule.get("maximum")
            if minimum is not None and prop_val < minimum:
                raise PluginRpcError(error_code, f"{rule_name}.{key} must be >= {minimum}")
            if maximum is not None and prop_val > maximum:
                raise PluginRpcError(error_code, f"{rule_name}.{key} must be <= {maximum}")

    if rule_name == "HookRunResult" and value.get("decision") == "block":
        msg = value.get("message")
        if not isinstance(msg, str) or not msg.strip():
            raise PluginRpcError(
                error_code,
                "HookRunResult with decision 'block' requires a non-empty 'message'",
            )
