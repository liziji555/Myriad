use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use sa_engine::EngineError;
use sa_orchestrator::OrchestratorError;
use sa_protocol::ApiError;

#[derive(Debug)]
pub struct AppError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl AppError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "需要访问令牌：请用 `sa serve` 打印的链接打开",
        )
    }

    /// 请求本身不合格：JSON 或查询参数解析不了。
    pub fn bad_request(err: impl std::fmt::Display) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            format!("请求格式不对：{err}"),
        )
    }

    pub fn internal(err: impl std::fmt::Display) -> Self {
        tracing::error!("内部错误：{err}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "服务内部出错，详情见服务端日志",
        )
    }
}

impl From<EngineError> for AppError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::Invalid(message) => Self::new(StatusCode::BAD_REQUEST, "invalid", message),
            EngineError::NotFound(message) => {
                Self::new(StatusCode::NOT_FOUND, "not_found", message)
            }
            EngineError::Store(e) => Self::internal(e),
        }
    }
}

impl From<OrchestratorError> for AppError {
    fn from(err: OrchestratorError) -> Self {
        match err {
            OrchestratorError::Engine(e) => Self::from(e),
            OrchestratorError::ShuttingDown => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "shutting_down",
                "服务正在关闭，这个操作没有执行",
            ),
            OrchestratorError::Conflict(message) => {
                Self::new(StatusCode::CONFLICT, "conflict", message)
            }
            OrchestratorError::Internal(message) => Self::internal(message),
        }
    }
}

impl From<sa_plugin::PluginError> for AppError {
    fn from(err: sa_plugin::PluginError) -> Self {
        use sa_plugin::PluginError;
        match err {
            PluginError::InvalidManifest(msg) => {
                Self::new(StatusCode::BAD_REQUEST, "invalid_plugin", msg)
            }
            PluginError::NotFound(msg) => Self::new(StatusCode::NOT_FOUND, "not_found", msg),
            PluginError::Conflict(msg) => Self::new(StatusCode::CONFLICT, "conflict", msg),
            PluginError::Incompatible(msg) => {
                Self::new(StatusCode::CONFLICT, "incompatible_plugin", msg)
            }
            PluginError::HandshakeTimeout(msg) | PluginError::Timeout(msg) => {
                Self::new(StatusCode::GATEWAY_TIMEOUT, "plugin_timeout", msg)
            }
            PluginError::Cancelled(msg) => Self::new(StatusCode::CONFLICT, "plugin_cancelled", msg),
            PluginError::MessageTooLarge(msg) => {
                Self::new(StatusCode::PAYLOAD_TOO_LARGE, "message_too_large", msg)
            }
            PluginError::Rpc { message, .. } => {
                Self::new(StatusCode::BAD_GATEWAY, "plugin_rpc_error", message)
            }
            PluginError::Process(msg) => {
                Self::new(StatusCode::BAD_GATEWAY, "plugin_process_error", msg)
            }
            PluginError::Io(e) => Self::internal(e),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let body = ApiError {
            code: self.code.to_string(),
            message: self.message,
        };
        (self.status, Json(body)).into_response()
    }
}
