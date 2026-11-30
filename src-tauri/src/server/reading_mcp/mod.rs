use super::auth::Principal;
use super::error::{ApiError, ApiResult};
use super::reading;
use super::AppState;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use base64::Engine;
use parking_lot::{Mutex, RwLock};
use rand::RngCore;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ContentBlock, Implementation, InitializeRequestParams,
    InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerInfo,
    Tool,
};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

mod tools;

pub(super) const LEASE_TTL_SECONDS: f64 = 30.0;
const ACTION_TIMEOUT: Duration = Duration::from_secs(3);
const EVENT_CHANNEL_CAPACITY: usize = 256;

#[derive(Clone, Debug, Deserialize)]
pub(super) struct LeaseRequest {
    #[serde(default, alias = "leaseId")]
    pub lease_id: Option<String>,
    #[serde(alias = "workspaceId")]
    pub workspace_id: String,
    #[serde(alias = "materialId")]
    pub material_id: String,
    #[serde(alias = "materialRevision")]
    pub material_revision: u64,
    pub locator: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReadingLease {
    pub lease_id: String,
    pub state_scope: String,
    pub user_id: String,
    pub workspace_id: String,
    pub material_id: String,
    pub material_revision: u64,
    pub locator: u64,
    pub issued_at: f64,
    pub updated_at: f64,
    pub expires_at: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReadingMcpStatus {
    pub online: bool,
    pub url: Option<String>,
    pub bridge_path: String,
    pub active_sessions: usize,
    pub event_subscribers: usize,
    pub lease: Option<ReadingLease>,
    pub lease_remaining_seconds: f64,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug)]
struct ReadingMcpRuntimeInfo {
    url: String,
}

#[derive(Serialize)]
struct ReadingMcpDiscovery<'a> {
    pid: u32,
    port: u16,
    url: &'a str,
    token_file: String,
    started_at: f64,
    version: &'static str,
}

struct PendingAction {
    lease_id: String,
    state_scope: String,
    user_id: String,
    sender: oneshot::Sender<bool>,
}

struct RegistryInner {
    runtime: Option<ReadingMcpRuntimeInfo>,
    lease: Option<ReadingLease>,
    pending_actions: HashMap<String, PendingAction>,
}

pub(crate) struct ReadingMcpRegistry {
    inner: Mutex<RegistryInner>,
    events: broadcast::Sender<Value>,
    subscribers: AtomicUsize,
    sessions: AtomicUsize,
    last_error: RwLock<Option<String>>,
}

impl Default for ReadingMcpRegistry {
    fn default() -> Self {
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            inner: Mutex::new(RegistryInner {
                runtime: None,
                lease: None,
                pending_actions: HashMap::new(),
            }),
            events,
            subscribers: AtomicUsize::new(0),
            sessions: AtomicUsize::new(0),
            last_error: RwLock::new(None),
        }
    }
}

impl ReadingMcpRegistry {
    fn set_runtime(&self, runtime: ReadingMcpRuntimeInfo) {
        self.inner.lock().runtime = Some(runtime);
    }

    pub(super) fn clear_runtime(&self) {
        let mut inner = self.inner.lock();
        inner.runtime = None;
        inner.lease = None;
        inner.pending_actions.clear();
    }

    pub(super) fn clear_lease(&self) {
        let mut inner = self.inner.lock();
        inner.lease = None;
        inner.pending_actions.clear();
    }

    pub(super) fn invalidate_user(&self, user_id: &str) -> bool {
        let mut inner = self.inner.lock();
        if !inner
            .lease
            .as_ref()
            .is_some_and(|lease| lease.user_id == user_id)
        {
            return false;
        }
        inner.lease = None;
        inner.pending_actions.clear();
        true
    }

    fn runtime(&self) -> Option<ReadingMcpRuntimeInfo> {
        self.inner.lock().runtime.clone()
    }

    fn set_last_error(&self, error: impl Into<String>) {
        *self.last_error.write() = Some(error.into());
    }

    fn clear_last_error(&self) {
        *self.last_error.write() = None;
    }

    pub(super) fn register_lease(
        &self,
        state_scope: String,
        user_id: String,
        body: LeaseRequest,
    ) -> Result<ReadingLease, String> {
        let now = crate::storage::now();
        let lease = ReadingLease {
            lease_id: format!("lease_{}", Uuid::new_v4().simple()),
            state_scope,
            user_id,
            workspace_id: body.workspace_id,
            material_id: body.material_id,
            material_revision: body.material_revision,
            locator: body.locator.max(1),
            issued_at: now,
            updated_at: now,
            expires_at: now + LEASE_TTL_SECONDS,
        };
        let mut inner = self.inner.lock();
        inner.lease = Some(lease.clone());
        inner.pending_actions.clear();
        self.clear_last_error();
        Ok(lease)
    }

    fn current_lease(&self) -> Option<ReadingLease> {
        let now = crate::storage::now();
        let mut inner = self.inner.lock();
        if inner
            .lease
            .as_ref()
            .is_some_and(|lease| lease.expires_at <= now)
        {
            inner.lease = None;
            inner.pending_actions.clear();
            return None;
        }
        inner.lease.clone()
    }

    pub(super) fn heartbeat(
        &self,
        lease_id: &str,
        state_scope: &str,
        user_id: &str,
        body: LeaseRequest,
    ) -> Result<ReadingLease, String> {
        let now = crate::storage::now();
        let mut inner = self.inner.lock();
        let Some(lease) = inner.lease.as_mut() else {
            return Err("reading_context_inactive".into());
        };
        if lease.expires_at <= now {
            inner.lease = None;
            inner.pending_actions.clear();
            return Err("reading_context_inactive".into());
        }
        if lease.lease_id != lease_id {
            return Err(
                if lease.state_scope == state_scope && lease.user_id == user_id {
                    "reading_context_replaced"
                } else {
                    "reading_context_inactive"
                }
                .into(),
            );
        }
        if lease.state_scope != state_scope || lease.user_id != user_id {
            return Err("reading_context_inactive".into());
        }
        lease.workspace_id = body.workspace_id;
        lease.material_id = body.material_id;
        lease.material_revision = body.material_revision;
        lease.locator = body.locator.max(1);
        lease.updated_at = now;
        lease.expires_at = now + LEASE_TTL_SECONDS;
        let updated = lease.clone();
        drop(inner);
        self.clear_last_error();
        Ok(updated)
    }

    pub(super) fn remove_lease(
        &self,
        lease_id: &str,
        state_scope: &str,
        user_id: &str,
    ) -> Result<bool, String> {
        let mut inner = self.inner.lock();
        let matches = inner.lease.as_ref().is_some_and(|lease| {
            lease.lease_id == lease_id
                && lease.state_scope == state_scope
                && lease.user_id == user_id
        });
        if !matches {
            return Ok(false);
        }
        inner.lease = None;
        inner.pending_actions.clear();
        Ok(true)
    }

    pub(super) fn update_current_material(
        &self,
        material_id: &str,
        material_revision: u64,
        locator: Option<u64>,
    ) {
        let mut inner = self.inner.lock();
        if let Some(lease) = inner.lease.as_mut().filter(|lease| {
            lease.material_id == material_id && lease.expires_at > crate::storage::now()
        }) {
            lease.material_revision = material_revision;
            if let Some(locator) = locator {
                lease.locator = locator.max(1);
            }
            lease.updated_at = crate::storage::now();
            lease.expires_at = lease.updated_at + LEASE_TTL_SECONDS;
        }
    }

    fn update_active_lease(
        &self,
        lease_id: &str,
        material_id: &str,
        material_revision: u64,
        locator: u64,
    ) -> Result<ReadingLease, String> {
        let now = crate::storage::now();
        let mut inner = self.inner.lock();
        let lease = inner
            .lease
            .as_mut()
            .filter(|lease| lease.lease_id == lease_id && lease.expires_at > now)
            .ok_or_else(|| "reading_context_inactive".to_string())?;
        lease.material_id = material_id.to_string();
        lease.material_revision = material_revision;
        lease.locator = locator.max(1);
        lease.updated_at = now;
        lease.expires_at = now + LEASE_TTL_SECONDS;
        Ok(lease.clone())
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    pub(super) fn broadcast(&self, event: Value) {
        let _ = self.events.send(event);
    }

    pub(super) fn broadcast_ocr_changed(
        &self,
        lease_id: &str,
        state_scope: &str,
        user_id: &str,
        workspace_id: &str,
        material_id: &str,
        material_revision: u64,
    ) {
        self.broadcast(json!({
            "type": "ocr_corrections_changed",
            "lease_id": lease_id,
            "state_scope": state_scope,
            "user_id": user_id,
            "workspace_id": workspace_id,
            "material_id": material_id,
            "material_revision": material_revision,
            "created_at": crate::storage::now()
        }));
        self.update_current_material(material_id, material_revision, None);
    }

    async fn dispatch_action(
        &self,
        lease: &ReadingLease,
        mut payload: Value,
    ) -> Result<Value, String> {
        if !self.current_lease().is_some_and(|current| {
            current.lease_id == lease.lease_id
                && current.state_scope == lease.state_scope
                && current.user_id == lease.user_id
        }) {
            return Err("reading_context_inactive".into());
        }
        if self.subscribers.load(Ordering::SeqCst) == 0 {
            return Err("reader_ui_unavailable".into());
        }
        let event_id = format!("rma_{}", Uuid::new_v4().simple());
        let (sender, receiver) = oneshot::channel();
        {
            let mut inner = self.inner.lock();
            inner.pending_actions.insert(
                event_id.clone(),
                PendingAction {
                    lease_id: lease.lease_id.clone(),
                    state_scope: lease.state_scope.clone(),
                    user_id: lease.user_id.clone(),
                    sender,
                },
            );
        }
        let object = payload.as_object_mut().ok_or_else(|| {
            self.inner.lock().pending_actions.remove(&event_id);
            "reader_action_timeout".to_string()
        })?;
        object.insert("type".into(), json!("reader_action"));
        object.insert("event_id".into(), json!(event_id));
        object.insert("lease_id".into(), json!(lease.lease_id));
        object.insert("state_scope".into(), json!(lease.state_scope));
        object.insert("user_id".into(), json!(lease.user_id));
        object.insert("workspace_id".into(), json!(lease.workspace_id));
        object.insert("created_at".into(), json!(crate::storage::now()));
        self.broadcast(payload.clone());
        match tokio::time::timeout(ACTION_TIMEOUT, receiver).await {
            Ok(Ok(true)) => Ok(json!({
                "event_id": event_id,
                "acknowledged": true,
                "action": payload.get("action").cloned().unwrap_or(Value::Null)
            })),
            Ok(Ok(false)) => {
                self.inner.lock().pending_actions.remove(&event_id);
                Err("reader_action_timeout".into())
            }
            Ok(Err(_)) => {
                self.inner.lock().pending_actions.remove(&event_id);
                Err("reader_ui_unavailable".into())
            }
            Err(_) => {
                self.inner.lock().pending_actions.remove(&event_id);
                Err("reader_action_timeout".into())
            }
        }
    }

    fn acknowledge(&self, event_id: &str, state_scope: &str, user_id: &str, success: bool) -> bool {
        let pending = {
            let mut inner = self.inner.lock();
            let now = crate::storage::now();
            if inner
                .lease
                .as_ref()
                .is_some_and(|lease| lease.expires_at <= now)
            {
                inner.lease = None;
                inner.pending_actions.clear();
                return false;
            }
            let active_lease_id = inner.lease.as_ref().map(|lease| lease.lease_id.as_str());
            let matches = inner.pending_actions.get(event_id).is_some_and(|pending| {
                pending.state_scope == state_scope
                    && pending.user_id == user_id
                    && active_lease_id == Some(pending.lease_id.as_str())
            });
            if matches {
                inner.pending_actions.remove(event_id)
            } else {
                None
            }
        };
        pending.is_some_and(|pending| pending.sender.send(success).is_ok())
    }
}

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/reading/mcp/lease",
            post(register_lease)
                .patch(heartbeat_lease)
                .delete(remove_lease),
        )
        .route("/reading/mcp/status", get(status))
        .route("/reading/mcp/events", get(events))
        .route(
            "/reading/mcp/actions/{event_id}/ack",
            post(acknowledge_action),
        )
}

fn principal_scope(principal: &Principal) -> (String, String) {
    if principal.is_admin() {
        ("central_admin".into(), principal.user_id.clone())
    } else {
        ("user".into(), principal.user_id.clone())
    }
}

fn request_state(root: &AppState, principal: &Principal) -> ApiResult<AppState> {
    if principal.is_admin() {
        Ok(root.clone())
    } else {
        root.user_state(&principal.user_id)
            .map_err(ApiError::internal)
    }
}

fn validate_lease_target(
    state: &AppState,
    workspace_id: &str,
    material_id: &str,
    material_revision: u64,
    locator: u64,
) -> ApiResult<()> {
    let workspace = reading::workspace_record(state, workspace_id)?;
    let belongs = workspace
        .get("tabs")
        .and_then(Value::as_array)
        .is_some_and(|tabs| {
            tabs.iter()
                .any(|tab| tab.get("material_id").and_then(Value::as_str) == Some(material_id))
        });
    if !belongs {
        return Err(ApiError::forbidden("阅读材料不属于当前资料集。"));
    }
    let material = reading::material_record(state, material_id)?;
    if material
        .get("revision")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        != material_revision
    {
        return Err(ApiError::conflict(
            "阅读材料版本已变化，请刷新阅读器后重试。",
        ));
    }
    let unit_count = material
        .get("unit_count")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    if locator == 0 || locator > unit_count {
        return Err(ApiError::bad_request("阅读定位号超出当前材料范围。"));
    }
    Ok(())
}

async fn register_lease(
    State(root): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(body): Json<LeaseRequest>,
) -> ApiResult<Json<Value>> {
    let state = request_state(&root, &principal)?;
    validate_lease_target(
        &state,
        &body.workspace_id,
        &body.material_id,
        body.material_revision,
        body.locator,
    )?;
    let (scope, user_id) = principal_scope(&principal);
    let lease = root
        .reading_mcp
        .register_lease(scope, user_id, body)
        .map_err(ApiError::conflict)?;
    Ok(Json(json!({"lease": lease})))
}

async fn heartbeat_lease(
    State(root): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(body): Json<LeaseRequest>,
) -> ApiResult<Json<Value>> {
    let lease_id = body
        .lease_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("心跳必须提供 lease_id。"))?
        .to_string();
    let state = request_state(&root, &principal)?;
    validate_lease_target(
        &state,
        &body.workspace_id,
        &body.material_id,
        body.material_revision,
        body.locator,
    )?;
    let (scope, user_id) = principal_scope(&principal);
    let lease = root
        .reading_mcp
        .heartbeat(&lease_id, &scope, &user_id, body)
        .map_err(|code| lease_api_error(&code))?;
    Ok(Json(json!({"lease": lease})))
}

#[derive(Deserialize)]
struct LeaseQuery {
    lease_id: String,
}

async fn remove_lease(
    State(root): State<AppState>,
    Extension(principal): Extension<Principal>,
    Query(query): Query<LeaseQuery>,
) -> ApiResult<Json<Value>> {
    let (scope, user_id) = principal_scope(&principal);
    let removed = root
        .reading_mcp
        .remove_lease(&query.lease_id, &scope, &user_id)
        .map_err(ApiError::conflict)?;
    Ok(Json(json!({"removed": removed})))
}

async fn status(
    State(root): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<Json<ReadingMcpStatus>> {
    let (scope, user_id) = principal_scope(&principal);
    let lease = root
        .reading_mcp
        .current_lease()
        .filter(|lease| lease.state_scope == scope && lease.user_id == user_id);
    let runtime = root.reading_mcp.runtime();
    let remaining = lease
        .as_ref()
        .map(|lease| (lease.expires_at - crate::storage::now()).max(0.0))
        .unwrap_or(0.0);
    Ok(Json(ReadingMcpStatus {
        online: runtime.is_some(),
        url: runtime.map(|runtime| runtime.url),
        bridge_path: root
            .paths
            .root
            .join(if cfg!(windows) {
                "DeepTutorMCP.exe"
            } else {
                "DeepTutorMCP"
            })
            .to_string_lossy()
            .into_owned(),
        active_sessions: root.reading_mcp.sessions.load(Ordering::SeqCst),
        event_subscribers: root.reading_mcp.subscribers.load(Ordering::SeqCst),
        lease,
        lease_remaining_seconds: remaining,
        last_error: root.reading_mcp.last_error.read().clone(),
    }))
}

#[derive(Deserialize)]
struct EventQuery {
    lease_id: Option<String>,
}

struct SubscriberGuard(Arc<ReadingMcpRegistry>);

impl Drop for SubscriberGuard {
    fn drop(&mut self) {
        self.0.subscribers.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn events(
    State(root): State<AppState>,
    Extension(principal): Extension<Principal>,
    Query(query): Query<EventQuery>,
) -> ApiResult<Response> {
    let (scope, user_id) = principal_scope(&principal);
    if let Some(lease_id) = query.lease_id.as_deref() {
        let active = root.reading_mcp.current_lease();
        if !active.as_ref().is_some_and(|lease| {
            lease.lease_id == lease_id && lease.state_scope == scope && lease.user_id == user_id
        }) {
            return Err(ApiError::conflict("阅读租约已失效，请重新进入沉浸式阅读。"));
        }
    }
    let guard = SubscriberGuard(root.reading_mcp.clone());
    let mut receiver = root.reading_mcp.subscribe();
    root.reading_mcp.subscribers.fetch_add(1, Ordering::SeqCst);
    let owner_scope = scope.clone();
    let owner_user = user_id.clone();
    let filter_lease = query.lease_id;
    let initial = json!({
        "type": "reading_mcp_status",
        "state_scope": owner_scope,
        "user_id": owner_user,
        "online": root.reading_mcp.runtime().is_some(),
        "created_at": crate::storage::now()
    });
    let stream = async_stream::stream! {
        let _guard = guard;
        yield Ok::<Event, std::convert::Infallible>(
            Event::default().event("reading_mcp_status").data(initial.to_string())
        );
        loop {
            match receiver.recv().await {
                Ok(event) => {
                    if event.get("state_scope").and_then(Value::as_str) != Some(owner_scope.as_str())
                        || event.get("user_id").and_then(Value::as_str) != Some(owner_user.as_str())
                    {
                        continue;
                    }
                    if let Some(lease_id) = filter_lease.as_deref() {
                        if event.get("lease_id").and_then(Value::as_str) != Some(lease_id) {
                            continue;
                        }
                    }
                    let name = event
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("message")
                        .to_string();
                    yield Ok(Event::default().event(name).data(event.to_string()));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    yield Ok(Event::default().event("reading_mcp_reconnected")
                        .data(json!({"type":"reading_mcp_reconnected"}).to_string()));
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response())
}

#[derive(Deserialize)]
struct AckBody {
    #[serde(default = "default_true")]
    success: bool,
}

fn default_true() -> bool {
    true
}

async fn acknowledge_action(
    State(root): State<AppState>,
    Extension(principal): Extension<Principal>,
    AxumPath(event_id): AxumPath<String>,
    Json(body): Json<AckBody>,
) -> ApiResult<Json<Value>> {
    let (scope, user_id) = principal_scope(&principal);
    if !root
        .reading_mcp
        .acknowledge(&event_id, &scope, &user_id, body.success)
    {
        return Err(ApiError::not_found("阅读操作已结束或不属于当前会话。"));
    }
    Ok(Json(json!({"acknowledged": true})))
}

fn lease_api_error(code: &str) -> ApiError {
    if code == "reading_context_inactive" {
        ApiError::conflict("阅读租约已失效，请重新进入沉浸式阅读。")
    } else if code == "reading_context_replaced" {
        ApiError::conflict("阅读上下文已被其他阅读页面接管，请退出后重新进入沉浸式阅读。")
    } else {
        ApiError::bad_request(code)
    }
}

struct McpHttpState {
    token: Arc<str>,
}

async fn require_bearer(
    State(state): State<Arc<McpHttpState>>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    if supplied.len() != state.token.len()
        || !constant_time_eq(supplied.as_bytes(), state.token.as_bytes())
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid_token"})),
        )
            .into_response();
    }
    next.run(request).await
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |acc, (left, right)| acc | (left ^ right))
        == 0
}

async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "deeptutor-reading-mcp",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

pub(super) struct ReadingMcpRuntime {
    pub task: JoinHandle<()>,
}

pub(super) async fn start(
    state: AppState,
    shutdown: CancellationToken,
) -> Result<ReadingMcpRuntime, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|error| format!("无法为阅读 MCP 分配本地端口：{error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("无法读取阅读 MCP 地址：{error}"))?;
    let token = generate_token();
    let token_path = state.paths.data.join("private").join("reading-mcp.token");
    let discovery_path = state.paths.data.join("runtime").join("reading-mcp.json");
    write_private_file(&token_path, token.as_bytes())?;
    let url = format!("http://{address}/mcp");
    let started_at = crate::storage::now();
    let discovery = ReadingMcpDiscovery {
        pid: std::process::id(),
        port: address.port(),
        url: &url,
        token_file: relative_path(&state.paths.root, &token_path),
        started_at,
        version: env!("CARGO_PKG_VERSION"),
    };
    write_json_atomic(&discovery_path, &discovery)?;
    state
        .reading_mcp
        .set_runtime(ReadingMcpRuntimeInfo { url: url.clone() });

    let service_state = state.clone();
    let service: StreamableHttpService<ReadingMcpServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || Ok(ReadingMcpServer::new(service_state.clone())),
            Arc::new(LocalSessionManager::default()),
            StreamableHttpServerConfig::default()
                .with_sse_keep_alive(Some(Duration::from_secs(15)))
                .with_cancellation_token(shutdown.child_token()),
        );
    let http_state = Arc::new(McpHttpState {
        token: token.into(),
    });
    let app = Router::new()
        .route("/health", get(health))
        .nest_service("/mcp", service)
        .layer(middleware::from_fn_with_state(http_state, require_bearer))
        .with_state(state.clone());

    let task_shutdown = shutdown.clone();
    let registry = state.reading_mcp.clone();
    let task = tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app)
            .with_graceful_shutdown(task_shutdown.cancelled_owned())
            .await
        {
            registry.set_last_error(format!("阅读 MCP 服务异常退出：{error}"));
            warn!(%error, "阅读 MCP 服务异常退出");
        }
        registry.clear_runtime();
        let _ = std::fs::remove_file(&discovery_path);
        let _ = std::fs::remove_file(&token_path);
    });
    root_info("阅读 MCP 服务已启动", address.port(), &state.paths.root);
    Ok(ReadingMcpRuntime { task })
}

fn root_info(message: &str, port: u16, root: &Path) {
    tracing::info!(port, root = %root.display(), "{message}");
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建阅读 MCP 私有目录：{error}"))?;
    }
    std::fs::write(path, bytes).map_err(|error| format!("无法写入阅读 MCP 令牌：{error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建阅读 MCP 运行目录：{error}"))?;
    }
    let temporary = path.with_extension(format!("tmp-{}", Uuid::new_v4().simple()));
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("无法编码阅读 MCP 发现文件：{error}"))?;
    std::fs::write(&temporary, bytes)
        .map_err(|error| format!("无法写入阅读 MCP 发现文件：{error}"))?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&temporary, path).map_err(|error| format!("无法发布阅读 MCP 发现文件：{error}"))
}

fn relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

struct ReadingMcpSessionGuard(Arc<ReadingMcpRegistry>);

impl Drop for ReadingMcpSessionGuard {
    fn drop(&mut self) {
        self.0.sessions.fetch_sub(1, Ordering::SeqCst);
    }
}

struct ReadingMcpServer {
    state: AppState,
    client: RwLock<Option<(String, String)>>,
    mcp_session_id: String,
    _session_guard: ReadingMcpSessionGuard,
}

impl ReadingMcpServer {
    fn new(state: AppState) -> Self {
        state.reading_mcp.sessions.fetch_add(1, Ordering::SeqCst);
        let guard = ReadingMcpSessionGuard(state.reading_mcp.clone());
        Self {
            state,
            client: RwLock::new(None),
            mcp_session_id: format!("mcp_{}", Uuid::new_v4().simple()),
            _session_guard: guard,
        }
    }

    fn client_info(&self) -> (String, String) {
        self.client
            .read()
            .clone()
            .unwrap_or_else(|| ("external-agent".into(), "unknown".into()))
    }

    fn resolve_state_for(&self, lease: &ReadingLease) -> Result<AppState, String> {
        if lease.state_scope == "central_admin" {
            Ok(self.state.clone())
        } else if lease.state_scope == "user" {
            self.state
                .user_state(&lease.user_id)
                .map_err(|_| "reading_context_inactive".to_string())
        } else {
            Err("reading_context_inactive".into())
        }
    }

    fn active_lease(&self) -> Result<ReadingLease, String> {
        self.state
            .reading_mcp
            .current_lease()
            .ok_or_else(|| "reading_context_inactive".to_string())
    }
}

impl ServerHandler for ReadingMcpServer {
    fn initialize(
        &self,
        request: InitializeRequestParams,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> impl Future<Output = Result<InitializeResult, rmcp::ErrorData>>
           + rmcp::service::MaybeSendFuture
           + '_ {
        *self.client.write() = Some((
            request.client_info.name.clone(),
            request.client_info.version.clone(),
        ));
        let mut info = self.get_info();
        info.protocol_version = request.protocol_version.clone();
        context.peer.set_peer_info(request);
        std::future::ready(Ok(info))
    }

    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "DeepTutor Reading MCP",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "DeepTutor 沉浸式阅读工具。只有用户在 DeepTutor 中打开沉浸式阅读时，工具调用才可用。",
            )
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, rmcp::ErrorData>>
           + rmcp::service::MaybeSendFuture
           + '_ {
        std::future::ready(Ok(ListToolsResult {
            tools: tools::definitions(),
            next_cursor: None,
            meta: None,
        }))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools::definitions()
            .into_iter()
            .find(|tool| tool.name == name)
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> impl Future<Output = Result<CallToolResult, rmcp::ErrorData>>
           + rmcp::service::MaybeSendFuture
           + '_ {
        let arguments = request
            .arguments
            .map(Value::Object)
            .unwrap_or_else(|| json!({}));
        let name = request.name.to_string();
        async move { Ok(tools::call(self, &name, &arguments).await) }
    }
}

fn tool_success(text: impl Into<String>, structured: Value) -> CallToolResult {
    let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
    result.structured_content = Some(structured);
    result
}

fn tool_error(code: &str, message: impl Into<String>) -> CallToolResult {
    CallToolResult::structured_error(json!({
        "ok": false,
        "error": {
            "code": code,
            "message": message.into()
        }
    }))
}

fn interface_error(error: &ApiError) -> (String, String) {
    let message = error.to_string();
    let code = if message.contains("不属于") {
        "reading_material_forbidden"
    } else if message.contains("版本") || message.contains("已变化") {
        "reading_context_stale"
    } else if message.contains("不存在") {
        "reading_material_not_active"
    } else {
        "reading_context_inactive"
    };
    (code.into(), message)
}

fn obj_schema(value: Value) -> Arc<serde_json::Map<String, Value>> {
    Arc::new(value.as_object().cloned().unwrap_or_default())
}

fn schema(properties: Value, required: &[&str]) -> Arc<serde_json::Map<String, Value>> {
    obj_schema(json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    }))
}

fn read_only_tool(
    name: &'static str,
    title: &'static str,
    description: &'static str,
    input: Arc<serde_json::Map<String, Value>>,
) -> Tool {
    let mut tool = Tool::new(name, description, input).with_title(title);
    tool.annotations = Some(
        rmcp::model::ToolAnnotations::new()
            .read_only(true)
            .destructive(false)
            .open_world(false),
    );
    tool
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable::PortablePaths;
    use crate::storage::Database;
    use std::sync::atomic::Ordering;
    use tempfile::tempdir;

    fn lease_request(material_id: &str, revision: u64, locator: u64) -> LeaseRequest {
        LeaseRequest {
            lease_id: None,
            workspace_id: "workspace-a".into(),
            material_id: material_id.into(),
            material_revision: revision,
            locator,
        }
    }

    #[test]
    fn lease_request_accepts_camel_case_and_snake_case_fields() {
        let camel: LeaseRequest = serde_json::from_value(json!({
            "leaseId": "lease-a",
            "workspaceId": "workspace-a",
            "materialId": "material-a",
            "materialRevision": 2,
            "locator": 5
        }))
        .expect("解析前端 camelCase 租约请求");
        assert_eq!(camel.lease_id.as_deref(), Some("lease-a"));
        assert_eq!(camel.workspace_id, "workspace-a");
        assert_eq!(camel.material_id, "material-a");
        assert_eq!(camel.material_revision, 2);

        let snake: LeaseRequest = serde_json::from_value(json!({
            "lease_id": "lease-b",
            "workspace_id": "workspace-b",
            "material_id": "material-b",
            "material_revision": 3,
            "locator": 10
        }))
        .expect("继续兼容 snake_case 租约请求");
        assert_eq!(snake.lease_id.as_deref(), Some("lease-b"));
        assert_eq!(snake.workspace_id, "workspace-b");
        assert_eq!(snake.material_id, "material-b");
        assert_eq!(snake.material_revision, 3);
    }

    #[test]
    fn discovery_file_matches_bridge_contract() {
        let discovery = ReadingMcpDiscovery {
            pid: 1234,
            port: 4321,
            url: "http://127.0.0.1:4321/mcp",
            token_file: "data/private/reading-mcp.token".into(),
            started_at: 1.0,
            version: "1.7.0",
        };
        assert_eq!(
            serde_json::to_value(discovery).expect("序列化阅读 MCP 发现文件"),
            json!({
                "pid": 1234,
                "port": 4321,
                "url": "http://127.0.0.1:4321/mcp",
                "token_file": "data/private/reading-mcp.token",
                "started_at": 1.0,
                "version": "1.7.0"
            })
        );
    }

    fn test_state() -> (AppState, tempfile::TempDir) {
        let temporary = tempdir().expect("创建阅读 MCP 测试目录");
        let root = temporary.path().to_path_buf();
        let paths = PortablePaths {
            home: root.join("home"),
            data: root.join("data"),
            cache: root.join("cache"),
            temp: root.join("temp"),
            logs: root.join("logs"),
            webview: root.join("cache/webview2"),
            uploads: root.join("data/uploads"),
            outputs: root.join("data/outputs"),
            database: root.join("data/deeptutor.sqlite3"),
            root,
        };
        let database = Database::new(&paths.database);
        database.initialize().expect("初始化阅读 MCP 测试数据库");
        let state = AppState::new(database, paths).expect("创建阅读 MCP 测试状态");
        (state, temporary)
    }

    #[test]
    fn lease_registration_replacement_expiry_and_user_isolation() {
        let registry = ReadingMcpRegistry::default();
        let first = registry
            .register_lease(
                "user".into(),
                "learner-a".into(),
                lease_request("material-a", 2, 5),
            )
            .expect("注册租约");
        assert_eq!(first.material_id, "material-a");
        assert_eq!(first.material_revision, 2);
        assert_eq!(first.locator, 5);

        let heartbeat = registry
            .heartbeat(
                &first.lease_id,
                "user",
                "learner-b",
                lease_request("material-a", 2, 6),
            )
            .expect_err("其他用户不能续租");
        assert_eq!(heartbeat, "reading_context_inactive");
        assert!(!registry
            .remove_lease(&first.lease_id, "user", "learner-b")
            .expect("检查删除结果"));

        let second = registry
            .register_lease(
                "user".into(),
                "learner-a".into(),
                lease_request("material-b", 3, 1),
            )
            .expect("替换租约");
        assert_ne!(first.lease_id, second.lease_id);
        assert_eq!(
            registry.current_lease().expect("新租约生效").lease_id,
            second.lease_id
        );
        assert_eq!(
            registry
                .heartbeat(
                    &first.lease_id,
                    "user",
                    "learner-a",
                    lease_request("material-a", 2, 6),
                )
                .expect_err("旧页面不能抢回租约"),
            "reading_context_replaced"
        );

        let third = registry
            .register_lease(
                "user".into(),
                "learner-a".into(),
                lease_request("material-c", 1, 1),
            )
            .expect("注册待过期租约");
        registry
            .inner
            .lock()
            .lease
            .as_mut()
            .expect("租约存在")
            .expires_at = crate::storage::now() - 1.0;
        assert!(registry.current_lease().is_none());
        assert!(!registry
            .remove_lease(&third.lease_id, "user", "learner-a")
            .expect("过期租约删除返回未找到"));
    }

    #[test]
    fn clearing_and_invalidating_leases_drops_reader_actions() {
        let registry = ReadingMcpRegistry::default();
        let lease = registry
            .register_lease(
                "user".into(),
                "learner-a".into(),
                lease_request("material-a", 1, 1),
            )
            .expect("注册租约");
        assert!(!registry.invalidate_user("learner-b"));
        assert!(registry.current_lease().is_some());
        assert!(registry.invalidate_user("learner-a"));
        assert!(registry.current_lease().is_none());
        assert!(
            registry
                .remove_lease(&lease.lease_id, "user", "learner-a")
                .expect("已失效租约删除返回未找到")
                == false
        );

        registry
            .register_lease(
                "central_admin".into(),
                "local-admin".into(),
                lease_request("material-b", 1, 1),
            )
            .expect("注册管理员租约");
        registry.clear_lease();
        assert!(registry.current_lease().is_none());
    }

    #[test]
    fn lease_target_rejects_wrong_workspace_revision_and_locator() {
        let (state, _temporary) = test_state();
        state
            .database
            .put_resource(
                reading::WORKSPACE_DOMAIN,
                "workspace-a",
                &json!({
                    "workspace_id": "workspace-a",
                    "tabs": [{"material_id": "material-a"}]
                }),
            )
            .expect("写入阅读资料集");
        state
            .database
            .put_resource(
                reading::MATERIAL_DOMAIN,
                "material-a",
                &json!({
                    "material_id": "material-a",
                    "revision": 2,
                    "unit_count": 5
                }),
            )
            .expect("写入阅读材料");

        assert!(validate_lease_target(&state, "workspace-a", "material-a", 2, 5).is_ok());
        assert!(validate_lease_target(&state, "workspace-a", "material-b", 2, 1).is_err());
        assert!(validate_lease_target(&state, "workspace-a", "material-a", 1, 1).is_err());
        assert!(validate_lease_target(&state, "workspace-a", "material-a", 2, 6).is_err());
    }

    #[tokio::test]
    async fn reader_action_requires_subscriber_and_matching_current_lease_ack() {
        let registry = Arc::new(ReadingMcpRegistry::default());
        let lease = registry
            .register_lease(
                "user".into(),
                "learner-a".into(),
                lease_request("material-a", 2, 1),
            )
            .expect("注册租约");
        assert_eq!(
            registry
                .dispatch_action(&lease, json!({"action": "goto", "locator": 2}))
                .await
                .expect_err("无阅读器订阅时拒绝动作"),
            "reader_ui_unavailable"
        );

        registry.subscribers.fetch_add(1, Ordering::SeqCst);
        let mut receiver = registry.subscribe();
        let dispatch_registry = registry.clone();
        let dispatch_lease = lease.clone();
        let dispatch = tokio::spawn(async move {
            dispatch_registry
                .dispatch_action(
                    &dispatch_lease,
                    json!({"action": "goto", "locator": 2, "material_id": "material-a"}),
                )
                .await
        });
        let event = receiver.recv().await.expect("收到阅读器动作");
        let event_id = event["event_id"].as_str().expect("动作事件 ID");
        assert_eq!(event["lease_id"], lease.lease_id);
        assert!(registry.acknowledge(event_id, "user", "learner-a", true));
        let acknowledged = dispatch.await.expect("动作任务完成").expect("动作已确认");
        assert_eq!(acknowledged["acknowledged"], true);
        assert_eq!(acknowledged["action"], "goto");

        let replacement = registry
            .register_lease(
                "user".into(),
                "learner-a".into(),
                lease_request("material-b", 1, 1),
            )
            .expect("替换阅读租约");
        assert_eq!(
            registry
                .dispatch_action(&lease, json!({"action": "goto", "locator": 2}))
                .await
                .expect_err("旧租约不能继续操作阅读器"),
            "reading_context_inactive"
        );
        assert_ne!(replacement.lease_id, lease.lease_id);
        registry.subscribers.fetch_sub(1, Ordering::SeqCst);
    }

    #[tokio::test]
    async fn tools_list_without_lease_and_tool_calls_fail_with_stable_error() {
        let definitions = tools::definitions();
        assert_eq!(definitions.len(), 12);
        assert!(definitions
            .iter()
            .all(|tool| tool.name.starts_with("deeptutor_reading_")));
        assert!(!definitions.iter().any(|tool| {
            matches!(
                tool.name.as_ref(),
                "deeptutor_reading_accept_ocr_correction"
                    | "deeptutor_reading_reject_ocr_correction"
            )
        }));

        let (state, _temporary) = test_state();
        let server = ReadingMcpServer::new(state);
        let result = tools::call(&server, "deeptutor_reading_get_context", &json!({})).await;
        assert_eq!(result.is_error, Some(true));
        let structured = result.structured_content.expect("错误工具应返回结构化内容");
        assert_eq!(structured["error"]["code"], "reading_context_inactive");
    }
}
