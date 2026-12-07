from __future__ import annotations

import datetime
import json
import os
import sys
from pathlib import Path

try:
    import myriad_plugin  # noqa: F401
except ModuleNotFoundError:
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "vendor"))

from myriad_plugin import McpServer


def _notes_path() -> Path:
    data_dir = Path(os.environ.get("MYRIAD_PLUGIN_DATA_DIR") or Path(__file__).parent / "data")
    data_dir.mkdir(parents=True, exist_ok=True)
    return data_dir / "notes.json"


def _load_notes() -> list[dict]:
    path = _notes_path()
    if not path.exists():
        return []
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        return raw if isinstance(raw, list) else []
    except Exception:
        return []


def _save_notes(notes: list[dict]) -> None:
    path = _notes_path()
    path.write_text(json.dumps(notes, ensure_ascii=False, indent=2), encoding="utf-8")


def note_save(args: dict) -> str:
    title = str(args.get("title") or "").strip()
    content = str(args.get("content") or "").strip()
    tag = str(args.get("tag") or "").strip()
    if not title or not content:
        return "错误：title 和 content 都不能为空。"
    notes = _load_notes()
    now = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")
    updated = False
    for note in notes:
        if note.get("title") == title:
            note["content"] = content
            note["tag"] = tag
            note["updated_at"] = now
            updated = True
            break
    if not updated:
        notes.append({"title": title, "content": content, "tag": tag, "updated_at": now})
    _save_notes(notes)
    action = "已更新" if updated else "已保存"
    return f"{action}便签「{title}」（当前共 {len(notes)} 条）。"


def note_list(args: dict) -> str:
    query = str(args.get("query") or "").strip().lower()
    tag = str(args.get("tag") or "").strip().lower()
    notes = _load_notes()
    matched = []
    for note in notes:
        if tag and str(note.get("tag") or "").lower() != tag:
            continue
        hay = f"{note.get('title', '')}\n{note.get('content', '')}".lower()
        if query and query not in hay:
            continue
        matched.append(note)
    if not matched:
        return "没有找到匹配的便签。"
    lines = []
    for note in matched:
        tag_part = f" [{note['tag']}]" if note.get("tag") else ""
        lines.append(f"- {note['title']}{tag_part}：{note['content']}")
    return "\n".join(lines)


def note_delete(args: dict) -> str:
    title = str(args.get("title") or "").strip()
    if not title:
        return "错误：请指定要删除的便签标题 title。"
    notes = _load_notes()
    kept = [n for n in notes if n.get("title") != title]
    if len(kept) == len(notes):
        return f"未找到名为「{title}」的便签。"
    _save_notes(kept)
    return f"已删除便签「{title}」（剩余 {len(kept)} 条）。"


mcp = McpServer("quick-notes", "0.1.0")
mcp.add_tool(
    "note_save",
    "保存或更新一条个人便签/项目备忘。",
    {
        "type": "object",
        "properties": {
            "title": {"type": "string", "description": "便签标题（同名则更新）"},
            "content": {"type": "string", "description": "便签正文"},
            "tag": {"type": "string", "description": "可选分类标签"},
        },
        "required": ["title", "content"],
    },
    note_save,
    annotations={"readOnlyHint": False, "destructiveHint": False, "idempotentHint": True, "openWorldHint": False},
)
mcp.add_tool(
    "note_list",
    "列出或按关键词/标签检索已保存的个人便签。",
    {
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "可选：标题或正文关键词"},
            "tag": {"type": "string", "description": "可选：按标签过滤"},
        },
    },
    note_list,
    annotations={"readOnlyHint": True, "destructiveHint": False, "idempotentHint": True, "openWorldHint": False},
)
mcp.add_tool(
    "note_delete",
    "按标题删除一条已保存的个人便签。",
    {
        "type": "object",
        "properties": {
            "title": {"type": "string", "description": "要删除的便签标题"},
        },
        "required": ["title"],
    },
    note_delete,
    annotations={"readOnlyHint": False, "destructiveHint": True, "idempotentHint": True, "openWorldHint": False},
)

if __name__ == "__main__":
    mcp.serve()
