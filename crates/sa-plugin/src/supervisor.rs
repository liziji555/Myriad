//! 插件故障隔离策略、滑动窗口熔断器、指数退避与输出安全截断（框架总纲 第 5.7 节）。

use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// 普通调用默认超时（秒）：60 秒（总纲 §5.7）。
pub const DEFAULT_CALL_TIMEOUT_SECS: u64 = 60;
/// 调用超时硬上限（秒）：10 分钟（总纲 §5.7）。
pub const MAX_CALL_TIMEOUT_SECS: u64 = 600;
/// 默认返回给 Bot 上下文的文本输出上限：256 KiB（02 §7.3）。
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// 指数退避初始等待时间：1 秒（总纲 §5.7）。
pub const DEFAULT_INITIAL_BACKOFF_SECS: u64 = 1;
/// 指数退避最大等待时间：5 分钟（总纲 §5.7）。
pub const DEFAULT_MAX_BACKOFF_SECS: u64 = 300;
/// 熔断统计滑动窗口：5 分钟（总纲 §5.7）。
pub const DEFAULT_CIRCUIT_WINDOW_SECS: u64 = 300;
/// 熔断阈值：窗口内失败 5 次即熔断不再自动重启（总纲 §5.7）。
pub const DEFAULT_CIRCUIT_THRESHOLD: u32 = 5;
/// 资源巡检默认间隔：2 秒。
pub const DEFAULT_RESOURCE_POLL_SECS: u64 = 2;
/// 连续 stdout 协议违规/超限行触发强杀的默认阈值。
pub const DEFAULT_MAX_CONSECUTIVE_PROTOCOL_ERRORS: u32 = 5;

/// 宿主级故障隔离策略（支持测试环境调小时间参数以快速验证退避、熔断与资源限额）。
#[derive(Debug, Clone)]
pub struct FaultPolicy {
    /// 进程退出后自动重启的初始退避间隔（默认 1s）。
    pub initial_backoff: Duration,
    /// 自动重启退避上限（默认 5min）。
    pub max_backoff: Duration,
    /// 熔断统计滑动时间窗口（默认 5min）。
    pub circuit_window: Duration,
    /// 滑动窗口内失败达到此次数即触发熔断（默认 5 次）。
    pub circuit_threshold: u32,
    /// 非钩子调用默认超时（默认 60s）。
    pub default_call_timeout: Duration,
    /// 任意调用超时硬上限（默认 10min）。
    pub max_call_timeout: Duration,
    /// 内存/子进程数巡检周期（默认 2s）。
    pub resource_poll_interval: Duration,
    /// 返回给上层/Bot 的输出体积上限（默认 256 KiB，超过截断并提示）。
    pub max_output_bytes: usize,
    /// 连续协议违规或超长输出行达到此次数即强杀失控插件进程（默认 5）。
    pub max_consecutive_protocol_errors: u32,
    /// 是否启用自动重启监督（默认 true；关闭时首次失败直接标 Failed）。
    pub auto_restart: bool,
}

impl Default for FaultPolicy {
    fn default() -> Self {
        Self {
            initial_backoff: Duration::from_secs(DEFAULT_INITIAL_BACKOFF_SECS),
            max_backoff: Duration::from_secs(DEFAULT_MAX_BACKOFF_SECS),
            circuit_window: Duration::from_secs(DEFAULT_CIRCUIT_WINDOW_SECS),
            circuit_threshold: DEFAULT_CIRCUIT_THRESHOLD,
            default_call_timeout: Duration::from_secs(DEFAULT_CALL_TIMEOUT_SECS),
            max_call_timeout: Duration::from_secs(MAX_CALL_TIMEOUT_SECS),
            resource_poll_interval: Duration::from_secs(DEFAULT_RESOURCE_POLL_SECS),
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            max_consecutive_protocol_errors: DEFAULT_MAX_CONSECUTIVE_PROTOCOL_ERRORS,
            auto_restart: true,
        }
    }
}

/// 单次故障记账后的监督决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureAction {
    /// 按指数退避间隔等待后自动重启。
    RestartAfter { delay: Duration, attempt: u32 },
    /// 窗口内失败次数达上限，触发熔断：停止自动重启，需人工介入。
    TripCircuit { count: u32 },
}

/// 单个插件的滑动窗口熔断器（记录窗口内失败时间与连续退避指数）。
#[derive(Debug, Default)]
pub struct CircuitBreaker {
    failures: VecDeque<Instant>,
    consecutive_failures: u32,
    tripped: bool,
}

impl CircuitBreaker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_tripped(&self) -> bool {
        self.tripped
    }

    pub fn failure_count_in_window(&mut self, now: Instant, window: Duration) -> u32 {
        self.prune(now, window);
        self.failures.len() as u32
    }

    fn prune(&mut self, now: Instant, window: Duration) {
        while let Some(&front) = self.failures.front() {
            if now.saturating_duration_since(front) > window {
                self.failures.pop_front();
            } else {
                break;
            }
        }
    }

    /// 记录一次故障（崩溃、心跳失联、资源超限、洪水强杀或自动重启握手失败）并返回下一步动作。
    pub fn record_failure(&mut self, now: Instant, policy: &FaultPolicy) -> FailureAction {
        self.prune(now, policy.circuit_window);
        self.failures.push_back(now);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);

        let count = self.failures.len() as u32;
        if !policy.auto_restart || count >= policy.circuit_threshold.max(1) {
            self.tripped = true;
            return FailureAction::TripCircuit { count };
        }

        // 1s, 2s, 4s, 8s ... 上限 max_backoff（默认 5 分钟）
        let exp = self.consecutive_failures.saturating_sub(1).min(20);
        let mult = 1u32 << exp;
        let delay = policy
            .initial_backoff
            .saturating_mul(mult)
            .min(policy.max_backoff);
        FailureAction::RestartAfter {
            delay,
            attempt: count,
        }
    }

    /// 手动重启、停用或卸载时彻底重置熔断状态。
    pub fn reset(&mut self) {
        self.failures.clear();
        self.consecutive_failures = 0;
        self.tripped = false;
    }
}

/// 安全按 UTF-8 字符边界截断超长文本输出，并附加中文截断提示，避免撑爆 Bot 上下文（总纲 §5.7）。
pub fn truncate_output_text(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let notice = format!("\n…[插件输出超过 {max_bytes} 字节上限，已截断]");
    let mut out = String::with_capacity(end + notice.len());
    out.push_str(&text[..end]);
    out.push_str(&notice);
    (out, true)
}

/// 递归截断 JSON 值中过长的字符串字段，确保返回给调用方的 JSON 体积不会撑爆上下文。
/// 返回 `true` 表示发生了至少一次截断。
pub fn truncate_json_value(value: &mut Value, max_bytes: usize) -> bool {
    let serialized_len = serde_json::to_vec(value).map(|v| v.len()).unwrap_or(0);
    if serialized_len <= max_bytes {
        return false;
    }
    let mut truncated = false;
    truncate_json_strings_inner(value, max_bytes, &mut truncated);
    if !truncated {
        // 结构本身（例如超大数字/布尔数组）超限时，折叠为带提示的摘要对象
        *value = serde_json::json!({
            "truncated": true,
            "original_bytes": serialized_len,
            "notice": format!("插件返回 JSON 体积 {serialized_len} 字节超过 {max_bytes} 字节上限，已截断")
        });
        return true;
    }
    // 再次检查总体积，防止大量中等长度字符串叠加仍超限
    let after_len = serde_json::to_vec(value).map(|v| v.len()).unwrap_or(0);
    if after_len > max_bytes.saturating_mul(2) {
        *value = serde_json::json!({
            "truncated": true,
            "original_bytes": serialized_len,
            "notice": format!("插件返回 JSON 体积 {serialized_len} 字节超过 {max_bytes} 字节上限，已截断")
        });
    }
    true
}

fn truncate_json_strings_inner(value: &mut Value, max_bytes: usize, truncated: &mut bool) {
    match value {
        Value::String(s) => {
            if s.len() > max_bytes {
                let (cut, did) = truncate_output_text(s, max_bytes);
                if did {
                    *s = cut;
                    *truncated = true;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                truncate_json_strings_inner(item, max_bytes, truncated);
            }
        }
        Value::Object(map) => {
            for (_, v) in map.iter_mut() {
                truncate_json_strings_inner(v, max_bytes, truncated);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_backoff_and_circuit_breaker_trip_on_fifth_failure() {
        let policy = FaultPolicy::default();
        let mut cb = CircuitBreaker::new();
        let t0 = Instant::now();

        let a1 = cb.record_failure(t0, &policy);
        assert_eq!(
            a1,
            FailureAction::RestartAfter {
                delay: Duration::from_secs(1),
                attempt: 1
            }
        );
        let a2 = cb.record_failure(t0 + Duration::from_secs(1), &policy);
        assert_eq!(
            a2,
            FailureAction::RestartAfter {
                delay: Duration::from_secs(2),
                attempt: 2
            }
        );
        let a3 = cb.record_failure(t0 + Duration::from_secs(3), &policy);
        assert_eq!(
            a3,
            FailureAction::RestartAfter {
                delay: Duration::from_secs(4),
                attempt: 3
            }
        );
        let a4 = cb.record_failure(t0 + Duration::from_secs(7), &policy);
        assert_eq!(
            a4,
            FailureAction::RestartAfter {
                delay: Duration::from_secs(8),
                attempt: 4
            }
        );
        assert!(!cb.is_tripped());

        let a5 = cb.record_failure(t0 + Duration::from_secs(15), &policy);
        assert_eq!(a5, FailureAction::TripCircuit { count: 5 });
        assert!(cb.is_tripped());

        cb.reset();
        assert!(!cb.is_tripped());
    }

    #[test]
    fn sliding_window_expires_old_failures() {
        let policy = FaultPolicy {
            circuit_window: Duration::from_secs(10),
            circuit_threshold: 3,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(4),
            ..FaultPolicy::default()
        };
        let mut cb = CircuitBreaker::new();
        let t0 = Instant::now();
        assert!(matches!(
            cb.record_failure(t0, &policy),
            FailureAction::RestartAfter { .. }
        ));
        assert!(matches!(
            cb.record_failure(t0 + Duration::from_secs(1), &policy),
            FailureAction::RestartAfter { .. }
        ));
        // 超过 10 秒窗口后，旧的 2 次失败滑出窗口，这次只是窗口内第 1 次失败，不应触发熔断
        let later = cb.record_failure(t0 + Duration::from_secs(12), &policy);
        assert!(matches!(
            later,
            FailureAction::RestartAfter { attempt: 1, .. }
        ));
        assert!(!cb.is_tripped());
    }

    #[test]
    fn truncate_output_text_preserves_utf8_boundaries() {
        let chinese = "你好世界".repeat(10); // 120 bytes
        let (cut, did) = truncate_output_text(&chinese, 10);
        assert!(did);
        assert!(cut.starts_with("你好世"));
        assert!(cut.contains("已截断"));
    }

    #[test]
    fn truncate_json_value_bounds_large_strings_and_arrays() {
        let mut v = serde_json::json!({ "text": "a".repeat(2048) });
        assert!(truncate_json_value(&mut v, 256));
        assert!(v["text"].as_str().unwrap().contains("已截断"));

        let mut arr = serde_json::json!((0..1000).collect::<Vec<i32>>());
        assert!(truncate_json_value(&mut arr, 128));
        assert_eq!(arr["truncated"], serde_json::json!(true));
    }
}
