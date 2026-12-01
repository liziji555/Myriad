//! 标准输入输出（stdio）JSON-RPC 2.0 插件进程传输层（02 插件协议 第 2、3、4.7、5 节）：
//!
//! - 通过 `sa_tools::process::Tree` 启动插件子进程，确保 Unix 进程组与 Windows 作业对象可整体回收；
//! - 读写两侧严格执行 4 MiB 单条消息上限（无界长行不会拖垮宿主内存）；
//! - 捕获 stderr 到有界日志环形缓冲；
//! - 支持并发请求复用、流式 `$/progress` 分发、`CancellationToken` 触发 `$/cancel`、
//!   周期心跳 `ping` 检测、插件回调宿主服务及优雅 `shutdown` + `exit` 关闭。

use crate::manifest::resolve_absolute_path;
use crate::resource::measure_process_tree;
use crate::supervisor::{DEFAULT_MAX_CONSECUTIVE_PROTOCOL_ERRORS, DEFAULT_RESOURCE_POLL_SECS};
use crate::{PluginError, Result};
use async_trait::async_trait;
use sa_protocol::plugin::{
    error_code, methods, CancelNotification, CardShowParams, CardShowResult, CardUpdateParams,
    EmptyParams, HostArtifactGetParams, HostArtifactGetResult, HostArtifactPutParams,
    HostArtifactPutResult, HostCapabilities, HostConfigGetParams, HostConfigGetResult, HostInfo,
    HostNotifyParams, HostTraceQueryParams, HostTraceQueryResult, InitializeParams,
    InitializeResult, JsonRpcError, JsonRpcId, JsonRpcNotification, JsonRpcRequest,
    JsonRpcResponse, PluginManifest, ProgressNotification, HANDSHAKE_TIMEOUT_SECS,
    HEARTBEAT_INTERVAL_SECS, HEARTBEAT_MAX_MISSES, HEARTBEAT_TIMEOUT_SECS, JSONRPC_VERSION,
    MAX_MESSAGE_BYTES, PLUGIN_PROTOCOL_MAJOR, PLUGIN_PROTOCOL_VERSION,
};
use sa_tools::process::Tree;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// 每个插件在内存中保留的 stderr 日志最大行数。
pub const MAX_STDERR_LOG_LINES: usize = 500;
const MAX_STDERR_LINE_BYTES: usize = 4096;
const GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const GRACEFUL_EXIT_WAIT: Duration = Duration::from_secs(2);
const HARD_STDIN_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const CANCEL_REPLY_GRACE: Duration = Duration::from_millis(200);
const WRITER_QUEUE_CAPACITY: usize = 256;

/// 插件主动调用宿主服务的回调接口（02 第 4.6、4.7 节）。
#[async_trait]
pub trait HostCallbacks: Send + Sync {
    async fn notify(
        &self,
        plugin: &str,
        params: HostNotifyParams,
    ) -> std::result::Result<(), JsonRpcError>;

    async fn config_get(
        &self,
        plugin: &str,
        params: HostConfigGetParams,
    ) -> std::result::Result<HostConfigGetResult, JsonRpcError>;

    async fn card_show(
        &self,
        plugin: &str,
        params: CardShowParams,
    ) -> std::result::Result<CardShowResult, JsonRpcError>;

    async fn card_update(
        &self,
        plugin: &str,
        params: CardUpdateParams,
    ) -> std::result::Result<(), JsonRpcError>;

    async fn artifact_get(
        &self,
        plugin: &str,
        params: HostArtifactGetParams,
    ) -> std::result::Result<HostArtifactGetResult, JsonRpcError> {
        let _ = (plugin, params);
        Err(JsonRpcError {
            code: error_code::METHOD_NOT_FOUND,
            message: "host/artifact/get 尚未接入产物库（P3-2 接入）".into(),
            data: None,
        })
    }

    async fn artifact_put(
        &self,
        plugin: &str,
        params: HostArtifactPutParams,
    ) -> std::result::Result<HostArtifactPutResult, JsonRpcError> {
        let _ = (plugin, params);
        Err(JsonRpcError {
            code: error_code::METHOD_NOT_FOUND,
            message: "host/artifact/put 尚未接入产物库（P3-2 接入）".into(),
            data: None,
        })
    }

    async fn trace_query(
        &self,
        plugin: &str,
        params: HostTraceQueryParams,
    ) -> std::result::Result<HostTraceQueryResult, JsonRpcError> {
        let _ = (plugin, params);
        Ok(HostTraceQueryResult { items: vec![] })
    }

    /// 进程异常退出或连续心跳失败时回调宿主更新插件状态。
    async fn on_unhealthy(&self, plugin: &str, reason: String);
}

/// 单个插件进程的超时与心跳参数。
#[derive(Debug, Clone)]
pub struct ProcessConfig {
    pub host_info: HostInfo,
    pub host_capabilities: HostCapabilities,
    pub locale: String,
    pub handshake_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub heartbeat_timeout: Duration,
    pub heartbeat_max_misses: u32,
    pub max_message_bytes: usize,
    /// 可选进程树常驻内存上限（字节，来自清单 `[limits].memory_mb`）。
    pub memory_limit_bytes: Option<u64>,
    /// 可选进程树存活进程数上限（来自清单 `[limits].max_processes`）。
    pub max_processes: Option<u32>,
    /// 资源监控巡检周期。
    pub resource_poll_interval: Duration,
    /// 连续协议违规/超长输出行达到此次数即强杀失控插件进程。
    pub max_consecutive_protocol_errors: u32,
    /// 宿主显式授权给该插件透传的环境变量名白名单（与清单 `permissions.secrets` 取交集，清单本身不得自我授权）。
    pub approved_secrets: BTreeSet<String>,
    pub extra_env: BTreeMap<String, String>,
}

impl Default for ProcessConfig {
    fn default() -> Self {
        Self {
            host_info: HostInfo {
                name: "myriad".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            host_capabilities: default_host_capabilities(false),
            locale: "zh-CN".into(),
            handshake_timeout: Duration::from_secs(HANDSHAKE_TIMEOUT_SECS),
            heartbeat_interval: Duration::from_secs(HEARTBEAT_INTERVAL_SECS),
            heartbeat_timeout: Duration::from_secs(HEARTBEAT_TIMEOUT_SECS),
            heartbeat_max_misses: HEARTBEAT_MAX_MISSES,
            max_message_bytes: MAX_MESSAGE_BYTES,
            memory_limit_bytes: None,
            max_processes: None,
            resource_poll_interval: Duration::from_secs(DEFAULT_RESOURCE_POLL_SECS),
            max_consecutive_protocol_errors: DEFAULT_MAX_CONSECUTIVE_PROTOCOL_ERRORS,
            approved_secrets: BTreeSet::new(),
            extra_env: BTreeMap::new(),
        }
    }
}

pub fn default_host_capabilities(trace_read: bool) -> HostCapabilities {
    use sa_protocol::plugin::{CardKind, EmptyCapability, HostCardCapability, HostTraceCapability};
    HostCapabilities {
        host_notify: Some(EmptyCapability::default()),
        host_artifact: Some(EmptyCapability::default()),
        host_trace: Some(HostTraceCapability {
            read: trace_read,
            extra: BTreeMap::new(),
        }),
        card: Some(HostCardCapability {
            kinds: vec![
                CardKind::Markdown,
                CardKind::Table,
                CardKind::Kv,
                CardKind::Progress,
                CardKind::Image,
            ],
            extra: BTreeMap::new(),
        }),
        extra: BTreeMap::new(),
    }
}

struct WriteJob {
    bytes: Vec<u8>,
    /// 若调用方在 writer 开始发送前已取消或超时，跳过本帧不发送。
    skip_if_unstarted: Arc<AtomicBool>,
    /// writer 开始实际写本帧时置为 true；调用方据此决定是否追加 `$/cancel`。
    started: Arc<AtomicBool>,
    done_tx: Option<oneshot::Sender<Result<()>>>,
}

struct PendingCall {
    reply_tx: oneshot::Sender<Result<Value>>,
    progress_tx: Option<mpsc::UnboundedSender<Value>>,
}

struct SharedState {
    plugin_name: String,
    writer_tx: mpsc::Sender<WriteJob>,
    /// 仅当独立写入任务触发硬超时或底层管道写错时置 true（调用方取消不会破坏整帧边界）。
    stdin_broken: AtomicBool,
    pending: Mutex<HashMap<JsonRpcId, PendingCall>>,
    next_id: AtomicI64,
    logs: Mutex<VecDeque<String>>,
    shutting_down: AtomicBool,
    /// 确保同一进程实例最多向宿主上报一次 `on_unhealthy`，防止资源强杀/心跳/EOF 重复消耗熔断额度。
    unhealthy_notified: AtomicBool,
    max_message_bytes: usize,
    trace_read_allowed: bool,
    host_capabilities: HostCapabilities,
}

/// 单个正在运行的插件 stdio 进程句柄。
pub struct PluginProcess {
    shared: Arc<SharedState>,
    initialize_result: InitializeResult,
    tree: Arc<AsyncMutex<Tree>>,
    stop_token: CancellationToken,
    writer_task: Mutex<Option<JoinHandle<()>>>,
    reader_task: Mutex<Option<JoinHandle<()>>>,
    stderr_task: Mutex<Option<JoinHandle<()>>>,
    heartbeat_task: Mutex<Option<JoinHandle<()>>>,
    resource_task: Mutex<Option<JoinHandle<()>>>,
}

impl PluginProcess {
    /// 启动插件子进程并完成 `initialize` → `initialized` 握手（02 第 3.1 节）。
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_and_handshake(
        plugin_dir: &Path,
        data_dir: &Path,
        command: &[String],
        manifest: &PluginManifest,
        plugin_config: BTreeMap<String, Value>,
        cfg: ProcessConfig,
        callbacks: Arc<dyn HostCallbacks>,
    ) -> Result<Arc<Self>> {
        if command.is_empty() || command[0].trim().is_empty() {
            return Err(PluginError::InvalidManifest("插件启动命令不能为空".into()));
        }
        std::fs::create_dir_all(data_dir)?;
        let plugin_dir_abs = resolve_absolute_path(plugin_dir)?;
        let data_dir_abs = resolve_absolute_path(data_dir)?;

        let program = resolve_program(&plugin_dir_abs, &command[0]);
        let mut cmd = Command::new(&program);
        cmd.args(&command[1..])
            .current_dir(&plugin_dir_abs)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear();

        // 仅继承最小运行环境 + 经宿主显式授权且清单 permissions.secrets 声明的环境变量，杜绝清单自我授权泄露宿主密钥。
        for key in [
            "PATH",
            "HOME",
            "USER",
            "TMPDIR",
            "TEMP",
            "TMP",
            "SystemRoot",
            "SYSTEMROOT",
            "COMSPEC",
            "PATHEXT",
            "LANG",
            "LC_ALL",
            "RUST_BACKTRACE",
        ] {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        for secret_var in &manifest.permissions.secrets {
            if cfg.approved_secrets.contains(secret_var) {
                if let Ok(val) = std::env::var(secret_var) {
                    cmd.env(secret_var, val);
                }
            }
        }
        for (k, v) in &cfg.extra_env {
            cmd.env(k, v);
        }

        let mut tree_raw = Tree::spawn(cmd).map_err(|e| {
            PluginError::Process(format!("启动插件进程「{}」失败：{e}", program.display()))
        })?;
        let root_pid = tree_raw.id();
        let stdin = tree_raw
            .stdin()
            .ok_or_else(|| PluginError::Process("无法获取插件 stdin 管道".into()))?;
        let stdout = tree_raw
            .stdout()
            .ok_or_else(|| PluginError::Process("无法获取插件 stdout 管道".into()))?;
        let stderr = tree_raw.stderr();
        let tree = Arc::new(AsyncMutex::new(tree_raw));

        let trace_read = manifest.permissions.trace.read;
        let mut host_caps = cfg.host_capabilities.clone();
        if let Some(tc) = host_caps.host_trace.as_mut() {
            tc.read = trace_read;
        }

        let (writer_tx, mut write_rx) = mpsc::channel::<WriteJob>(WRITER_QUEUE_CAPACITY);

        let shared = Arc::new(SharedState {
            plugin_name: manifest.plugin.name.clone(),
            writer_tx,
            stdin_broken: AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            logs: Mutex::new(VecDeque::with_capacity(MAX_STDERR_LOG_LINES)),
            shutting_down: AtomicBool::new(false),
            unhealthy_notified: AtomicBool::new(false),
            max_message_bytes: cfg.max_message_bytes,
            trace_read_allowed: trace_read,
            host_capabilities: host_caps.clone(),
        });

        let stop_token = CancellationToken::new();

        // 0. 独立 stdin 写入任务：一旦开始写一帧便独立于调用方取消令牌，在硬超时内保证整帧完整发出；
        //    未开始写的已取消请求直接跳过；仅当底层写错或超过硬超时时关闭通道并上报不健康。
        let shared_writer = shared.clone();
        let cb_writer = callbacks.clone();
        let writer_stop = stop_token.clone();
        let writer_task = tokio::spawn(async move {
            let mut stdin = stdin;
            loop {
                let maybe_job = tokio::select! {
                    _ = writer_stop.cancelled() => None,
                    j = write_rx.recv() => j,
                };
                let Some(mut job) = maybe_job else {
                    break;
                };
                if job.skip_if_unstarted.load(Ordering::SeqCst) {
                    continue;
                }
                job.started.store(true, Ordering::SeqCst);
                let write_res = tokio::select! {
                    _ = writer_stop.cancelled() => {
                        Err(PluginError::Process("插件写入任务已关闭".into()))
                    }
                    res = tokio::time::timeout(HARD_STDIN_WRITE_TIMEOUT, async {
                        stdin.write_all(&job.bytes).await?;
                        stdin.flush().await
                    }) => {
                        match res {
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(e)) => Err(PluginError::Process(format!("写入插件 stdin 失败：{e}"))),
                            Err(_) => Err(PluginError::Timeout("插件 stdin 持续阻塞超过硬超时上限".into())),
                        }
                    }
                };
                let fatal = write_res.is_err();
                if let Some(tx) = job.done_tx.take() {
                    let _ = tx.send(write_res);
                }
                if fatal {
                    shared_writer.stdin_broken.store(true, Ordering::SeqCst);
                    drop(stdin);
                    notify_unhealthy_once(
                        &shared_writer,
                        &cb_writer,
                        "插件 stdin 写入通道阻塞或中断".into(),
                    )
                    .await;
                    break;
                }
            }
        });

        // 1. stderr 日志收集任务
        let stderr_task = stderr.map(|err_pipe| {
            let shared_err = shared.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(err_pipe);
                loop {
                    match read_bounded_line(&mut reader, MAX_STDERR_LINE_BYTES).await {
                        Ok(LineRead::Eof) | Err(_) => break,
                        Ok(LineRead::Line(bytes)) => {
                            let line = String::from_utf8_lossy(&bytes).trim_end().to_string();
                            push_log(&shared_err, line);
                        }
                        Ok(LineRead::TooLong) => {
                            push_log(&shared_err, "[stderr 单行超过 4 KiB，已截断]".into());
                        }
                    }
                }
            })
        });

        // 2. stdout JSON-RPC 读取与分发任务（带连续协议违规/狂输出洪水强杀保护）
        let shared_reader = shared.clone();
        let cb_reader = callbacks.clone();
        let reader_stop = stop_token.clone();
        let tree_reader = tree.clone();
        let max_proto_errors = cfg.max_consecutive_protocol_errors.max(1);
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut consecutive_proto_errors: u32 = 0;
            loop {
                let read_res = tokio::select! {
                    _ = reader_stop.cancelled() => break,
                    res = read_bounded_line(&mut reader, shared_reader.max_message_bytes) => res,
                };
                let mut had_proto_error = false;
                match read_res {
                    Ok(LineRead::Eof) => break,
                    Err(e) => {
                        push_log(&shared_reader, format!("[stdout 读取错误] {e}"));
                        break;
                    }
                    Ok(LineRead::TooLong) => {
                        had_proto_error = true;
                        push_log(
                            &shared_reader,
                            format!(
                                "[协议违规] 插件发送的单条消息超过 {} 字节上限（-32004），已丢弃",
                                shared_reader.max_message_bytes
                            ),
                        );
                    }
                    Ok(LineRead::Line(bytes)) => {
                        let line = match String::from_utf8(bytes) {
                            Ok(s) => s,
                            Err(_) => {
                                had_proto_error = true;
                                push_log(&shared_reader, "[协议违规] 插件输出非 UTF-8 数据".into());
                                String::new()
                            }
                        };
                        if !had_proto_error {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if !handle_incoming_line(&shared_reader, &cb_reader, trimmed).await {
                                had_proto_error = true;
                            }
                        }
                    }
                }
                if had_proto_error {
                    consecutive_proto_errors = consecutive_proto_errors.saturating_add(1);
                    if consecutive_proto_errors >= max_proto_errors {
                        let reason = format!(
                            "插件 stdout 连续 {consecutive_proto_errors} 次超限或协议违规，已强制终止进程"
                        );
                        push_log(&shared_reader, format!("[洪水保护] {reason}"));
                        shared_reader.stdin_broken.store(true, Ordering::SeqCst);
                        fail_all_pending(&shared_reader, &reason);
                        tree_reader.lock().await.kill();
                        notify_unhealthy_once(&shared_reader, &cb_reader, reason).await;
                        return;
                    }
                } else {
                    consecutive_proto_errors = 0;
                }
            }
            fail_all_pending(&shared_reader, "插件进程已关闭输出流");
            notify_unhealthy_once(&shared_reader, &cb_reader, "插件进程意外退出".into()).await;
        });

        let cleanup_spawn = |tree: &Arc<AsyncMutex<Tree>>,
                             writer: &JoinHandle<()>,
                             reader: &JoinHandle<()>,
                             stderr: &Option<JoinHandle<()>>| {
            let tree = tree.clone();
            shared.shutting_down.store(true, Ordering::SeqCst);
            stop_token.cancel();
            writer.abort();
            reader.abort();
            if let Some(h) = stderr {
                h.abort();
            }
            async move {
                tree.lock().await.kill();
            }
        };

        // 3. 发送 initialize 并等待握手响应（10 秒超时）
        let init_params = InitializeParams {
            protocol: PLUGIN_PROTOCOL_VERSION.into(),
            host: cfg.host_info.clone(),
            capabilities: host_caps,
            config: plugin_config,
            data_dir: data_dir_abs.to_string_lossy().into_owned(),
            locale: Some(cfg.locale.clone()),
        };
        let init_val = match send_call_raw(
            &shared,
            methods::INITIALIZE,
            serde_json::to_value(&init_params).unwrap(),
            cfg.handshake_timeout,
            CancellationToken::new(),
            None,
        )
        .await
        {
            Ok(v) => v,
            Err(PluginError::Timeout(msg)) => {
                cleanup_spawn(&tree, &writer_task, &reader_task, &stderr_task).await;
                return Err(PluginError::HandshakeTimeout(msg));
            }
            Err(err) => {
                cleanup_spawn(&tree, &writer_task, &reader_task, &stderr_task).await;
                return Err(err);
            }
        };

        let init_result: InitializeResult = match serde_json::from_value(init_val) {
            Ok(r) => r,
            Err(e) => {
                cleanup_spawn(&tree, &writer_task, &reader_task, &stderr_task).await;
                return Err(PluginError::Incompatible(format!(
                    "插件 initialize 返回格式不合法：{e}"
                )));
            }
        };

        // 4. 检查插件声明的协议主版本兼容性（02 第 3.1 节：主版本不同回 -32003 并标为不兼容）
        // 在强制回收前给已完成 initialize 的候选进程有界优雅关停窗口（shutdown -> exit -> wait），
        // 避免其在共享 data_dir 留存未释放的文件锁阻碍旧版本回滚。
        if !is_protocol_major_supported(&init_result.protocol) {
            shared.shutting_down.store(true, Ordering::SeqCst);
            let _ = send_call_raw(
                &shared,
                methods::SHUTDOWN,
                json!({}),
                Duration::from_secs(1),
                CancellationToken::new(),
                None,
            )
            .await;
            let _ = enqueue_notification_best_effort(&shared, methods::EXIT, None);
            {
                let mut t = tree.lock().await;
                let _ = tokio::time::timeout(Duration::from_millis(500), t.wait()).await;
            }
            cleanup_spawn(&tree, &writer_task, &reader_task, &stderr_task).await;
            return Err(PluginError::Incompatible(format!(
                "插件协议版本「{}」与宿主主版本 {}.x 不兼容",
                init_result.protocol, PLUGIN_PROTOCOL_MAJOR
            )));
        }

        // 5. 发送 initialized 通知
        if let Err(err) = send_notification_raw(
            &shared,
            methods::INITIALIZED,
            Some(json!({})),
            cfg.handshake_timeout,
        )
        .await
        {
            shared.shutting_down.store(true, Ordering::SeqCst);
            let _ = send_call_raw(
                &shared,
                methods::SHUTDOWN,
                json!({}),
                Duration::from_millis(500),
                CancellationToken::new(),
                None,
            )
            .await;
            let _ = enqueue_notification_best_effort(&shared, methods::EXIT, None);
            {
                let mut t = tree.lock().await;
                let _ = tokio::time::timeout(Duration::from_millis(300), t.wait()).await;
            }
            cleanup_spawn(&tree, &writer_task, &reader_task, &stderr_task).await;
            return Err(err);
        }

        let proc = Arc::new(Self {
            shared,
            initialize_result: init_result,
            tree,
            stop_token,
            writer_task: Mutex::new(Some(writer_task)),
            reader_task: Mutex::new(Some(reader_task)),
            stderr_task: Mutex::new(stderr_task),
            heartbeat_task: Mutex::new(None),
            resource_task: Mutex::new(None),
        });

        // 6. 启动周期心跳任务（02 第 3.2 节：每 30 秒 ping，5 秒超时，连续 3 次失败触发不健康回调）
        if !cfg.heartbeat_interval.is_zero() {
            let hb_shared = proc.shared.clone();
            let hb_stop = proc.stop_token.clone();
            let hb_cb = callbacks.clone();
            let hb_tree = proc.tree.clone();
            let interval = cfg.heartbeat_interval;
            let hb_timeout = cfg.heartbeat_timeout;
            let max_misses = cfg.heartbeat_max_misses.max(1);
            let handle = tokio::spawn(async move {
                let mut misses: u32 = 0;
                loop {
                    tokio::select! {
                        _ = hb_stop.cancelled() => break,
                        _ = tokio::time::sleep(interval) => {}
                    }
                    if hb_shared.shutting_down.load(Ordering::SeqCst) {
                        break;
                    }
                    match send_call_raw(
                        &hb_shared,
                        methods::PING,
                        serde_json::to_value(EmptyParams::default()).unwrap(),
                        hb_timeout,
                        hb_stop.clone(),
                        None,
                    )
                    .await
                    {
                        Ok(_) => {
                            misses = 0;
                        }
                        Err(PluginError::Cancelled(_)) => break,
                        Err(err) => {
                            misses += 1;
                            push_log(
                                &hb_shared,
                                format!("[心跳失败 {misses}/{max_misses}] {err}"),
                            );
                            if misses >= max_misses {
                                let reason = format!("连续 {misses} 次心跳超时无响应");
                                hb_shared.stdin_broken.store(true, Ordering::SeqCst);
                                hb_tree.lock().await.kill();
                                notify_unhealthy_once(&hb_shared, &hb_cb, reason).await;
                                break;
                            }
                        }
                    }
                }
            });
            *proc.heartbeat_task.lock().unwrap() = Some(handle);
        }

        // 7. 启动内存与子进程数上限巡检任务（框架总纲 §5.7 / `[limits]`）
        if (cfg.memory_limit_bytes.is_some() || cfg.max_processes.is_some())
            && !cfg.resource_poll_interval.is_zero()
        {
            if let Some(pid) = root_pid {
                let res_shared = proc.shared.clone();
                let res_stop = proc.stop_token.clone();
                let res_cb = callbacks.clone();
                let res_tree = proc.tree.clone();
                let mem_limit = cfg.memory_limit_bytes;
                let proc_limit = cfg.max_processes;
                let poll = cfg.resource_poll_interval;
                let count_children = proc_limit.is_some();
                let handle = tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = res_stop.cancelled() => break,
                            _ = tokio::time::sleep(poll) => {}
                        }
                        if res_shared.shutting_down.load(Ordering::SeqCst) {
                            break;
                        }
                        let usage = tokio::task::spawn_blocking(move || {
                            measure_process_tree(pid, count_children)
                        })
                        .await
                        .ok()
                        .flatten();
                        let Some(usage) = usage else {
                            break;
                        };
                        if let Some(max_bytes) = mem_limit {
                            if usage.rss_bytes > max_bytes {
                                let rss_mb = usage.rss_bytes as f64 / (1024.0 * 1024.0);
                                let limit_mb = max_bytes as f64 / (1024.0 * 1024.0);
                                let reason = format!(
                                    "插件进程树内存超限（当前 {rss_mb:.1} MiB > 上限 {limit_mb:.1} MiB），已强制停止"
                                );
                                push_log(&res_shared, format!("[资源超限] {reason}"));
                                res_shared.stdin_broken.store(true, Ordering::SeqCst);
                                fail_all_pending(&res_shared, &reason);
                                res_tree.lock().await.kill();
                                notify_unhealthy_once(&res_shared, &res_cb, reason).await;
                                break;
                            }
                        }
                        if let Some(max_procs) = proc_limit {
                            if usage.process_count > max_procs {
                                let reason = format!(
                                    "插件进程数超限（当前 {} > 上限 {}），已强制停止",
                                    usage.process_count, max_procs
                                );
                                push_log(&res_shared, format!("[资源超限] {reason}"));
                                res_shared.stdin_broken.store(true, Ordering::SeqCst);
                                fail_all_pending(&res_shared, &reason);
                                res_tree.lock().await.kill();
                                notify_unhealthy_once(&res_shared, &res_cb, reason).await;
                                break;
                            }
                        }
                    }
                });
                *proc.resource_task.lock().unwrap() = Some(handle);
            }
        }

        Ok(proc)
    }

    pub fn initialize_result(&self) -> &InitializeResult {
        &self.initialize_result
    }

    pub fn logs(&self) -> Vec<String> {
        self.shared.logs.lock().unwrap().iter().cloned().collect()
    }

    pub fn is_unhealthy(&self) -> bool {
        self.shared.unhealthy_notified.load(Ordering::SeqCst)
    }

    /// 发起一次宿主 → 插件 JSON-RPC 请求，支持超时与 `CancellationToken` 自动发送 `$/cancel`。
    pub async fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<Value> {
        send_call_raw(&self.shared, method, params, timeout, cancel, None).await
    }

    /// 发起一次支持流式 `$/progress` 通知的宿主 → 插件请求。
    pub async fn call_with_progress(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: CancellationToken,
        progress_tx: mpsc::UnboundedSender<Value>,
    ) -> Result<Value> {
        send_call_raw(
            &self.shared,
            method,
            params,
            timeout,
            cancel,
            Some(progress_tx),
        )
        .await
    }

    /// 发送一次 `ping` 心跳探测。
    pub async fn ping(&self, timeout: Duration) -> Result<()> {
        let _ = self
            .call(methods::PING, json!({}), timeout, CancellationToken::new())
            .await?;
        Ok(())
    }

    /// 优雅关闭插件（02 第 3 节）：`shutdown` → `exit` → 等待退出，超时或 stdin 阻塞时强制终止整个进程树。
    pub async fn shutdown(&self) {
        if self.shared.shutting_down.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(hb) = self.heartbeat_task.lock().unwrap().take() {
            hb.abort();
        }
        if let Some(rm) = self.resource_task.lock().unwrap().take() {
            rm.abort();
        }
        let mut graceful_exit_sent = false;
        if !self.shared.stdin_broken.load(Ordering::SeqCst) {
            let shutdown_ok = send_call_raw(
                &self.shared,
                methods::SHUTDOWN,
                json!({}),
                GRACEFUL_SHUTDOWN_TIMEOUT,
                CancellationToken::new(),
                None,
            )
            .await
            .is_ok();
            if shutdown_ok && !self.shared.stdin_broken.load(Ordering::SeqCst) {
                graceful_exit_sent =
                    enqueue_notification_best_effort(&self.shared, methods::EXIT, None).is_ok();
            }
        }

        let mut tree = self.tree.lock().await;
        if graceful_exit_sent && !self.shared.stdin_broken.load(Ordering::SeqCst) {
            let _ = tokio::time::timeout(GRACEFUL_EXIT_WAIT, tree.wait()).await;
        }
        // 即便主进程已退出，也顺手清理残留子进程（Unix 进程组 / Windows JobObject）。
        tree.kill();
        self.stop_token.cancel();
        if let Some(writer) = self.writer_task.lock().unwrap().take() {
            writer.abort();
        }
        if let Some(reader) = self.reader_task.lock().unwrap().take() {
            reader.abort();
        }
        let stderr = self.stderr_task.lock().unwrap().take();
        if let Some(stderr) = stderr {
            let _ = tokio::time::timeout(Duration::from_millis(200), stderr).await;
        }
        fail_all_pending(&self.shared, "插件已关闭");
    }
}

fn resolve_program(plugin_dir: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        return p.to_path_buf();
    }
    if raw.starts_with("./") || raw.starts_with(".\\") || raw.contains('/') || raw.contains('\\') {
        plugin_dir.join(p)
    } else {
        PathBuf::from(raw)
    }
}

pub fn is_protocol_major_supported(protocol: &str) -> bool {
    let Some((maj_s, min_s)) = protocol.trim().split_once('.') else {
        return false;
    };
    let valid_num = |s: &str| -> Option<u32> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if s.len() > 1 && s.starts_with('0') {
            return None;
        }
        s.parse::<u32>().ok()
    };
    let Some(major) = valid_num(maj_s) else {
        return false;
    };
    if valid_num(min_s).is_none() {
        return false;
    }
    major == PLUGIN_PROTOCOL_MAJOR
}

async fn notify_unhealthy_once(
    shared: &SharedState,
    callbacks: &Arc<dyn HostCallbacks>,
    reason: String,
) {
    if shared.shutting_down.load(Ordering::SeqCst) {
        return;
    }
    if shared.unhealthy_notified.swap(true, Ordering::SeqCst) {
        return;
    }
    callbacks.on_unhealthy(&shared.plugin_name, reason).await;
}

fn push_log(shared: &SharedState, line: String) {
    let mut logs = shared.logs.lock().unwrap();
    if logs.len() >= MAX_STDERR_LOG_LINES {
        logs.pop_front();
    }
    logs.push_back(line);
}

fn fail_all_pending(shared: &SharedState, reason: &str) {
    let drained: Vec<PendingCall> = {
        let mut map = shared.pending.lock().unwrap();
        map.drain().map(|(_, v)| v).collect()
    };
    for call in drained {
        let _ = call.reply_tx.send(Err(PluginError::Process(reason.into())));
    }
}

fn encode_json_line(shared: &SharedState, value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(value)
        .map_err(|e| PluginError::Process(format!("序列化 JSON-RPC 消息失败：{e}")))?;
    if bytes.len() > shared.max_message_bytes {
        return Err(PluginError::MessageTooLarge(format!(
            "消息体积 {} 字节超过上限 {} 字节",
            bytes.len(),
            shared.max_message_bytes
        )));
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn enqueue_frame_best_effort(shared: &SharedState, value: &Value) -> Result<()> {
    if shared.stdin_broken.load(Ordering::SeqCst) {
        return Err(PluginError::Process(
            "插件 stdin 写入通道已损坏或已关闭".into(),
        ));
    }
    let bytes = encode_json_line(shared, value)?;
    let job = WriteJob {
        bytes,
        skip_if_unstarted: Arc::new(AtomicBool::new(false)),
        started: Arc::new(AtomicBool::new(false)),
        done_tx: None,
    };
    shared
        .writer_tx
        .try_send(job)
        .map_err(|_| PluginError::Process("插件 stdin 发送队列已满或已关闭".into()))
}

fn enqueue_notification_best_effort(
    shared: &SharedState,
    method: &str,
    params: Option<Value>,
) -> Result<()> {
    let notif = JsonRpcNotification {
        jsonrpc: JSONRPC_VERSION.into(),
        method: method.into(),
        params,
    };
    let val = serde_json::to_value(&notif)
        .map_err(|e| PluginError::Process(format!("序列化通知失败：{e}")))?;
    enqueue_frame_best_effort(shared, &val)
}

async fn send_notification_raw(
    shared: &SharedState,
    method: &str,
    params: Option<Value>,
    timeout: Duration,
) -> Result<()> {
    if shared.stdin_broken.load(Ordering::SeqCst) {
        return Err(PluginError::Process(
            "插件 stdin 写入通道已损坏或已关闭".into(),
        ));
    }
    let notif = JsonRpcNotification {
        jsonrpc: JSONRPC_VERSION.into(),
        method: method.into(),
        params,
    };
    let val = serde_json::to_value(&notif)
        .map_err(|e| PluginError::Process(format!("序列化通知失败：{e}")))?;
    let bytes = encode_json_line(shared, &val)?;
    let deadline = Instant::now() + timeout;
    let skip = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = oneshot::channel();
    let job = WriteJob {
        bytes,
        skip_if_unstarted: skip.clone(),
        started,
        done_tx: Some(done_tx),
    };
    tokio::time::timeout_at(deadline, shared.writer_tx.send(job))
        .await
        .map_err(|_| PluginError::Timeout(format!("发送通知 {method} 入队超时")))?
        .map_err(|_| PluginError::Process("插件写入任务已关闭".into()))?;

    match tokio::time::timeout_at(deadline, done_rx).await {
        Ok(Ok(res)) => res,
        Ok(Err(_)) => Err(PluginError::Process("插件写入任务已关闭".into())),
        Err(_) => {
            skip.store(true, Ordering::SeqCst);
            Err(PluginError::Timeout(format!("发送通知 {method} 超时")))
        }
    }
}

async fn send_call_raw(
    shared: &SharedState,
    method: &str,
    params: Value,
    timeout: Duration,
    cancel: CancellationToken,
    progress_tx: Option<mpsc::UnboundedSender<Value>>,
) -> Result<Value> {
    if method != methods::SHUTDOWN && shared.shutting_down.load(Ordering::SeqCst) {
        return Err(PluginError::Rpc {
            code: error_code::SHUTTING_DOWN,
            message: format!("插件正在关闭，拒绝新请求 {method}"),
            retry_after_ms: None,
        });
    }
    if shared.stdin_broken.load(Ordering::SeqCst) {
        return Err(PluginError::Process(
            "插件 stdin 写入通道已损坏，拒绝新请求".into(),
        ));
    }
    let deadline = Instant::now() + timeout;
    let req_id = JsonRpcId::Number(shared.next_id.fetch_add(1, Ordering::Relaxed));
    let (reply_tx, mut reply_rx) = oneshot::channel();
    {
        let mut map = shared.pending.lock().unwrap();
        map.insert(
            req_id.clone(),
            PendingCall {
                reply_tx,
                progress_tx,
            },
        );
    }

    let req = JsonRpcRequest {
        jsonrpc: JSONRPC_VERSION.into(),
        id: req_id.clone(),
        method: method.into(),
        params: Some(params),
    };
    let req_val = serde_json::to_value(&req)
        .map_err(|e| PluginError::Process(format!("序列化请求失败：{e}")))?;
    let bytes = match encode_json_line(shared, &req_val) {
        Ok(b) => b,
        Err(err) => {
            shared.pending.lock().unwrap().remove(&req_id);
            return Err(err);
        }
    };

    let skip = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = oneshot::channel();
    let job = WriteJob {
        bytes,
        skip_if_unstarted: skip.clone(),
        started: started.clone(),
        done_tx: Some(done_tx),
    };

    // 1. 将帧投递给独立写入任务（受同一 deadline 与 cancel 约束；未发出前取消不会产生半截帧）
    let enqueue_res = tokio::select! {
        res = tokio::time::timeout_at(deadline, shared.writer_tx.send(job)) => {
            match res {
                Ok(Ok(())) => Ok(()),
                Ok(Err(_)) => Err(PluginError::Process("插件写入任务已关闭".into())),
                Err(_) => Err(PluginError::Timeout(format!("请求 {method} 写入队列超时"))),
            }
        }
        _ = cancel.cancelled() => {
            Err(PluginError::Cancelled(format!("请求 {method} 已取消")))
        }
    };
    if let Err(err) = enqueue_res {
        shared.pending.lock().unwrap().remove(&req_id);
        return Err(err);
    }

    // 2. 等待写入任务写完本帧；若等待期间取消/超时：
    //    - 尚未开始写 -> skip 生效，帧被直接跳过；
    //    - 已经开始写 -> 写入任务会完整写完本帧不破坏 JSON 边界，此处追加 $/cancel 排在其后。
    let write_done = tokio::select! {
        res = tokio::time::timeout_at(deadline, done_rx) => {
            match res {
                Ok(Ok(Ok(()))) => Ok(()),
                Ok(Ok(Err(e))) => Err(e),
                Ok(Err(_)) => Err(PluginError::Process("插件写入任务已关闭".into())),
                Err(_) => {
                    skip.store(true, Ordering::SeqCst);
                    if started.load(Ordering::SeqCst) {
                        let _ = enqueue_notification_best_effort(
                            shared,
                            methods::CANCEL,
                            Some(serde_json::to_value(CancelNotification { id: req_id.clone() }).unwrap()),
                        );
                    }
                    Err(PluginError::Timeout(format!("请求 {method} 超过 {:?} 未响应", timeout)))
                }
            }
        }
        _ = cancel.cancelled() => {
            skip.store(true, Ordering::SeqCst);
            if started.load(Ordering::SeqCst) {
                let _ = enqueue_notification_best_effort(
                    shared,
                    methods::CANCEL,
                    Some(serde_json::to_value(CancelNotification { id: req_id.clone() }).unwrap()),
                );
            }
            Err(PluginError::Cancelled(format!("请求 {method} 已取消")))
        }
    };
    if let Err(err) = write_done {
        shared.pending.lock().unwrap().remove(&req_id);
        return Err(err);
    }

    // 3. 等待插件响应（复用同一 deadline）
    let timer = tokio::time::sleep_until(deadline);
    tokio::pin!(timer);

    tokio::select! {
        res = &mut reply_rx => {
            res.unwrap_or_else(|_| Err(PluginError::Process("插件未返回响应".into())))
        }
        _ = cancel.cancelled() => {
            let _ = enqueue_notification_best_effort(
                shared,
                methods::CANCEL,
                Some(serde_json::to_value(CancelNotification { id: req_id.clone() }).unwrap()),
            );
            // 给插件短暂宽限发回 -32800，随后无论是否收到均按 Cancelled 返回。
            let _ = tokio::time::timeout(CANCEL_REPLY_GRACE, &mut reply_rx).await;
            shared.pending.lock().unwrap().remove(&req_id);
            Err(PluginError::Cancelled(format!("请求 {method} 已取消")))
        }
        _ = &mut timer => {
            let _ = enqueue_notification_best_effort(
                shared,
                methods::CANCEL,
                Some(serde_json::to_value(CancelNotification { id: req_id.clone() }).unwrap()),
            );
            shared.pending.lock().unwrap().remove(&req_id);
            Err(PluginError::Timeout(format!("请求 {method} 超过 {:?} 未响应", timeout)))
        }
    }
}

/// 返回 `true` 表示收到了语法合法的 JSON-RPC 对象，`false` 表示协议违规（计入洪水强杀计数）。
async fn handle_incoming_line(
    shared: &Arc<SharedState>,
    callbacks: &Arc<dyn HostCallbacks>,
    line: &str,
) -> bool {
    let val: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            push_log(shared, format!("[协议违规] 插件输出非法 JSON：{e}"));
            return false;
        }
    };
    let Some(obj) = val.as_object() else {
        push_log(shared, "[协议违规] 插件输出非 JSON 对象".into());
        return false;
    };

    // 1. 响应消息（含 result 或 error）
    if obj.contains_key("result") || obj.contains_key("error") {
        match serde_json::from_value::<JsonRpcResponse>(val) {
            Ok(resp) => {
                if let Some(id) = resp.id().cloned() {
                    let pending = shared.pending.lock().unwrap().remove(&id);
                    if let Some(call) = pending {
                        let outcome = match resp {
                            JsonRpcResponse::Success(ok) => Ok(ok.result),
                            JsonRpcResponse::Error(err) => {
                                if err.error.code == error_code::CANCELLED {
                                    Err(PluginError::Cancelled(err.error.message))
                                } else {
                                    Err(PluginError::Rpc {
                                        code: err.error.code,
                                        message: err.error.message,
                                        retry_after_ms: err
                                            .error
                                            .data
                                            .and_then(|d| d.retry_after_ms),
                                    })
                                }
                            }
                        };
                        let _ = call.reply_tx.send(outcome);
                    }
                }
                return true;
            }
            Err(e) => {
                push_log(shared, format!("[协议违规] 插件响应格式不合法：{e}"));
                return false;
            }
        }
    }

    // 2. 插件 → 宿主请求（带 id 且带 method）
    if obj.contains_key("method") && obj.contains_key("id") {
        match serde_json::from_value::<JsonRpcRequest>(val) {
            Ok(req) => {
                let shared_bg = shared.clone();
                let cb_bg = callbacks.clone();
                tokio::spawn(async move {
                    let resp = dispatch_incoming_request(&shared_bg, &cb_bg, req).await;
                    if let Ok(resp_val) = serde_json::to_value(&resp) {
                        let _ = enqueue_frame_best_effort(&shared_bg, &resp_val);
                    }
                });
                return true;
            }
            Err(e) => {
                push_log(shared, format!("[协议违规] 插件请求格式不合法：{e}"));
                return false;
            }
        }
    }

    // 3. 插件 → 宿主通知（带 method 无 id）
    if obj.contains_key("method") {
        match serde_json::from_value::<JsonRpcNotification>(val) {
            Ok(notif) => {
                handle_incoming_notification(shared, callbacks, notif).await;
                return true;
            }
            Err(e) => {
                push_log(shared, format!("[协议违规] 插件通知格式不合法：{e}"));
                return false;
            }
        }
    }

    push_log(
        shared,
        "[协议违规] 插件发送缺少 method/result/error 的无效消息".into(),
    );
    false
}

async fn handle_incoming_notification(
    shared: &Arc<SharedState>,
    callbacks: &Arc<dyn HostCallbacks>,
    notif: JsonRpcNotification,
) {
    match notif.method.as_str() {
        methods::PROGRESS => {
            if let Some(params) = notif.params {
                if let Ok(prog) = serde_json::from_value::<ProgressNotification>(params) {
                    let map = shared.pending.lock().unwrap();
                    if let Some(call) = map.get(&prog.id) {
                        if let Some(tx) = &call.progress_tx {
                            let _ = tx.send(prog.data);
                        }
                    }
                }
            }
        }
        methods::HOST_NOTIFY => {
            if let Some(params) = notif.params {
                if let Ok(p) = serde_json::from_value::<HostNotifyParams>(params) {
                    let _ = callbacks.notify(&shared.plugin_name, p).await;
                }
            }
        }
        _ => {}
    }
}

async fn dispatch_incoming_request(
    shared: &SharedState,
    callbacks: &Arc<dyn HostCallbacks>,
    req: JsonRpcRequest,
) -> JsonRpcResponse {
    let id = req.id;
    let params = req.params.unwrap_or_else(|| json!({}));

    let outcome: std::result::Result<Value, JsonRpcError> = match req.method.as_str() {
        methods::PING => Ok(json!({})),
        methods::HOST_NOTIFY => match serde_json::from_value::<HostNotifyParams>(params) {
            Ok(p) => callbacks
                .notify(&shared.plugin_name, p)
                .await
                .map(|()| json!({})),
            Err(e) => Err(invalid_params(e)),
        },
        methods::HOST_CONFIG_GET => match serde_json::from_value::<HostConfigGetParams>(params) {
            Ok(p) => callbacks
                .config_get(&shared.plugin_name, p)
                .await
                .map(|r| serde_json::to_value(r).unwrap()),
            Err(e) => Err(invalid_params(e)),
        },
        methods::CARD_SHOW => {
            if shared.host_capabilities.card.is_none() {
                Err(method_not_found(methods::CARD_SHOW))
            } else {
                match serde_json::from_value::<CardShowParams>(params) {
                    Ok(p) => callbacks
                        .card_show(&shared.plugin_name, p)
                        .await
                        .map(|r| serde_json::to_value(r).unwrap()),
                    Err(e) => Err(invalid_params(e)),
                }
            }
        }
        methods::CARD_UPDATE => {
            if shared.host_capabilities.card.is_none() {
                Err(method_not_found(methods::CARD_UPDATE))
            } else {
                match serde_json::from_value::<CardUpdateParams>(params) {
                    Ok(p) => callbacks
                        .card_update(&shared.plugin_name, p)
                        .await
                        .map(|()| json!({})),
                    Err(e) => Err(invalid_params(e)),
                }
            }
        }
        methods::HOST_ARTIFACT_GET => {
            match serde_json::from_value::<HostArtifactGetParams>(params) {
                Ok(p) => callbacks
                    .artifact_get(&shared.plugin_name, p)
                    .await
                    .map(|r| serde_json::to_value(r).unwrap()),
                Err(e) => Err(invalid_params(e)),
            }
        }
        methods::HOST_ARTIFACT_PUT => {
            match serde_json::from_value::<HostArtifactPutParams>(params) {
                Ok(p) => callbacks
                    .artifact_put(&shared.plugin_name, p)
                    .await
                    .map(|r| serde_json::to_value(r).unwrap()),
                Err(e) => Err(invalid_params(e)),
            }
        }
        methods::HOST_TRACE_QUERY => {
            if !shared.trace_read_allowed {
                Err(JsonRpcError {
                    code: error_code::PERMISSION_DENIED,
                    message: "插件未声明 permissions.trace.read = true，无权查询轨迹".into(),
                    data: None,
                })
            } else {
                match serde_json::from_value::<HostTraceQueryParams>(params) {
                    Ok(p) => callbacks
                        .trace_query(&shared.plugin_name, p)
                        .await
                        .map(|r| serde_json::to_value(r).unwrap()),
                    Err(e) => Err(invalid_params(e)),
                }
            }
        }
        other => Err(method_not_found(other)),
    };

    match outcome {
        Ok(val) => JsonRpcResponse::success(id, val),
        Err(err) => JsonRpcResponse::error(Some(id), err),
    }
}

fn invalid_params(err: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError {
        code: error_code::INVALID_PARAMS,
        message: format!("参数不合法：{err}"),
        data: None,
    }
}

fn method_not_found(method: &str) -> JsonRpcError {
    JsonRpcError {
        code: error_code::METHOD_NOT_FOUND,
        message: format!("宿主未声明该方法：{method}"),
        data: None,
    }
}

enum LineRead {
    Eof,
    Line(Vec<u8>),
    TooLong,
}

/// 严格按字节上限读取一行（含丢弃超长行的剩余部分直到 `\n`），避免无换行超大数据导致宿主 OOM。
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<LineRead> {
    let mut buf = Vec::new();
    let mut overflow = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() && !overflow {
                return Ok(LineRead::Eof);
            }
            return Ok(if overflow {
                LineRead::TooLong
            } else {
                LineRead::Line(buf)
            });
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if !overflow {
                if buf.len() + pos > max_bytes {
                    overflow = true;
                } else {
                    buf.extend_from_slice(&available[..pos]);
                    if buf.last() == Some(&b'\r') {
                        buf.pop();
                    }
                }
            }
            reader.consume(pos + 1);
            return Ok(if overflow {
                LineRead::TooLong
            } else {
                LineRead::Line(buf)
            });
        }
        let len = available.len();
        if !overflow {
            if buf.len() + len > max_bytes {
                overflow = true;
                buf.clear();
            } else {
                buf.extend_from_slice(available);
            }
        }
        reader.consume(len);
    }
}
