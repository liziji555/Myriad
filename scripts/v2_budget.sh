#!/usr/bin/env bash
# Myriad 2.0 体积、依赖、冷启动与内存预算测量脚本（M1 起的硬门禁账单）。
# 用法：
#   scripts/v2_budget.sh                          # 输出实测账单
#   scripts/v2_budget.sh --max-sa-mb 15           # 超出体积预算即非零退出
#   scripts/v2_budget.sh --max-rss-mb 25          # 超出无界面内存预算即非零退出

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MAX_SA_MB=""
MAX_RSS_MB=""
PORT=4598

while [[ $# -gt 0 ]]; do
  case "$1" in
    --max-sa-mb)
      MAX_SA_MB="$2"
      shift 2
      ;;
    --max-rss-mb)
      MAX_RSS_MB="$2"
      shift 2
      ;;
    --port)
      PORT="$2"
      shift 2
      ;;
    *)
      echo "未知参数：$1" >&2
      exit 2
      ;;
  esac
done

BIN="$ROOT/target/release/sa"
if [[ ! -x "$BIN" ]]; then
  echo "缺少 $BIN，请先执行 cargo build --release --locked -p sa-cli" >&2
  exit 1
fi

SA_BYTES=$(stat -c '%s' "$BIN" 2>/dev/null || stat -f '%z' "$BIN")
SA_MB=$(awk "BEGIN { printf \"%.2f\", $SA_BYTES / 1048576 }")

DESK_BIN="$ROOT/desktop/target/release/superagent-desktop"
DESK_MB="未构建"
if [[ -x "$DESK_BIN" ]]; then
  DESK_BYTES=$(stat -c '%s' "$DESK_BIN" 2>/dev/null || stat -f '%z' "$DESK_BIN")
  DESK_MB="$(awk "BEGIN { printf \"%.2f\", $DESK_BYTES / 1048576 }") MB"
fi

RUST_LOC=$(find crates -path '*/src/*.rs' -exec cat {} + | wc -l | tr -d ' ')
WEB_JS_KB="未构建"
if [[ -d web/dist/assets ]]; then
  WEB_MAIN_BYTES=$(cat web/dist/assets/index-*.js 2>/dev/null | wc -c | tr -d ' ')
  WEB_JS_BYTES=$(cat web/dist/assets/*.js 2>/dev/null | wc -c | tr -d ' ')
  WEB_JS_KB="首屏 $(awk "BEGIN { printf \"%.1f\", $WEB_MAIN_BYTES / 1024 }") KB / 全量 $(awk "BEGIN { printf \"%.1f\", $WEB_JS_BYTES / 1024 }") KB"
fi
DEPS_COUNT=$(cargo tree --offline -p sa-cli --prefix none 2>/dev/null | sort -u | wc -l | tr -d ' ')

TMP_DIR=$(mktemp -d)
cleanup() {
  if [[ -n "${SRV_PID:-}" ]]; then
    kill "$SRV_PID" 2>/dev/null || true
    wait "$SRV_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

T0=$(date +%s%3N)
SA_DATA_DIR="$TMP_DIR" "$BIN" serve --port "$PORT" >"$TMP_DIR/serve.log" 2>&1 &
SRV_PID=$!

HEALTH_MS="timeout"
for _ in $(seq 1 100); do
  if curl -fsS "http://127.0.0.1:${PORT}/api/health" >/dev/null 2>&1; then
    T1=$(date +%s%3N)
    HEALTH_MS=$((T1 - T0))
    break
  fi
  sleep 0.05
done

sleep 1
RSS_KB=$(awk '/^VmRSS:/{print $2+0}' "/proc/$SRV_PID/status" 2>/dev/null || echo 0)
RSS_MB=$(awk "BEGIN { printf \"%.2f\", $RSS_KB / 1024 }")

echo "=== Myriad 2.0 预算账单 ==="
echo "  CLI 二进制 (sa):         ${SA_MB} MB (${SA_BYTES} bytes)"
echo "  桌面端二进制:             ${DESK_MB}"
echo "  无界面冷启动 (/health):   ${HEALTH_MS} ms"
echo "  无界面空闲内存 (VmRSS):   ${RSS_MB} MB (${RSS_KB} kB)"
echo "  Rust 核心源码行数:        ${RUST_LOC} 行"
echo "  第三方依赖 crate 数:      ${DEPS_COUNT}"
echo "  前端 JS 产物体积:         ${WEB_JS_KB}"

FAILED=0
if [[ -n "$MAX_SA_MB" ]]; then
  OVER=$(awk "BEGIN { print ($SA_BYTES > $MAX_SA_MB * 1048576) ? 1 : 0 }")
  if [[ "$OVER" -eq 1 ]]; then
    echo "✗ 超出 CLI 体积预算：${SA_MB} MB > ${MAX_SA_MB} MB" >&2
    FAILED=1
  else
    echo "✓ 满足 CLI 体积预算：${SA_MB} MB <= ${MAX_SA_MB} MB"
  fi
fi

if [[ -n "$MAX_RSS_MB" ]]; then
  OVER=$(awk "BEGIN { print ($RSS_KB > $MAX_RSS_MB * 1024) ? 1 : 0 }")
  if [[ "$OVER" -eq 1 ]]; then
    echo "✗ 超出无界面内存预算：${RSS_MB} MB > ${MAX_RSS_MB} MB" >&2
    FAILED=1
  else
    echo "✓ 满足无界面内存预算：${RSS_MB} MB <= ${MAX_RSS_MB} MB"
  fi
fi

exit "$FAILED"
