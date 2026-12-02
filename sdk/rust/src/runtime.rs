//! JSON-RPC 2.0 stdio transport, handshake, cancellation, validation, and host callbacks.

use crate::generated::{
    error_code, methods, CardShowParams, CardShowResult, CardUpdateParams,
    ChannelReceiveNotification, ChannelSendParams, ChannelSendResult, ChannelStatusResult,
    HookEvent, HookRunParams, HookRunResult, HostArtifactGetParams, HostArtifactGetResult,
    HostArtifactPutParams, HostArtifactPutResult, HostCapabilities, HostConfigGetParams,
    HostConfigGetResult, HostInfo, HostNotifyParams, HostTraceQueryParams, HostTraceQueryResult,
    InitializeParams, InitializeResult, JsonRpcId, MemoryDeleteParams, MemoryPutParams,
    MemoryQueryParams, MemoryQueryResult, ModelCompleteParams, ModelCompleteResult,
    ModelListResult, ModelProgressData, ObserverJudgeParams, ObserverJudgeResult,
    PluginCapabilities, PluginHookCapability, PluginInfo, MAX_MESSAGE_BYTES, PROTOCOL_MAJOR,
    PROTOCOL_VERSION,
};
use crate::json::{FromJson, JsonObject, JsonValue, ToJson};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct PluginRpcError {
    pub code: i32,
    pub message: String,
    pub data: Option<JsonObject>,
}

impl PluginRpcError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_retry_after_ms(mut self, ms: u64) -> Self {
        let map = self.data.get_or_insert_with(JsonObject::new);
        map.insert("retry_after_ms".into(), ms.to_json());
        self
    }

    fn to_json_error(&self) -> JsonValue {
        let mut err = JsonObject::new();
        err.insert("code".into(), self.code.to_json());
        err.insert("message".into(), self.message.to_json());
        if let Some(ref data) = self.data {
            if !data.is_empty() {
                err.insert("data".into(), JsonValue::Object(data.clone()));
            }
        }
        JsonValue::Object(err)
    }
}

#[derive(Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

type PendingTx = mpsc::Sender<Result<JsonValue, PluginRpcError>>;
type PendingMap = Arc<Mutex<HashMap<String, PendingTx>>>;

#[derive(Clone)]
pub(crate) struct RpcPeer {
    plugin_name: String,
    stdout: Arc<Mutex<Box<dyn Write + Send>>>,
    stderr: Arc<Mutex<Box<dyn Write + Send>>>,
    seq: Arc<AtomicU64>,
    pending: PendingMap,
    cancellations: Arc<Mutex<HashMap<String, CancelToken>>>,
}

impl RpcPeer {
    pub(crate) fn new(
        plugin_name: String,
        stdout: Box<dyn Write + Send>,
        stderr: Box<dyn Write + Send>,
    ) -> Self {
        Self {
            plugin_name,
            stdout: Arc::new(Mutex::new(stdout)),
            stderr: Arc::new(Mutex::new(stderr)),
            seq: Arc::new(AtomicU64::new(0)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            cancellations: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn log(&self, message: &str) {
        if let Ok(mut err) = self.stderr.lock() {
            let _ = writeln!(err, "[{}] {message}", self.plugin_name);
            let _ = err.flush();
        }
    }

    pub(crate) fn send_frame(&self, frame: &JsonValue) -> Result<(), PluginRpcError> {
        let mut line = frame.to_json_string();
        line.push('\n');
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(PluginRpcError::new(
                error_code::MESSAGE_TOO_LARGE,
                format!("JSON-RPC message exceeds {MAX_MESSAGE_BYTES} bytes"),
            ));
        }
        let mut out = self
            .stdout
            .lock()
            .map_err(|_| PluginRpcError::new(error_code::INTERNAL_ERROR, "stdout poisoned"))?;
        out.write_all(line.as_bytes())
            .and_then(|_| out.flush())
            .map_err(|e| {
                PluginRpcError::new(error_code::INTERNAL_ERROR, format!("write failed: {e}"))
            })
    }

    pub(crate) fn send_result(&self, id: &JsonRpcId, result: JsonValue) {
        let mut frame = JsonObject::new();
        frame.insert("jsonrpc".into(), "2.0".into());
        frame.insert("id".into(), id.to_json());
        frame.insert("result".into(), result);
        if let Err(err) = self.send_frame(&JsonValue::Object(frame)) {
            self.send_error(Some(id), &err);
        }
    }

    pub(crate) fn send_error(&self, id: Option<&JsonRpcId>, err: &PluginRpcError) {
        let mut frame = JsonObject::new();
        frame.insert("jsonrpc".into(), "2.0".into());
        frame.insert(
            "id".into(),
            match id {
                Some(i) => i.to_json(),
                None => JsonValue::Null,
            },
        );
        frame.insert("error".into(), err.to_json_error());
        let mut line = JsonValue::Object(frame).to_json_string();
        line.push('\n');
        if let Ok(mut out) = self.stdout.lock() {
            let _ = out.write_all(line.as_bytes());
            let _ = out.flush();
        }
    }

    pub(crate) fn send_notification(
        &self,
        method: &str,
        params: Option<JsonValue>,
    ) -> Result<(), PluginRpcError> {
        let mut frame = JsonObject::new();
        frame.insert("jsonrpc".into(), "2.0".into());
        frame.insert("method".into(), method.into());
        if let Some(p) = params {
            frame.insert("params".into(), p);
        }
        self.send_frame(&JsonValue::Object(frame))
    }

    pub(crate) fn call_host(
        &self,
        method: &str,
        params: JsonValue,
    ) -> Result<JsonValue, PluginRpcError> {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let id_str = format!("{}-cb-{seq}", self.plugin_name);
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .map_err(|_| PluginRpcError::new(error_code::INTERNAL_ERROR, "pending lock poisoned"))?
            .insert(id_str.clone(), tx);

        let mut frame = JsonObject::new();
        frame.insert("jsonrpc".into(), "2.0".into());
        frame.insert("id".into(), id_str.clone().into());
        frame.insert("method".into(), method.into());
        frame.insert("params".into(), params);

        if let Err(err) = self.send_frame(&JsonValue::Object(frame)) {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&id_str);
            }
            return Err(err);
        }

        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(res) => res,
            Err(_) => {
                if let Ok(mut pending) = self.pending.lock() {
                    pending.remove(&id_str);
                }
                Err(PluginRpcError::new(
                    error_code::TIMEOUT,
                    format!("host call {method} timed out"),
                ))
            }
        }
    }

    pub(crate) fn handle_incoming_response(&self, obj: &JsonObject) {
        let Some(id_val) = obj.get("id") else {
            return;
        };
        let key = match id_val {
            JsonValue::String(s) => s.clone(),
            JsonValue::Number(n) => n.as_i64().map(|v| v.to_string()).unwrap_or_default(),
            _ => return,
        };
        let tx = self
            .pending
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&key));
        let Some(tx) = tx else {
            return;
        };
        if let Some(err_val) = obj.get("error") {
            let err_obj = err_val.as_object();
            let code = err_obj
                .and_then(|o| o.get("code"))
                .and_then(JsonValue::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(error_code::INTERNAL_ERROR);
            let message = err_obj
                .and_then(|o| o.get("message"))
                .and_then(JsonValue::as_str)
                .unwrap_or("host error")
                .to_string();
            let data = err_obj
                .and_then(|o| o.get("data"))
                .and_then(JsonValue::as_object)
                .cloned();
            let _ = tx.send(Err(PluginRpcError {
                code,
                message,
                data,
            }));
        } else {
            let res = obj.get("result").cloned().unwrap_or(JsonValue::Null);
            let _ = tx.send(Ok(res));
        }
    }

    fn register_cancel(&self, id: &JsonRpcId) -> CancelToken {
        let token = CancelToken::default();
        if let Ok(mut map) = self.cancellations.lock() {
            map.insert(rpc_id_key(id), token.clone());
        }
        token
    }

    fn unregister_cancel(&self, id: &JsonRpcId) {
        if let Ok(mut map) = self.cancellations.lock() {
            map.remove(&rpc_id_key(id));
        }
    }

    fn trigger_cancel(&self, id: &JsonRpcId) {
        if let Ok(map) = self.cancellations.lock() {
            if let Some(tok) = map.get(&rpc_id_key(id)) {
                tok.cancel();
            }
        }
    }

    fn reject_all_pending(&self, reason: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err(PluginRpcError::new(
                    error_code::SHUTTING_DOWN,
                    reason.to_string(),
                )));
            }
        }
    }
}

fn rpc_id_key(id: &JsonRpcId) -> String {
    match id {
        JsonRpcId::Number(n) => n.to_string(),
        JsonRpcId::String(s) => s.clone(),
    }
}

fn parse_major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse::<u32>().ok()
}

#[derive(Clone)]
pub struct HostClient {
    peer: RpcPeer,
}

impl HostClient {
    pub fn notify(&self, params: &HostNotifyParams) -> Result<(), PluginRpcError> {
        let _ = self
            .peer
            .call_host(methods::HOST_NOTIFY, params.to_json())?;
        Ok(())
    }

    pub fn get_config(&self, key: Option<&str>) -> Result<HostConfigGetResult, PluginRpcError> {
        let params = HostConfigGetParams {
            key: key.map(ToString::to_string),
        };
        let raw = self
            .peer
            .call_host(methods::HOST_CONFIG_GET, params.to_json())?;
        HostConfigGetResult::from_json(&raw)
            .map_err(|e| PluginRpcError::new(error_code::INTERNAL_ERROR, e))
    }

    pub fn show_card(&self, params: &CardShowParams) -> Result<CardShowResult, PluginRpcError> {
        let raw = self.peer.call_host(methods::CARD_SHOW, params.to_json())?;
        CardShowResult::from_json(&raw)
            .map_err(|e| PluginRpcError::new(error_code::INTERNAL_ERROR, e))
    }

    pub fn update_card(&self, params: &CardUpdateParams) -> Result<(), PluginRpcError> {
        let _ = self
            .peer
            .call_host(methods::CARD_UPDATE, params.to_json())?;
        Ok(())
    }

    pub fn artifact_get(
        &self,
        params: &HostArtifactGetParams,
    ) -> Result<HostArtifactGetResult, PluginRpcError> {
        let raw = self
            .peer
            .call_host(methods::HOST_ARTIFACT_GET, params.to_json())?;
        HostArtifactGetResult::from_json(&raw)
            .map_err(|e| PluginRpcError::new(error_code::INTERNAL_ERROR, e))
    }

    pub fn artifact_put(
        &self,
        params: &HostArtifactPutParams,
    ) -> Result<HostArtifactPutResult, PluginRpcError> {
        let raw = self
            .peer
            .call_host(methods::HOST_ARTIFACT_PUT, params.to_json())?;
        HostArtifactPutResult::from_json(&raw)
            .map_err(|e| PluginRpcError::new(error_code::INTERNAL_ERROR, e))
    }

    pub fn trace_query(
        &self,
        params: &HostTraceQueryParams,
    ) -> Result<HostTraceQueryResult, PluginRpcError> {
        let raw = self
            .peer
            .call_host(methods::HOST_TRACE_QUERY, params.to_json())?;
        HostTraceQueryResult::from_json(&raw)
            .map_err(|e| PluginRpcError::new(error_code::INTERNAL_ERROR, e))
    }

    pub fn receive_channel(
        &self,
        params: &ChannelReceiveNotification,
    ) -> Result<(), PluginRpcError> {
        self.peer
            .send_notification(methods::CHANNEL_RECEIVE, Some(params.to_json()))
    }
}

#[derive(Clone)]
pub struct PluginContext {
    pub plugin: PluginInfo,
    pub host_info: HostInfo,
    pub host_capabilities: HostCapabilities,
    pub config: BTreeMap<String, JsonValue>,
    pub data_dir: String,
    pub locale: String,
    pub cancel_token: CancelToken,
    pub host: HostClient,
    peer: RpcPeer,
    request_id: JsonRpcId,
}

impl PluginContext {
    pub fn log(&self, message: &str) {
        self.peer.log(message);
    }

    pub fn progress_model(&self, data: &ModelProgressData) -> Result<(), PluginRpcError> {
        let mut params = JsonObject::new();
        params.insert("id".into(), self.request_id.to_json());
        params.insert("data".into(), data.to_json());
        self.peer
            .send_notification(methods::PROGRESS, Some(JsonValue::Object(params)))
    }
}

fn validate_hook_result(res: &HookRunResult) -> Result<(), PluginRpcError> {
    if res.decision == crate::generated::HookDecision::Block
        && res.message.as_deref().is_none_or(|m| m.trim().is_empty())
    {
        return Err(PluginRpcError::new(
            error_code::INTERNAL_ERROR,
            "HookRunResult with decision 'block' requires a non-empty 'message'",
        ));
    }
    Ok(())
}

fn validate_observer_result(res: &ObserverJudgeResult) -> Result<(), PluginRpcError> {
    if let Some(score) = res.score {
        if !(0.0..=1.0).contains(&score) {
            return Err(PluginRpcError::new(
                error_code::INTERNAL_ERROR,
                "ObserverJudgeResult.score must be in [0.0, 1.0]",
            ));
        }
    }
    Ok(())
}

fn validate_memory_query_params(params: &MemoryQueryParams) -> Result<(), PluginRpcError> {
    if params.k < 1 {
        return Err(PluginRpcError::new(
            error_code::INVALID_PARAMS,
            "MemoryQueryParams.k must be >= 1",
        ));
    }
    Ok(())
}

#[derive(Default)]
struct ShutdownCoord {
    active_workers: usize,
    pending_shutdown: Option<JsonRpcId>,
}

type RouteFn =
    Arc<dyn Fn(JsonValue, &PluginContext) -> Result<JsonValue, PluginRpcError> + Send + Sync>;

pub struct PluginServer {
    name: String,
    version: String,
    capabilities: PluginCapabilities,
    routes: HashMap<String, RouteFn>,
}

impl PluginServer {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            capabilities: PluginCapabilities {
                channel: None,
                hook: None,
                memory: None,
                model: None,
                observer: None,
            },
            routes: HashMap::new(),
        }
    }

    pub fn on_hook<F>(mut self, events: Vec<HookEvent>, handler: F) -> Self
    where
        F: Fn(HookRunParams, &PluginContext) -> Result<HookRunResult, PluginRpcError>
            + Send
            + Sync
            + 'static,
    {
        self.capabilities.hook = Some(PluginHookCapability { events });
        self.routes.insert(
            methods::HOOK_RUN.into(),
            Arc::new(move |raw, ctx| {
                let params = HookRunParams::from_json(&raw)
                    .map_err(|e| PluginRpcError::new(error_code::INVALID_PARAMS, e))?;
                let res = handler(params, ctx)?;
                validate_hook_result(&res)?;
                Ok(res.to_json())
            }),
        );
        self
    }

    pub fn on_observer<F>(mut self, handler: F) -> Self
    where
        F: Fn(ObserverJudgeParams, &PluginContext) -> Result<ObserverJudgeResult, PluginRpcError>
            + Send
            + Sync
            + 'static,
    {
        self.capabilities.observer = Some(BTreeMap::new());
        self.routes.insert(
            methods::OBSERVER_JUDGE.into(),
            Arc::new(move |raw, ctx| {
                let params = ObserverJudgeParams::from_json(&raw)
                    .map_err(|e| PluginRpcError::new(error_code::INVALID_PARAMS, e))?;
                let res = handler(params, ctx)?;
                validate_observer_result(&res)?;
                Ok(res.to_json())
            }),
        );
        self
    }

    pub fn on_channel<FSend, FStatus>(mut self, send: FSend, status: FStatus) -> Self
    where
        FSend: Fn(ChannelSendParams, &PluginContext) -> Result<ChannelSendResult, PluginRpcError>
            + Send
            + Sync
            + 'static,
        FStatus: Fn(&PluginContext) -> Result<ChannelStatusResult, PluginRpcError>
            + Send
            + Sync
            + 'static,
    {
        self.capabilities.channel = Some(BTreeMap::new());
        self.routes.insert(
            methods::CHANNEL_SEND.into(),
            Arc::new(move |raw, ctx| {
                let params = ChannelSendParams::from_json(&raw)
                    .map_err(|e| PluginRpcError::new(error_code::INVALID_PARAMS, e))?;
                Ok(send(params, ctx)?.to_json())
            }),
        );
        self.routes.insert(
            methods::CHANNEL_STATUS.into(),
            Arc::new(move |_raw, ctx| Ok(status(ctx)?.to_json())),
        );
        self
    }

    pub fn on_model<FList, FComplete>(mut self, list: FList, complete: FComplete) -> Self
    where
        FList:
            Fn(&PluginContext) -> Result<ModelListResult, PluginRpcError> + Send + Sync + 'static,
        FComplete: Fn(ModelCompleteParams, &PluginContext) -> Result<ModelCompleteResult, PluginRpcError>
            + Send
            + Sync
            + 'static,
    {
        self.capabilities.model = Some(BTreeMap::new());
        self.routes.insert(
            methods::MODEL_LIST.into(),
            Arc::new(move |_raw, ctx| Ok(list(ctx)?.to_json())),
        );
        self.routes.insert(
            methods::MODEL_COMPLETE.into(),
            Arc::new(move |raw, ctx| {
                let params = ModelCompleteParams::from_json(&raw)
                    .map_err(|e| PluginRpcError::new(error_code::INVALID_PARAMS, e))?;
                Ok(complete(params, ctx)?.to_json())
            }),
        );
        self
    }

    pub fn on_memory<FPut, FQuery, FDelete>(
        mut self,
        put: FPut,
        query: FQuery,
        delete: FDelete,
    ) -> Self
    where
        FPut: Fn(MemoryPutParams, &PluginContext) -> Result<(), PluginRpcError>
            + Send
            + Sync
            + 'static,
        FQuery: Fn(MemoryQueryParams, &PluginContext) -> Result<MemoryQueryResult, PluginRpcError>
            + Send
            + Sync
            + 'static,
        FDelete: Fn(MemoryDeleteParams, &PluginContext) -> Result<(), PluginRpcError>
            + Send
            + Sync
            + 'static,
    {
        self.capabilities.memory = Some(BTreeMap::new());
        self.routes.insert(
            methods::MEMORY_PUT.into(),
            Arc::new(move |raw, ctx| {
                let params = MemoryPutParams::from_json(&raw)
                    .map_err(|e| PluginRpcError::new(error_code::INVALID_PARAMS, e))?;
                put(params, ctx)?;
                Ok(JsonValue::object())
            }),
        );
        self.routes.insert(
            methods::MEMORY_QUERY.into(),
            Arc::new(move |raw, ctx| {
                let params = MemoryQueryParams::from_json(&raw)
                    .map_err(|e| PluginRpcError::new(error_code::INVALID_PARAMS, e))?;
                validate_memory_query_params(&params)?;
                Ok(query(params, ctx)?.to_json())
            }),
        );
        self.routes.insert(
            methods::MEMORY_DELETE.into(),
            Arc::new(move |raw, ctx| {
                let params = MemoryDeleteParams::from_json(&raw)
                    .map_err(|e| PluginRpcError::new(error_code::INVALID_PARAMS, e))?;
                delete(params, ctx)?;
                Ok(JsonValue::object())
            }),
        );
        self
    }

    pub fn serve(self) -> io::Result<()> {
        let stdin = io::stdin();
        let reader = stdin.lock();
        self.serve_io(reader, Box::new(io::stdout()), Box::new(io::stderr()))
    }

    pub fn serve_io<R: BufRead>(
        self,
        mut reader: R,
        stdout: Box<dyn Write + Send>,
        stderr: Box<dyn Write + Send>,
    ) -> io::Result<()> {
        let peer = RpcPeer::new(self.name.clone(), stdout, stderr);
        let host_client = HostClient { peer: peer.clone() };

        let mut initialized = false;
        let mut shutting_down = false;
        let mut init_state: Option<InitializeParams> = None;
        let routes = Arc::new(self.routes);
        let mut workers: HashMap<u64, std::thread::JoinHandle<()>> = HashMap::new();
        let mut next_worker_id: u64 = 0;
        let (done_tx, done_rx) = mpsc::channel::<u64>();
        let shutdown_coord = Arc::new(Mutex::new(ShutdownCoord::default()));
        let mut line = String::new();

        loop {
            while let Ok(done_id) = done_rx.try_recv() {
                if let Some(handle) = workers.remove(&done_id) {
                    let _ = handle.join();
                }
            }
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            if line.len() > MAX_MESSAGE_BYTES {
                peer.log(&format!(
                    "incoming JSON-RPC line exceeds {MAX_MESSAGE_BYTES} bytes, dropping"
                ));
                continue;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parsed = match JsonValue::parse(trimmed) {
                Ok(v) => v,
                Err(_) => {
                    peer.send_error(
                        None,
                        &PluginRpcError::new(error_code::PARSE_ERROR, "parse error"),
                    );
                    continue;
                }
            };
            let Some(obj) = parsed.as_object() else {
                continue;
            };
            if obj.get("jsonrpc").and_then(JsonValue::as_str) != Some("2.0") {
                continue;
            }

            if obj.contains_key("id")
                && !obj.contains_key("method")
                && (obj.contains_key("result") || obj.contains_key("error"))
            {
                peer.handle_incoming_response(obj);
                continue;
            }

            let Some(method) = obj.get("method").and_then(JsonValue::as_str) else {
                continue;
            };

            let Some(raw_id) = obj.get("id") else {
                if method == methods::INITIALIZED {
                    initialized = true;
                } else if method == methods::CANCEL {
                    if let Some(id_val) = obj
                        .get("params")
                        .and_then(JsonValue::as_object)
                        .and_then(|p| p.get("id"))
                    {
                        if let Ok(target) = JsonRpcId::from_json(id_val) {
                            peer.trigger_cancel(&target);
                        }
                    }
                } else if method == methods::EXIT {
                    peer.reject_all_pending("plugin exiting");
                    break;
                }
                continue;
            };

            let Ok(req_id) = JsonRpcId::from_json(raw_id) else {
                peer.send_error(
                    None,
                    &PluginRpcError::new(error_code::INVALID_REQUEST, "invalid request id"),
                );
                continue;
            };

            let params = obj.get("params").cloned().unwrap_or_else(JsonValue::object);

            if method == methods::PING {
                peer.send_result(&req_id, JsonValue::object());
                continue;
            }

            if method == methods::INITIALIZE {
                match InitializeParams::from_json(&params) {
                    Ok(p) => {
                        if parse_major(&p.protocol) != Some(PROTOCOL_MAJOR) {
                            peer.send_error(
                                Some(&req_id),
                                &PluginRpcError::new(
                                    error_code::UNSUPPORTED_PROTOCOL_OR_CAPABILITY,
                                    format!("unsupported protocol version: {}", p.protocol),
                                ),
                            );
                            continue;
                        }
                        init_state = Some(p);
                        let res = InitializeResult {
                            capabilities: Some(self.capabilities.clone()),
                            plugin: PluginInfo {
                                name: self.name.clone(),
                                version: self.version.clone(),
                            },
                            protocol: PROTOCOL_VERSION.into(),
                        };
                        peer.send_result(&req_id, res.to_json());
                    }
                    Err(e) => {
                        peer.send_error(
                            Some(&req_id),
                            &PluginRpcError::new(error_code::INVALID_PARAMS, e),
                        );
                    }
                }
                continue;
            }

            if method == methods::SHUTDOWN {
                shutting_down = true;
                let immediate = {
                    let mut coord = shutdown_coord.lock().unwrap();
                    if coord.active_workers == 0 {
                        true
                    } else {
                        coord.pending_shutdown = Some(req_id.clone());
                        false
                    }
                };
                if immediate {
                    peer.send_result(&req_id, JsonValue::Null);
                }
                continue;
            }

            if shutting_down {
                peer.send_error(
                    Some(&req_id),
                    &PluginRpcError::new(error_code::SHUTTING_DOWN, "plugin is shutting down"),
                );
                continue;
            }
            if !initialized {
                peer.send_error(
                    Some(&req_id),
                    &PluginRpcError::new(error_code::INVALID_REQUEST, "plugin not initialized yet"),
                );
                continue;
            }

            let Some(handler) = routes.get(method).cloned() else {
                peer.send_error(
                    Some(&req_id),
                    &PluginRpcError::new(
                        error_code::METHOD_NOT_FOUND,
                        format!("method not found: {method}"),
                    ),
                );
                continue;
            };

            let state = init_state.as_ref().expect("initialized implies init_state");
            let token = peer.register_cancel(&req_id);
            let ctx = PluginContext {
                plugin: PluginInfo {
                    name: self.name.clone(),
                    version: self.version.clone(),
                },
                host_info: state.host.clone(),
                host_capabilities: state.capabilities.clone().unwrap_or(HostCapabilities {
                    card: None,
                    host_artifact: None,
                    host_notify: None,
                    host_trace: None,
                }),
                config: state.config.clone(),
                data_dir: state.data_dir.clone(),
                locale: state.locale.clone().unwrap_or_else(|| "zh-CN".into()),
                cancel_token: token.clone(),
                host: host_client.clone(),
                peer: peer.clone(),
                request_id: req_id.clone(),
            };
            next_worker_id += 1;
            let worker_id = next_worker_id;
            {
                shutdown_coord.lock().unwrap().active_workers += 1;
            }
            let peer_clone = peer.clone();
            let done_tx_clone = done_tx.clone();
            let coord_clone = shutdown_coord.clone();
            let handle = std::thread::spawn(move || {
                if token.is_cancelled() {
                    peer_clone.send_error(
                        Some(&req_id),
                        &PluginRpcError::new(error_code::CANCELLED, "request cancelled"),
                    );
                } else {
                    match handler(params, &ctx) {
                        Ok(_) if token.is_cancelled() => peer_clone.send_error(
                            Some(&req_id),
                            &PluginRpcError::new(error_code::CANCELLED, "request cancelled"),
                        ),
                        Err(_) if token.is_cancelled() => peer_clone.send_error(
                            Some(&req_id),
                            &PluginRpcError::new(error_code::CANCELLED, "request cancelled"),
                        ),
                        Ok(val) => peer_clone.send_result(&req_id, val),
                        Err(err) => peer_clone.send_error(Some(&req_id), &err),
                    }
                }
                peer_clone.unregister_cancel(&req_id);
                let pending_shutdown_id = {
                    let mut coord = coord_clone.lock().unwrap();
                    coord.active_workers = coord.active_workers.saturating_sub(1);
                    if coord.active_workers == 0 {
                        coord.pending_shutdown.take()
                    } else {
                        None
                    }
                };
                if let Some(sid) = pending_shutdown_id {
                    peer_clone.send_result(&sid, JsonValue::Null);
                }
                let _ = done_tx_clone.send(worker_id);
            });
            workers.insert(worker_id, handle);
        }

        peer.reject_all_pending("stdin closed");
        for (_, w) in workers {
            let _ = w.join();
        }
        Ok(())
    }
}
