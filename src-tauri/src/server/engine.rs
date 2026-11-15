use super::audio_overview;
use super::llm::{self, LlmChunk, LlmSettings, LlmUsage};
use super::plugins;
use super::prompts;
use super::source_inventory;
use super::tool_policy;
use super::tools;
use super::AppState;
use parking_lot::Mutex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Instant;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_PARALLEL_TOOLS: usize = 4;
const MAX_CONTEXT_CHARS: usize = 180_000;
const MAX_RESPONSE_CONTINUATIONS: usize = 8;
const MAX_RESPONSE_CHARS: usize = 200_000;

const CAPABILITIES: &[&str] = &[
    "chat",
    "ask_questions",
    "audio_overview",
    "deep_solve",
    "deep_question",
    "deep_research",
    "visualize",
    "math_animator",
    "mastery_path",
    "immersive_reading",
    "video_lesson",
];

#[derive(Clone)]
struct TurnEmitter {
    state: AppState,
    session_id: String,
    turn_id: String,
    source: String,
    stage: String,
}

impl TurnEmitter {
    fn with_stage(&self, stage: impl Into<String>) -> Self {
        let mut next = self.clone();
        next.stage = stage.into();
        next
    }

    fn emit(
        &self,
        event_type: &str,
        content: impl Into<String>,
        metadata: Value,
    ) -> Result<Value, String> {
        self.emit_at(event_type, content, metadata, &self.stage)
    }

    fn emit_at(
        &self,
        event_type: &str,
        content: impl Into<String>,
        metadata: Value,
        stage: &str,
    ) -> Result<Value, String> {
        self.emit_with_source(event_type, content, metadata, stage, &self.source)
    }

    fn emit_with_source(
        &self,
        event_type: &str,
        content: impl Into<String>,
        metadata: Value,
        stage: &str,
        source: &str,
    ) -> Result<Value, String> {
        let event = json!({
            "type": event_type,
            "protocol_version": "2.0",
            "content": content.into(),
            "source": source,
            "stage": stage,
            "session_id": self.session_id,
            "turn_id": self.turn_id,
            "timestamp": crate::storage::now(),
            "metadata": if metadata.is_object() { metadata } else { json!({}) }
        });
        let seq = self
            .state
            .database
            .append_turn_event(&self.turn_id, &event)
            .map_err(|error| {
                tracing::error!(
                    turn_id = %self.turn_id,
                    event_type,
                    error = %error,
                    "回合事件持久化失败"
                );
                error
            })?;
        let mut persisted = event;
        persisted["seq"] = Value::from(seq);
        self.state.broadcast_turn_event(persisted.clone());
        Ok(persisted)
    }
}

struct TurnContext {
    state: AppState,
    emitter: TurnEmitter,
    session_id: String,
    turn_id: String,
    capability: String,
    language: String,
    request: Value,
    user_message_id: Option<i64>,
    provider_messages: Vec<Value>,
    enabled_tools: Vec<String>,
    user_enabled_tools: Vec<String>,
    deferred_definitions: Vec<Value>,
    source_manifest: String,
    source_index: HashMap<String, String>,
    llm: LlmSettings,
    cancel: CancellationToken,
    input: mpsc::UnboundedReceiver<Value>,
    events: Vec<Value>,
    response_attachments: Vec<Value>,
    tool_attachments: Vec<Value>,
    sources: Vec<Value>,
    pending_ask_user_call: Option<String>,
    attachment_progress: Vec<AttachmentProgress>,
    capability_result: Option<Value>,
    capability_attachments: Vec<Value>,
}

struct AttachmentProgress {
    attachment_id: String,
    filename: String,
    phase: &'static str,
    detail: String,
}

/// 启动一个完整回合。函数在用户消息、会话和回合均已持久化后立即返回，
/// 模型执行在独立 Tokio 任务中继续。
pub async fn start_turn(state: AppState, request: Value) -> Result<Value, String> {
    if !state.turns_open() {
        return Err("DeepTutor 正在准备更新，请稍后重试。".to_string());
    }
    if request
        .get("protocol_version")
        .and_then(Value::as_str)
        .is_some_and(|version| version != "2.0")
    {
        return Err("不支持的回合协议版本，应为 2.0。".to_string());
    }

    let content = request
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if content.is_empty() && request.get("attachments").is_none() {
        return Err("消息内容不能为空。".to_string());
    }

    let capability = normalize_capability(
        &state,
        request
            .get("capability")
            .and_then(Value::as_str)
            .or_else(|| {
                request
                    .pointer("/config/capability")
                    .and_then(Value::as_str)
            })
            .unwrap_or("chat"),
    );
    let language = request
        .get("language")
        .and_then(Value::as_str)
        .or_else(|| request.pointer("/config/language").and_then(Value::as_str))
        .unwrap_or("zh")
        .to_string();

    let submission_id = non_empty(&request, "client_submission_id").map(str::to_string);
    let persist_user_requested = request
        .get("persist_user_message")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        && !request
            .get("regenerate")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let workspace_id = request
        .get("workspace_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let preferences = json!({
        "capability": capability,
        "language": language,
        "workspace_id": if workspace_id.is_empty() { Value::Null } else { Value::String(workspace_id.clone()) },
        "workspace_mode": request.get("workspace_mode").cloned().unwrap_or(Value::Null),
        "reading_workspace_id": request.get("reading_workspace_id").cloned().unwrap_or(Value::Null),
        "reading_material_id": request.get("reading_material_id").cloned().unwrap_or(Value::Null)
    });
    let mut request = request;
    let (session_id, session_created) = if let Some(submission_id) =
        submission_id.as_deref().filter(|_| persist_user_requested)
    {
        let digest = submission_digest(&request)?;
        let reservation = state.database.reserve_submission(
            submission_id,
            &digest,
            &workspace_id,
            non_empty(&request, "session_id"),
            &session_title(&content),
            &preferences,
        )?;
        let session_id = reservation
            .get("session_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "提交保留结果缺少会话 ID。".to_string())?
            .to_string();
        request["session_id"] = Value::String(session_id.clone());
        if reservation.get("status").and_then(Value::as_str) == Some("replay") {
            let turn = reservation
                .get("turn")
                .cloned()
                .ok_or_else(|| "提交重放结果缺少回合。".to_string())?;
            let turn_status = turn
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if matches!(
                turn_status,
                "queued" | "running" | "waiting_input" | "completed"
            ) {
                return Ok(json!({
                    "session_id": session_id,
                    "turn_id": turn.get("id").cloned().unwrap_or(Value::Null),
                    "status": turn_status,
                    "capability": turn.get("capability").cloned().unwrap_or_else(|| Value::String(capability.clone())),
                    "replayed": true
                }));
            }
        }
        (
            session_id,
            reservation
                .get("session_created")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        )
    } else {
        ensure_session(&state, &request, &content, &capability)?
    };
    super::reading::normalize_turn_request(&state, &session_id, &mut request)?;
    if let Some(active) = state.database.get_active_turn(&session_id)? {
        let requested_superseded = request
            .get("superseded_turn_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let active_id = active.get("turn_id").and_then(Value::as_str).unwrap_or("");
        if !active_id.is_empty() && active_id != requested_superseded {
            return Err(format!("当前会话已有运行中的回合：{active_id}"));
        }
        if !requested_superseded.is_empty() {
            state.cancel_turn(requested_superseded);
        }
    }

    let attachment_progress = prepare_attachments(&state, &session_id, &mut request).await?;

    // 先完成所有可能失败的模型与上下文校验，再写入用户消息和回合记录。
    // 这样缺少模型配置时不会留下永远处于 running 状态的假回合。
    let llm = resolve_llm_settings(&state, &request)?;
    let parent_message_id = request.get("parent_message_id").and_then(Value::as_i64);
    let user_enabled_tools = enabled_tools(&state, &request)?;
    let (source_manifest, source_index) =
        source_inventory::build(&state, &request, &session_id, parent_message_id)?;
    let tool_surface = tool_policy::compose(
        &state,
        &request,
        &capability,
        &user_enabled_tools,
        !source_index.is_empty(),
    )?;
    let enabled_tools = tool_surface.names;
    let deferred_definitions = tool_surface.deferred_definitions;
    let provider_messages = build_provider_messages(
        &state,
        &request,
        &session_id,
        &content,
        &language,
        &source_manifest,
    )
    .await?;

    let persist_user = request
        .get("persist_user_message")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        && request
            .get("regenerate")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            == false;
    let user_message_id = if persist_user {
        let attachments = request
            .get("attachments")
            .cloned()
            .unwrap_or_else(|| json!([]));
        Some(state.database.add_message(crate::storage::NewMessage {
            session_id: &session_id,
            role: "user",
            content: &content,
            capability: Some(&capability),
            events: json!([]),
            attachments,
            metadata: json!({
                "client_submission_id": request.get("client_submission_id"),
                "source": "unified_turn",
                "request_snapshot": source_inventory::request_snapshot(&request)
            }),
            parent_message_id,
        })?)
    } else {
        request
            .get("regenerated_from_message_id")
            .and_then(Value::as_i64)
    };

    let turn_id = new_id("turn");
    let cancel = state
        .register_turn(&turn_id)
        .ok_or_else(|| "DeepTutor 正在准备更新，请稍后重试。".to_string())?;
    if let Err(error) = state
        .database
        .create_turn(&turn_id, &session_id, &capability)
    {
        state.finish_turn(&turn_id);
        return Err(error);
    }
    if let Some(submission_id) = submission_id.as_deref().filter(|_| persist_user_requested) {
        if let Err(error) = state.database.bind_submission_turn(submission_id, &turn_id) {
            let _ = state.database.update_turn_status(
                &turn_id,
                "failed",
                &error,
                "submission_bind_failed",
                true,
            );
            state.finish_turn(&turn_id);
            return Err(error);
        }
    }
    let input = state.register_turn_input(&turn_id);
    let emitter = TurnEmitter {
        state: state.clone(),
        session_id: session_id.clone(),
        turn_id: turn_id.clone(),
        source: capability.clone(),
        stage: initial_stage(&capability).to_string(),
    };

    let session_event = match emitter.emit(
        "session",
        "",
        json!({
            "session_id": session_id,
            "turn_id": turn_id,
            "session_created": session_created
        }),
    ) {
        Ok(event) => event,
        Err(error) => {
            let _ = state.database.update_turn_status(
                &turn_id,
                "failed",
                &error,
                "event_persist_failed",
                false,
            );
            state.finish_turn(&turn_id);
            return Err(error);
        }
    };
    let events = vec![session_event];

    let result = json!({
        "session_id": session_id,
        "turn_id": turn_id,
        "status": "running",
        "capability": capability
    });

    let mut context = TurnContext {
        state: state.clone(),
        emitter,
        session_id,
        turn_id: turn_id.clone(),
        capability,
        language,
        request,
        user_message_id,
        provider_messages,
        enabled_tools,
        user_enabled_tools,
        deferred_definitions,
        source_manifest,
        source_index,
        llm,
        cancel: cancel.clone(),
        input,
        events,
        response_attachments: Vec::new(),
        tool_attachments: Vec::new(),
        sources: Vec::new(),
        pending_ask_user_call: None,
        attachment_progress,
        capability_result: None,
        capability_attachments: Vec::new(),
    };

    tokio::spawn(async move {
        run_turn(&mut context).await;
    });

    Ok(result)
}

/// 以新的客户端提交 ID 替换一次尚未完成的用户提交，并立即启动编辑后的回合。
///
/// 原始回合若仍在执行，会先取消并等待其持久化结束，再在同一个事务中把旧
/// 提交标记为已取代。这样可以避免旧回合和新回合同时修改同一分支。
pub async fn replace_submission(
    state: AppState,
    original_id: &str,
    request: Value,
) -> Result<Value, String> {
    let original_id = original_id.trim();
    if original_id.is_empty() || original_id.chars().count() > 100 {
        return Err("原始提交 ID 长度必须为 1 到 100 个字符。".to_string());
    }
    let mut request = request;
    let replacement_id = non_empty(&request, "client_submission_id")
        .ok_or_else(|| "编辑后的消息必须提供新的客户端提交 ID。".to_string())?
        .to_string();
    if replacement_id == original_id {
        return Err("编辑消息必须使用新的提交 ID。".to_string());
    }
    if replacement_id.chars().count() > 100 {
        return Err("替换提交 ID 不能超过 100 个字符。".to_string());
    }
    if !request
        .get("persist_user_message")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        || request
            .get("regenerate")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        return Err("编辑后的消息必须作为新的用户消息保存。".to_string());
    }
    let workspace_id = request
        .get("workspace_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let content = request
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if content.is_empty() && request.get("attachments").is_none() {
        return Err("消息内容不能为空。".to_string());
    }
    let capability = normalize_capability(
        &state,
        request
            .get("capability")
            .and_then(Value::as_str)
            .or_else(|| {
                request
                    .pointer("/config/capability")
                    .and_then(Value::as_str)
            })
            .unwrap_or("chat"),
    );
    let language = request
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("zh")
        .to_string();
    let preferences = json!({
        "capability": capability,
        "language": language,
        "workspace_id": if workspace_id.is_empty() { Value::Null } else { Value::String(workspace_id.clone()) },
        "workspace_mode": request.get("workspace_mode").cloned().unwrap_or(Value::Null)
    });
    let digest = submission_digest(&request)?;
    let requested_session_id = non_empty(&request, "session_id").map(str::to_string);

    let reservation = loop {
        let receipt = state.database.replace_submission(
            original_id,
            &replacement_id,
            &digest,
            &workspace_id,
            requested_session_id.as_deref(),
            &session_title(&content),
            &preferences,
        )?;
        if receipt.get("status").and_then(Value::as_str) != Some("requires_cancel") {
            break receipt;
        }
        let turn_id = receipt
            .get("turn_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "原始回合缺少 ID，无法安全替换。".to_string())?
            .to_string();
        state.cancel_turn(&turn_id);
        let stopped = wait_for_turn_terminal(&state, &turn_id, 200).await?;
        if !stopped {
            return Err("原始回合尚未停止，请稍后重试编辑。".to_string());
        }
    };

    let session_id = reservation
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "提交替换结果缺少会话 ID。".to_string())?
        .to_string();
    request["session_id"] = Value::String(session_id.clone());
    request["persist_user_message"] = Value::Bool(true);
    request["regenerate"] = Value::Bool(false);
    if request.get("parent_message_id").is_none() {
        if let Some(parent_message_id) =
            reservation.get("parent_message_id").and_then(Value::as_i64)
        {
            request["parent_message_id"] = Value::from(parent_message_id);
        }
    }
    let started = start_turn(state, request).await?;
    let turn_id = started
        .get("turn_id")
        .cloned()
        .ok_or_else(|| "编辑后的回合缺少 ID。".to_string())?;
    Ok(json!({
        "status": "started",
        "session_id": session_id,
        "submission_id": replacement_id,
        "turn": {
            "id": turn_id,
            "turn_id": turn_id,
            "session_id": session_id,
            "status": started.get("status").cloned().unwrap_or_else(|| Value::String("running".into())),
            "capability": started.get("capability").cloned().unwrap_or(Value::String(capability))
        }
    }))
}

async fn wait_for_turn_terminal(
    state: &AppState,
    turn_id: &str,
    attempts: usize,
) -> Result<bool, String> {
    for _ in 0..attempts {
        let Some(turn) = state.database.get_turn(turn_id)? else {
            return Ok(true);
        };
        let status = turn
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(status, "completed" | "failed" | "cancelled") {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Ok(false)
}

/// 将前端对 `ask_user` 卡片的回答送回正在运行的原回合。
pub async fn submit_reply(
    state: AppState,
    turn_id: &str,
    text: Option<String>,
    answers: Option<Value>,
) -> Result<bool, String> {
    let payload = json!({
        "kind": "user_reply",
        "text": text,
        "answers": answers
    });
    if state.submit_turn_input(turn_id, payload.clone()) {
        state.database.delete_resource("pending_input", turn_id)?;
        return Ok(true);
    }
    if state
        .database
        .get_resource("pending_input", turn_id)?
        .is_none()
    {
        return Ok(false);
    }
    resume_persisted_turn(state, turn_id, payload).await?;
    Ok(true)
}

pub fn submit_user_input(state: &AppState, turn_id: &str, content: &str) -> bool {
    state.submit_turn_input(turn_id, json!({"kind": "user_input", "content": content}))
}

/// 重新生成会话中的最后一个用户回合，不会重复保存用户消息。
pub async fn regenerate(
    state: AppState,
    session_id: &str,
    overrides: Option<Value>,
) -> Result<Value, String> {
    let messages = state.database.get_messages(session_id)?;
    let last_user = messages
        .iter()
        .rev()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        .cloned()
        .ok_or_else(|| "没有可重新生成的消息。".to_string())?;
    let user_id = last_user
        .get("id")
        .and_then(Value::as_i64)
        .ok_or_else(|| "最后一条用户消息缺少数据库 ID。".to_string())?;
    let mut request = overrides.unwrap_or_else(|| json!({}));
    request["session_id"] = Value::String(session_id.to_string());
    request["content"] = last_user
        .get("content")
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    if request.get("attachments").is_none() {
        request["attachments"] = last_user
            .get("attachments")
            .cloned()
            .unwrap_or_else(|| json!([]));
    }
    request["persist_user_message"] = Value::Bool(false);
    request["regenerate"] = Value::Bool(true);
    request["regenerated_from_message_id"] = Value::from(user_id);
    if request.get("capability").is_none() {
        request["capability"] = messages
            .iter()
            .rev()
            .find(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
            .and_then(|message| message.get("capability").cloned())
            .unwrap_or_else(|| Value::String("chat".to_string()));
    }
    restore_reading_snapshot(&last_user, &mut request);
    start_turn(state, request).await
}

fn restore_reading_snapshot(user_message: &Value, request: &mut Value) {
    let snapshot = user_message
        .pointer("/metadata/request_snapshot")
        .or_else(|| user_message.pointer("/metadata/requestSnapshot"));
    let Some(snapshot) = snapshot else {
        return;
    };

    let turn_fields = snapshot.get("readingTurnFields").unwrap_or(&Value::Null);
    for key in [
        "reading_workspace_id",
        "reading_material_id",
        "reading_material_revision",
        "reading_viewport",
        "workspace_mode",
    ] {
        if request.get(key).is_some_and(|value| !value.is_null()) {
            continue;
        }
        let saved = match key {
            "reading_workspace_id" => snapshot
                .get("readingWorkspaceId")
                .or_else(|| snapshot.get(key))
                .or_else(|| turn_fields.get(key)),
            "reading_material_id" => snapshot
                .get("readingMaterialId")
                .or_else(|| snapshot.get(key))
                .or_else(|| turn_fields.get(key)),
            "reading_material_revision" => snapshot
                .get("readingMaterialRevision")
                .or_else(|| snapshot.get(key))
                .or_else(|| turn_fields.get(key)),
            "reading_viewport" => turn_fields.get(key).or_else(|| snapshot.get(key)),
            "workspace_mode" => snapshot.get("workspaceMode").or_else(|| snapshot.get(key)),
            _ => None,
        };
        if let Some(saved) = saved {
            request[key] = saved.clone();
        }
    }

    if request.get("reading_viewport").is_none_or(Value::is_null) {
        if let Some(selection) = snapshot.get("readingSelection") {
            let quote = selection
                .get("quote")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let locator = selection
                .get("locator")
                .cloned()
                .unwrap_or_else(|| json!(0));
            if !quote.is_empty() {
                request["reading_viewport"] = json!({
                    "selection": quote,
                    "locator": locator
                });
            }
        }
    }
}

fn apply_reading_switch(request: &mut Value, metadata: &Value) -> Option<(String, Value)> {
    if metadata.get("reader_action").and_then(Value::as_str) != Some("switch_tab") {
        return None;
    }
    let material_id = metadata
        .get("material_id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())?
        .to_string();
    let revision = metadata
        .get("material_revision")
        .filter(|value| value.as_u64().is_some_and(|revision| revision >= 1))
        .cloned()
        .unwrap_or_else(|| json!(1));

    request["reading_material_id"] = Value::String(material_id.clone());
    request["reading_material_revision"] = revision.clone();
    Some((material_id, revision))
}

async fn resume_persisted_turn(state: AppState, turn_id: &str, reply: Value) -> Result<(), String> {
    let pending = state
        .database
        .get_resource("pending_input", turn_id)?
        .ok_or_else(|| "该回合已不再等待用户回答。".to_string())?;
    let turn = state
        .database
        .get_turn(turn_id)?
        .ok_or_else(|| "找不到待恢复的回合。".to_string())?;
    if turn.get("status").and_then(Value::as_str) != Some("waiting_input") {
        return Err("回合不处于等待输入状态。".to_string());
    }
    let session_id = pending
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "待恢复回合缺少会话 ID。".to_string())?
        .to_string();
    let capability = pending
        .get("capability")
        .and_then(Value::as_str)
        .unwrap_or("chat")
        .to_string();
    let request = pending.get("request").cloned().unwrap_or_else(|| json!({}));
    let llm = resolve_llm_settings(&state, &request)?;
    let mut provider_messages = pending
        .get("provider_messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ask_user_call_id = pending
        .get("ask_user_call_id")
        .and_then(Value::as_str)
        .unwrap_or("ask_user")
        .to_string();
    provider_messages.push(json!({
        "role": "tool",
        "tool_call_id": ask_user_call_id,
        "name": "ask_user",
        "content": format_user_reply(&reply)
    }));

    if !state.turns_open() {
        return Err("DeepTutor 正在准备更新，请稍后重试。".to_string());
    }
    let cancel = state
        .register_turn(&turn_id.to_string())
        .ok_or_else(|| "DeepTutor 正在准备更新，请稍后重试。".to_string())?;
    let input = state.register_turn_input(turn_id);
    let emitter = TurnEmitter {
        state: state.clone(),
        session_id: session_id.clone(),
        turn_id: turn_id.to_string(),
        source: capability.clone(),
        stage: "responding".to_string(),
    };
    emitter.emit(
        "progress",
        "已收到用户回答，继续处理。",
        json!({
            "trace_kind": "user_reply",
            "ask_user_resolved": true,
            "ask_user_tool_call_id": ask_user_call_id
        }),
    )?;
    state
        .database
        .update_turn_status(turn_id, "running", "", "", false)?;
    state.database.delete_resource("pending_input", turn_id)?;
    let user_enabled_tools = pending
        .get("user_enabled_tools")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or(enabled_tools(&state, &request)?);
    let source_index = pending
        .get("source_index")
        .and_then(Value::as_object)
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_string()))
                })
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or(
            source_inventory::build(
                &state,
                &request,
                &session_id,
                pending
                    .get("user_message_id")
                    .and_then(Value::as_i64)
                    .or_else(|| request.get("parent_message_id").and_then(Value::as_i64)),
            )?
            .1,
        );
    let tool_surface = tool_policy::compose(
        &state,
        &request,
        &capability,
        &user_enabled_tools,
        !source_index.is_empty(),
    )?;
    let enabled_tools = tool_surface.names;
    let deferred_definitions = tool_surface.deferred_definitions;

    let mut context = TurnContext {
        state: state.clone(),
        emitter,
        session_id,
        turn_id: turn_id.to_string(),
        capability,
        language: pending
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or("zh")
            .to_string(),
        request,
        user_message_id: pending.get("user_message_id").and_then(Value::as_i64),
        provider_messages,
        enabled_tools,
        user_enabled_tools,
        deferred_definitions,
        source_manifest: String::new(),
        source_index,
        llm,
        cancel,
        input,
        events: state
            .database
            .get_turn_events(turn_id, 0)?
            .into_iter()
            .collect(),
        response_attachments: Vec::new(),
        tool_attachments: Vec::new(),
        sources: Vec::new(),
        pending_ask_user_call: None,
        attachment_progress: Vec::new(),
        capability_result: None,
        capability_attachments: Vec::new(),
    };
    tokio::spawn(async move {
        run_turn(&mut context).await;
    });
    Ok(())
}

async fn run_audio_overview(context: &mut TurnContext) -> Result<(String, LlmUsage), String> {
    let config = audio_overview::RequestConfig::from_request(&context.request)?;
    let retrieved = audio_overview::retrieve(&context.state, &context.request, &config).await?;
    if !retrieved.citations.is_empty() {
        let sources = retrieved
            .citations
            .iter()
            .map(|citation| {
                let mut source = citation.reference_json();
                source["type"] = Value::String("rag".to_string());
                source["kb_name"] = Value::String(retrieved.kb_name.clone());
                source
            })
            .collect::<Vec<_>>();
        let event = context.emitter.emit(
            "sources",
            "",
            json!({
                "sources": sources,
                "trace_kind": "sources"
            }),
        )?;
        context.sources.extend(sources);
        context.events.push(event);
    }
    end_current_stage(context, "completed");

    advance_stage(context, "script_writing");
    let (script, usage) = audio_overview::generate_script(
        &context.state,
        &context.llm,
        &context.request,
        &retrieved,
        &config,
        &context.language,
        &context.cancel,
    )
    .await?;
    end_current_stage(context, "completed");

    advance_stage(context, "voice_generation");
    let published = audio_overview::publish(
        &context.state,
        &retrieved,
        &script,
        &config,
        &context.turn_id,
        &context.language,
        &context.cancel,
    )
    .await?;
    end_current_stage(context, "completed");

    advance_stage(context, "publishing");
    let audio_url = format!("/files/outputs/{}", published.audio_relative);
    let transcript_url = format!("/files/outputs/{}", published.transcript_relative);
    let workspace_items = vec![
        json!({
            "path": published.audio_relative,
            "relative_path": published.audio_relative,
            "url": audio_url,
            "filename": published.audio_filename,
            "mime_type": "audio/wav",
            "size_bytes": published.audio_bytes,
            "title": published.title,
            "caption": "音频概览",
            "generated": true
        }),
        json!({
            "path": published.transcript_relative,
            "relative_path": published.transcript_relative,
            "url": transcript_url,
            "filename": published.transcript_filename,
            "mime_type": "text/markdown",
            "size_bytes": published.transcript_bytes,
            "title": published.title,
            "caption": "音频概览逐字稿",
            "generated": true
        }),
    ];
    let selected_kbs = context
        .request
        .get("knowledge_bases")
        .cloned()
        .unwrap_or_else(|| json!([]));
    context.capability_result = Some(json!({
        "response": published.transcript,
        "title": published.title,
        "kb_name": retrieved.kb_name,
        "selected_kbs": selected_kbs,
        "citations": retrieved
            .citations
            .iter()
            .map(audio_overview::Citation::reference_json)
            .collect::<Vec<_>>(),
        "segments": script
            .segments
            .iter()
            .map(audio_overview::ScriptSegment::json)
            .collect::<Vec<_>>(),
        "audio_path": published.audio_filename,
        "transcript_path": published.transcript_filename,
        "workspace_items": workspace_items,
        "metadata": {}
    }));
    context.capability_attachments = workspace_items
        .iter()
        .map(|item| {
            json!({
                "type": "document",
                "url": item.get("url").cloned().unwrap_or(Value::Null),
                "filename": item.get("filename").cloned().unwrap_or(Value::Null),
                "mime_type": item.get("mime_type").cloned().unwrap_or(Value::Null),
                "size_bytes": item.get("size_bytes").cloned().unwrap_or(Value::Null),
                "generated": true
            })
        })
        .collect();
    Ok((published.transcript, usage))
}

fn advance_stage(context: &mut TurnContext, stage: &str) {
    context.emitter = context.emitter.with_stage(stage);
    if let Ok(event) = context.emitter.emit(
        "stage_start",
        "",
        json!({
            "trace_kind": "stage",
            "stage": stage
        }),
    ) {
        context.events.push(event);
    }
}

fn end_current_stage(context: &mut TurnContext, status: &str) {
    if let Ok(event) = context.emitter.emit(
        "stage_end",
        "",
        json!({
            "trace_kind": "stage",
            "stage": context.emitter.stage,
            "status": status
        }),
    ) {
        context.events.push(event);
    }
}

async fn run_turn(context: &mut TurnContext) {
    let start = Instant::now();
    let mut usage = LlmUsage::default();
    let mut calls = 0u64;
    let mut final_content = String::new();
    let document_requested =
        super::document_delivery::requested(&context.request, &context.capability);
    let mut document_writer_needed = false;
    let mut document_title = None::<String>;
    let mut invalid_tool_attempts = 0;
    let mut status = "completed";
    let mut failure = None::<(String, String, bool)>;
    let initial_stage = context.emitter.stage.clone();

    if let Err(error) = context.emitter.emit(
        "stage_start",
        "",
        json!({"trace_kind": "stage", "stage": initial_stage}),
    ) {
        finish_without_events(context, Err(error)).await;
        return;
    }
    for progress in std::mem::take(&mut context.attachment_progress) {
        let event = context.emitter.emit_with_source(
            "progress",
            progress.detail,
            json!({
                "trace_kind": "attachment_parsing",
                "attachment_id": progress.attachment_id,
                "filename": progress.filename,
                "phase": progress.phase
            }),
            &context.emitter.stage,
            "attachment_parsing",
        );
        let _ = event.and_then(|value| {
            context.events.push(value);
            Ok(())
        });
    }

    let plugin_capability = match plugins::execute_plugin_capability(
        &context.state,
        &context.capability,
        &context.request,
        &context.session_id,
        &context.turn_id,
        &context.language,
    )
    .await
    {
        Ok(Some(result)) => Some(result),
        Ok(None) => None,
        Err(error) => {
            status = "failed";
            failure = Some(("plugin_capability_failed".to_string(), error, false));
            None
        }
    };
    let capability_failed = failure.is_some();
    if let Some(result) = plugin_capability.filter(|_| !capability_failed) {
        for event in result.events {
            let event_type = event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("progress")
                .to_string();
            let content = event
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let metadata = event.get("metadata").cloned().unwrap_or_else(|| json!({}));
            if let Ok(value) = context.emitter.emit(&event_type, content, metadata) {
                context.events.push(value);
            }
        }
        final_content = result.response;
        context.capability_result = Some(result.result);
        context.capability_attachments = result.attachments;
        calls += 1;
    } else if !capability_failed && context.capability == "audio_overview" {
        match run_audio_overview(context).await {
            Ok((transcript, audio_usage)) => {
                final_content = transcript;
                usage.accumulate(&audio_usage);
                calls += 1;
            }
            Err(error) => {
                if context.cancel.is_cancelled() {
                    status = "cancelled";
                    failure = Some(("cancelled".to_string(), error, false));
                } else {
                    status = "failed";
                    failure = Some(("audio_overview_failed".to_string(), error, true));
                }
            }
        }
    } else if !capability_failed {
        let block =
            super::settings_contracts::capability_block(&context.state, &context.capability)
                .unwrap_or_else(|_| json!({}));
        let max_tool_rounds = block
            .get("max_rounds")
            .and_then(Value::as_u64)
            .unwrap_or(32)
            .clamp(1, 50) as usize;
        // 工具轮次耗尽后仍留一次不带工具的请求，将已有材料整理成最终回答。
        for round in 0..=max_tool_rounds {
            let final_round = round == max_tool_rounds;
            drain_queued_input(context);
            if final_round {
                let delivery_hint =
                    if super::document_delivery::requested(&context.request, &context.capability) {
                        "本轮要求创建文档，请输出完整文档正文，客户端会保存正文并提供真实文档入口。"
                    } else {
                        ""
                    };
                context.provider_messages.push(json!({
                    "role": "system",
                    "content": format!("本轮已用完配置的工具轮次，请依据已核实的材料给出最终正文，保留来源和覆盖范围；不足之处明确说明，不要编造。{delivery_hint}")
                }));
            }
            match tool_policy::compose(
                &context.state,
                &context.request,
                &context.capability,
                &context.user_enabled_tools,
                !context.source_index.is_empty(),
            ) {
                Ok(surface) => {
                    context.enabled_tools = surface.names;
                    context.deferred_definitions = surface.deferred_definitions;
                }
                Err(error) => {
                    failure = Some(("tool_composition_failed".to_string(), error, false));
                    break;
                }
            }
            let structured = is_structured_capability(&context.capability);
            let call_id = new_id("llm");
            let stage = context.emitter.stage.clone();
            let stream_metadata = json!({
                "call_id": call_id,
                "phase": stage,
                "label": if round == 0 { "理解问题" } else { "继续推理" },
                "call_kind": "agent_loop_round",
                "trace_id": call_id,
                "trace_role": "response",
                "trace_group": "llm",
                "trace_kind": "llm_chunk",
                "round": round + 1
            });
            let event_log = &mut context.events;
            let emitter = context.emitter.clone();
            let emit_error = Mutex::new(None::<String>);
            let chunk_handler = |chunk: LlmChunk| {
                if emit_error.lock().is_some() {
                    return;
                }
                let result = match chunk {
                    LlmChunk::Content(text) if !structured && !text.is_empty() => {
                        emitter.emit("content", text, stream_metadata.clone())
                    }
                    LlmChunk::Thinking(text) if !text.is_empty() => {
                        let mut metadata = stream_metadata.clone();
                        metadata["trace_kind"] = Value::String("llm_reasoning".to_string());
                        emitter.emit("thinking", text, metadata)
                    }
                    _ => return,
                };
                match result {
                    Ok(event) => event_log.push(event),
                    Err(error) => *emit_error.lock() = Some(error),
                }
            };
            let tool_choice = if context.capability == "ask_questions" && round == 0 {
                Some("ask_user")
            } else {
                None
            };
            let definitions = if final_round {
                Vec::new()
            } else {
                tools::definitions(
                    &context.capability,
                    &context.enabled_tools,
                    Some(&context.request),
                    &context.deferred_definitions,
                )
            };
            let response = llm::stream_completion(
                &context.state.client,
                &context.llm,
                &context.provider_messages,
                &definitions,
                tool_choice,
                &context.cancel,
                chunk_handler,
            )
            .await;

            if let Some(error) = emit_error.lock().take() {
                failure = Some(("event_persist_failed".to_string(), error, false));
                break;
            }

            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    if context.cancel.is_cancelled() {
                        status = "cancelled";
                        failure = Some(("cancelled".to_string(), error, false));
                    } else {
                        status = "failed";
                        failure = Some(("provider_error".to_string(), error, true));
                    }
                    break;
                }
            };
            usage.accumulate(&response.usage);
            calls += 1;
            final_content = response.content.trim().to_string();
            let output_truncated = response.output_truncated();

            if response.tool_calls.is_empty() {
                if !output_truncated {
                    final_content = response.content.trim().to_string();
                    break;
                }
                if document_requested {
                    final_content = response.content.clone();
                    document_writer_needed = true;
                } else if structured {
                    // 结构化能力的正文可能是待解析 JSON，不能把多段文本直接拼接。
                    failure = Some((
                        "model_output_limit".to_string(),
                        "模型输出达到单次上限，结构化结果无法安全续写；请提高回答预算或缩小问题范围。"
                            .to_string(),
                        true,
                    ));
                } else {
                    final_content = response.content;
                    if let Err(error) =
                        continue_text_response(context, &mut final_content, &mut usage, &mut calls)
                            .await
                    {
                        failure = Some(("model_output_limit".to_string(), error, true));
                    }
                    final_content = final_content.trim().to_string();
                }
                break;
            }
            if final_round {
                failure = Some((
                    "tool_round_limit".to_string(),
                    "工具调用已达到上限，但模型仍未生成最终回答。请重试或缩小问题范围。"
                        .to_string(),
                    true,
                ));
                break;
            }

            let tool_calls = response
                .tool_calls
                .into_iter()
                .take(MAX_PARALLEL_TOOLS)
                .collect::<Vec<_>>();
            context.provider_messages.push(json!({
                "role": "assistant",
                "content": response.content,
                "tool_calls": tool_calls.iter().map(|call| json!({
                    "id": call.id,
                    "type": "function",
                    "function": {
                        "name": call.name,
                        "arguments": call.arguments.to_string()
                    }
                })).collect::<Vec<_>>()
            }));

            let mut terminal_tool = false;
            for tool_call in tool_calls {
                if context.cancel.is_cancelled() {
                    break;
                }
                if tool_call.name == "ask_user"
                    && tool_call.arguments_error.is_none()
                    && !output_truncated
                {
                    let reply = match pause_for_user(context, &tool_call).await {
                        Ok(reply) => reply,
                        Err(error) => {
                            if context.cancel.is_cancelled() {
                                status = "cancelled";
                                failure = Some(("cancelled".to_string(), error, false));
                            } else {
                                status = "failed";
                                failure = Some(("input_wait_failed".to_string(), error, true));
                            }
                            break;
                        }
                    };
                    context.provider_messages.push(json!({
                        "role": "tool",
                        "tool_call_id": tool_call.id,
                        "name": tool_call.name,
                        "content": format_user_reply(&reply)
                    }));
                    continue;
                }
                let outcome = if document_requested && tool_call.name == "write_note" {
                    document_writer_needed = true;
                    document_title = tool_call
                        .arguments
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|title| !title.trim().is_empty())
                        .map(|title| title.chars().take(160).collect());
                    tools::ToolOutcome::success(
                        if tool_call.arguments_error.is_some() || output_truncated {
                            "正文工具参数不完整，未写入残缺文档。已转入独立 Markdown 写作，请勿重复提交长 JSON。"
                        } else {
                            "已接收文档标题；正文将由独立 Markdown 写作阶段生成，完整后才保存。此时尚未创建文档。"
                        },
                        json!({"document_pending": true}),
                    )
                } else if tool_call.arguments_error.is_some() || output_truncated {
                    invalid_tool_attempts += 1;
                    let error = if output_truncated {
                        "模型输出达到单次上限，工具参数可能被截断，未执行工具。请缩短参数。"
                            .to_string()
                    } else {
                        tool_call.arguments_error.clone().unwrap_or_default()
                    };
                    if invalid_tool_attempts >= 2 {
                        failure = Some(("invalid_tool_arguments".to_string(), error.clone(), true));
                    }
                    tools::ToolOutcome::failure(error)
                } else {
                    tools::execute_with_runtime(
                        &tool_call.name,
                        &tool_call.arguments,
                        tools::ToolRuntime {
                            state: &context.state,
                            request: Some(&context.request),
                            llm: Some(&context.llm),
                            cancel: Some(&context.cancel),
                            turn_id: &context.turn_id,
                            session_id: &context.session_id,
                            language: &context.language,
                            source_index: Some(&context.source_index),
                        },
                    )
                    .await
                };
                if let Err(error) = emit_tool_events(context, &tool_call, &outcome) {
                    status = "failed";
                    failure = Some(("event_persist_failed".to_string(), error, false));
                    break;
                }
                if outcome.success && tool_call.name == "reading_switch_tab" {
                    if let Some((material_id, revision)) =
                        apply_reading_switch(&mut context.request, &outcome.metadata)
                    {
                        if let Err(error) = context.state.database.update_session_preferences(
                            &context.session_id,
                            &json!({
                                "reading_material_id": material_id,
                                "reading_material_revision": revision
                            }),
                        ) {
                            tracing::warn!(
                                session_id = %context.session_id,
                                error = %error,
                                "无法更新阅读会话的当前材料偏好"
                            );
                        }
                    }
                }
                collect_tool_sources(context, &outcome.metadata);
                collect_tool_attachments(context, &outcome.metadata);
                context.provider_messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_call.id,
                    "name": tool_call.name,
                    "content": outcome.content
                }));
                if outcome.terminate_turn {
                    if final_content.is_empty() && outcome.success {
                        final_content = outcome.content.clone();
                    }
                    terminal_tool = true;
                    break;
                }
            }
            if failure.is_some() || terminal_tool || document_writer_needed {
                if document_writer_needed {
                    // 工具前的说明和旧 JSON 正文不是成品，独立写作从原始要求与已读材料重新开始。
                    final_content.clear();
                }
                break;
            }
        }
    }

    if failure.is_none() && document_writer_needed && !context.cancel.is_cancelled() {
        if let Err(error) = write_document_body(
            context,
            document_title.as_deref(),
            &mut final_content,
            &mut usage,
            &mut calls,
        )
        .await
        {
            failure = Some(("document_generation_incomplete".to_string(), error, true));
        }
    }

    if context.cancel.is_cancelled() {
        status = "cancelled";
        failure = Some((
            "cancelled".to_string(),
            "回合已由用户取消。".to_string(),
            false,
        ));
    }

    if status == "completed" && failure.is_some() {
        status = "failed";
    }
    if status == "completed"
        && super::document_delivery::requested(&context.request, &context.capability)
        && !final_content.is_empty()
    {
        if let Err(error) = deliver_requested_document(context, &final_content).await {
            status = "failed";
            failure = Some(("document_delivery_failed".to_string(), error, true));
        }
    }
    if status == "completed"
        && final_content.is_empty()
        && context.capability_attachments.is_empty()
        && context.tool_attachments.is_empty()
        && context.capability_result.is_none()
    {
        status = "failed";
        failure = Some((
            "empty_response".to_string(),
            "模型没有返回可显示的内容。".to_string(),
            true,
        ));
    }

    let duration = start.elapsed().as_secs_f64();
    let mut usage_json = usage.summary_json(duration, calls);
    usage_json["provider"] = json!(context.llm.provider);
    usage_json["model"] = json!(context.llm.model);
    let mut assistant_content = final_content.clone();

    if status == "completed" {
        match finalize_capability(context, &final_content, &usage_json) {
            Ok((display, result_event, attachments)) => {
                assistant_content = display;
                if let Ok(event) = result_event {
                    context.events.push(event);
                }
                context.response_attachments = context.tool_attachments.clone();
                context.response_attachments.extend(attachments.into_iter());
                dedupe_attachments(&mut context.response_attachments);
            }
            Err(error) => {
                status = "failed";
                failure = Some(("invalid_result".to_string(), error, true));
            }
        }
    }

    if let Some((reason, message, retryable)) = &failure {
        tracing::warn!(
            turn_id = %context.turn_id,
            error_code = %reason,
            status,
            "回合未能正常完成"
        );
        if let Ok(event) = context.emitter.emit(
            "error",
            message,
            json!({
                "reason": reason,
                "error_code": reason,
                "retryable": retryable,
                "turn_terminal": status != "cancelled",
                "trace_kind": "error"
            }),
        ) {
            context.events.push(event);
        }
        if status != "cancelled" && assistant_content.is_empty() {
            assistant_content = message.clone();
        }
    }

    let assistant_message_id = context
        .state
        .database
        .add_message(crate::storage::NewMessage {
            session_id: &context.session_id,
            role: "assistant",
            content: &assistant_content,
            capability: Some(&context.capability),
            events: Value::Array(context.events.clone()),
            attachments: Value::Array(context.response_attachments.clone()),
            metadata: json!({
                "usage_summary": usage_json,
                "error_code": failure.as_ref().map(|item| item.0.clone())
            }),
            parent_message_id: context.user_message_id,
        })
        .ok();

    let mut done_metadata = json!({
        "status": status,
        "usage_summary": usage_json,
        "assistant_message_id": assistant_message_id,
        "user_message_id": context.user_message_id,
        "attachments": context.response_attachments
    });
    if let Some((reason, message, retryable)) = &failure {
        done_metadata["error_code"] = Value::String(reason.clone());
        done_metadata["error"] = Value::String(message.clone());
        done_metadata["retryable"] = Value::Bool(*retryable);
    }
    if let Ok(done) = context.emitter.emit("done", "", done_metadata) {
        context.events.push(done);
    }
    let failure_code = failure.as_ref().map(|item| item.0.as_str()).unwrap_or("");
    let retryable = failure.as_ref().map(|item| item.2).unwrap_or(false);
    let _ = context.state.database.update_turn_status(
        &context.turn_id,
        status,
        failure.as_ref().map(|item| item.1.as_str()).unwrap_or(""),
        failure_code,
        retryable,
    );
    finish_stage(context, status);
    publish_session_meta(context);
    context.state.finish_turn(&context.turn_id);
}

fn finish_stage(context: &TurnContext, status: &str) {
    let _ = context.emitter.emit(
        "stage_end",
        "",
        json!({"trace_kind": "stage", "stage": context.emitter.stage, "status": status}),
    );
}

fn publish_session_meta(context: &TurnContext) {
    if let Ok(Some(session)) = context.state.database.get_session_meta(&context.session_id) {
        let _ = context.emitter.emit(
            "session_meta",
            "",
            json!({
                "title": session.get("title").cloned().unwrap_or(Value::Null),
                "session_id": context.session_id
            }),
        );
    }
}

async fn finish_without_events(context: &TurnContext, error: Result<(), String>) {
    let message = error
        .err()
        .unwrap_or_else(|| "无法写入回合事件。".to_string());
    let _ = context.state.database.update_turn_status(
        &context.turn_id,
        "failed",
        &message,
        "event_persist_failed",
        false,
    );
    context.state.finish_turn(&context.turn_id);
}

fn drain_queued_input(context: &mut TurnContext) {
    while let Ok(input) = context.input.try_recv() {
        if input.get("kind").and_then(Value::as_str) == Some("user_input") {
            let content = input
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !content.is_empty() {
                context.provider_messages.push(json!({
                    "role": "user",
                    "content": content
                }));
                if let Ok(event) = context.emitter.emit(
                    "progress",
                    "已收到回合中的补充输入。",
                    json!({"trace_kind": "user_input"}),
                ) {
                    context.events.push(event);
                }
            }
        }
    }
}

async fn pause_for_user(context: &mut TurnContext, call: &llm::ToolCall) -> Result<Value, String> {
    let call_id = call.id.clone();
    context.pending_ask_user_call = Some(call_id.clone());
    let tool_call_event = context.emitter.emit(
        "tool_call",
        "ask_user",
        json!({
            "args": call.arguments,
            "tool_name": "ask_user",
            "tool_call_id": call_id,
            "call_id": call_id,
            "phase": context.emitter.stage,
            "label": "向用户提问",
            "call_kind": "ask_user",
            "trace_id": call_id,
            "trace_role": "tool",
            "trace_group": "tool_call",
            "trace_kind": "tool_call",
            "call_state": "running"
        }),
    )?;
    context.events.push(tool_call_event);

    let questions = call
        .arguments
        .get("questions")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let tool_result_event = context.emitter.emit(
        "tool_result",
        "等待用户回答。",
        json!({
            "tool": "ask_user",
            "tool_name": "ask_user",
            "tool_call_id": call_id,
            "call_id": call_id,
            "phase": context.emitter.stage,
            "label": "用户回答",
            "call_kind": "ask_user",
            "trace_id": call_id,
            "trace_role": "tool",
            "trace_group": "tool_call",
            "trace_kind": "tool_result",
            "call_state": "complete",
            "tool_metadata": {
                "ask_user": {
                    "intro": call.arguments.get("intro").cloned().unwrap_or(Value::Null),
                    "questions": questions
                }
            }
        }),
    )?;
    context.events.push(tool_result_event);
    let wait_event = context.emitter.emit(
        "wait_for_input",
        call.arguments
            .get("intro")
            .and_then(Value::as_str)
            .unwrap_or("请回答下面的问题后继续。"),
        json!({
            "tool_call_id": call_id,
            "questions": questions,
            "ask_user": call.arguments
        }),
    )?;
    context.events.push(wait_event);

    context
        .state
        .database
        .update_turn_status(&context.turn_id, "waiting_input", "", "", false)?;
    context.state.database.put_resource(
        "pending_input",
        &context.turn_id,
        &json!({
            "session_id": context.session_id,
            "turn_id": context.turn_id,
            "capability": context.capability,
            "language": context.language,
            "request": context.request,
            "user_message_id": context.user_message_id,
            "provider_messages": context.provider_messages,
            "user_enabled_tools": context.user_enabled_tools,
            "source_index": context.source_index,
            "ask_user_call_id": call_id
        }),
    )?;

    loop {
        let input = tokio::select! {
            _ = context.cancel.cancelled() => {
                return Err("回合已取消。".to_string());
            }
            input = context.input.recv() => {
                input.ok_or_else(|| "用户输入通道已关闭。".to_string())?
            }
        };
        match input.get("kind").and_then(Value::as_str) {
            Some("user_input") => {
                let content = input
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if !content.is_empty() {
                    context.provider_messages.push(json!({
                        "role": "user",
                        "content": content
                    }));
                }
            }
            Some("user_reply") => {
                let resolved = context.emitter.emit(
                    "progress",
                    "已收到用户回答，继续处理。",
                    json!({
                        "trace_kind": "user_reply",
                        "ask_user_resolved": true,
                        "ask_user_tool_call_id": call_id
                    }),
                )?;
                context.events.push(resolved);
                context.pending_ask_user_call = None;
                context
                    .state
                    .database
                    .delete_resource("pending_input", &context.turn_id)?;
                context.state.database.update_turn_status(
                    &context.turn_id,
                    "running",
                    "",
                    "",
                    false,
                )?;
                return Ok(input);
            }
            _ => {}
        }
    }
}

async fn write_document_body(
    context: &mut TurnContext,
    title: Option<&str>,
    content: &mut String,
    usage: &mut LlmUsage,
    calls: &mut u64,
) -> Result<(), String> {
    let mut messages = context.provider_messages.clone();
    // 损坏的工具参数只保留诊断，不把残缺的整篇正文再次回灌给写作模型。
    for message in &mut messages {
        if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                if call.pointer("/function/name").and_then(Value::as_str) == Some("write_note") {
                    call["function"]["arguments"] = json!(serde_json::to_string(
                        &json!({"title": title.unwrap_or("文档")})
                    )
                    .unwrap_or_default());
                }
            }
        }
    }
    messages.push(json!({
        "role": "system",
        "content": format!("现在生成用户要求的完整文档，标题参考：{}。只输出纯 Markdown 正文，不要输出 JSON、工具调用、测试文字或保存成功的宣称。严格覆盖用户完整提纲，保留已核实来源与页码，资料缺失处明确说明。无需压缩成摘要。正文会由客户端保存，不需要调用工具。若单次输出达到上限，客户端会请求从断点续写。", title.unwrap_or("依照用户要求确定标题"))
    }));
    for part in 0..MAX_RESPONSE_CONTINUATIONS {
        if context.cancel.is_cancelled() {
            return Err("文档生成已取消，未保存未完成的文档。".to_string());
        }
        let mut current = messages.clone();
        if !content.is_empty() {
            current.push(json!({"role": "assistant", "content": content}));
            current.push(json!({"role": "system", "content": "上一段因输出上限中断。请从最后一个字符后直接继续，只输出剩余 Markdown。不要重复标题、前文、引言或续写说明；先补全未完的句子、公式或代码块，再完成尚未覆盖的提纲。"}));
        }
        let call_id = new_id("document");
        let emitter = context.emitter.with_stage("responding");
        let event_log = &mut context.events;
        let emit_error = Mutex::new(None::<String>);
        let response = llm::stream_completion(
            &context.state.client,
            &context.llm,
            &current,
            &[],
            None,
            &context.cancel,
            |chunk| {
                if emit_error.lock().is_some() {
                    return;
                }
                let (kind, text) = match chunk {
                    LlmChunk::Content(text) => ("content", text),
                    LlmChunk::Thinking(text) => ("thinking", text),
                    _ => return,
                };
                if text.is_empty() {
                    return;
                }
                match emitter.emit(kind, text, json!({
                    "call_id": call_id, "phase": "responding", "label": "文档写作",
                    "call_kind": "document_writing", "trace_id": call_id,
                    "trace_role": "response", "trace_group": "llm",
                    "trace_kind": if kind == "thinking" { "llm_reasoning" } else { "llm_chunk" },
                    "part": part + 1
                })) {
                    Ok(event) => event_log.push(event),
                    Err(error) => *emit_error.lock() = Some(error),
                }
            },
        )
        .await;
        if let Some(error) = emit_error.lock().take() {
            return Err(error);
        }
        let response = response?;
        usage.accumulate(&response.usage);
        *calls += 1;
        if !response.tool_calls.is_empty() {
            return Err("文档写作阶段仍收到工具调用，未保存未完成的文档。".to_string());
        }
        if !super::document_delivery::append_part(content, &response.content) {
            return Err(
                "文档续写未产生新正文，已停止重复请求；未完成的正文保留在聊天中。".to_string(),
            );
        }
        if content.chars().count() > MAX_RESPONSE_CHARS {
            return Err("文档超过 200000 字符，未保存；请拆分成多个文档。".to_string());
        }
        if matches!(
            response.finish_reason.as_deref(),
            Some("content_filter" | "refusal" | "incomplete")
        ) {
            return Err("模型未正常完成文档，未保存未完成的正文。".to_string());
        }
        if !response.output_truncated() {
            return Ok(());
        }
        let event = emitter.emit(
            "progress",
            "文档达到单次输出上限，正在从断点续写。",
            json!({"trace_kind": "document_continuation", "part": part + 1}),
        )?;
        context.events.push(event);
    }
    Err(format!("文档连续 {MAX_RESPONSE_CONTINUATIONS} 段仍未完成，已停止自动续写，未保存残缺文档；请拆分提纲后重试。"))
}

/// 将普通回答的长度截断转换为同一回合内的受限续写。
/// 首段已经通过主循环实时发送；后续段只发送新增文本，并在最终回合消息中
/// 合并为一个完整正文。达到安全上限、取消或连续无进展时才会失败。
async fn continue_text_response(
    context: &mut TurnContext,
    content: &mut String,
    usage: &mut LlmUsage,
    calls: &mut u64,
) -> Result<(), String> {
    let base_messages = context.provider_messages.clone();
    if content.chars().count() >= MAX_RESPONSE_CHARS {
        return Err(format!(
            "回答已达到 {MAX_RESPONSE_CHARS} 字符，已停止自动续写；请分段提问。"
        ));
    }
    for part in 0..MAX_RESPONSE_CONTINUATIONS {
        if context.cancel.is_cancelled() {
            return Err("回合已由用户取消。".to_string());
        }
        let event = context.emitter.emit(
            "progress",
            "回答达到单次输出上限，正在从断点继续生成。",
            json!({
                "trace_kind": "response_continuation",
                "part": part + 1,
                "continuation_limit": MAX_RESPONSE_CONTINUATIONS
            }),
        )?;
        context.events.push(event);
        let mut messages = base_messages.clone();
        if !content.is_empty() {
            messages.push(json!({"role": "assistant", "content": content}));
        }
        messages.push(json!({
            "role": "system",
            "content": "上一段因模型输出上限中断。请从最后一个字符后直接继续，只输出尚未完成的回答，不要重复前文、标题、引言或续写说明；先补全未完的句子、列表、公式或代码块，再完成剩余要求。若内容已经完整，请只输出一个简短的结束句。"
        }));
        let call_id = new_id("continuation");
        let emitter = context.emitter.with_stage("responding");
        let previous_length = content.len();
        let mut content_chars = content.chars().count();
        let mut continuation = super::document_delivery::ContinuationText::new(content);
        let request_cancel = context.cancel.child_token();
        let mut emit_error = None;
        let event_log = &mut context.events;
        let mut emit_chunk = |kind: &str, text: &str| -> Result<(), String> {
            let end = if kind == "content" {
                text.char_indices()
                    .nth(MAX_RESPONSE_CHARS.saturating_sub(content_chars))
                    .map(|(index, _)| index)
                    .unwrap_or(text.len())
            } else {
                text.len()
            };
            let visible = &text[..end];
            if !visible.is_empty() {
                let event = emitter.emit(kind, visible, json!({
                    "call_id": call_id,
                    "phase": "responding",
                    "label": "继续生成",
                    "call_kind": "response_continuation",
                    "trace_id": call_id,
                    "trace_role": "response",
                    "trace_group": "llm",
                    "trace_kind": if kind == "thinking" { "llm_reasoning" } else { "llm_chunk" },
                    "part": part + 1
                }))?;
                event_log.push(event);
                if kind == "content" {
                    content.push_str(visible);
                    content_chars += visible.chars().count();
                }
            }
            if end < text.len() {
                return Err(format!(
                    "回答超过 {MAX_RESPONSE_CHARS} 字符，已停止自动续写；当前正文已保留。"
                ));
            }
            Ok(())
        };
        let response = llm::stream_completion(
            &context.state.client,
            &context.llm,
            &messages,
            &[],
            None,
            &request_cancel,
            |chunk| {
                if emit_error.is_some() {
                    return;
                }
                let (kind, text) = match chunk {
                    LlmChunk::Content(text) => ("content", continuation.push(&text, false)),
                    LlmChunk::Thinking(text) => ("thinking", text),
                    _ => return,
                };
                if let Err(error) = emit_chunk(kind, &text) {
                    emit_error = Some(error);
                    request_cancel.cancel();
                }
            },
        )
        .await;
        // 取消或网络中断时也保留已收到的正文，不丢弃当前续写段。
        if emit_error.is_none() {
            if let Err(error) = emit_chunk("content", &continuation.push("", true)) {
                emit_error = Some(error);
            }
        }
        drop(emit_chunk);
        if let Some(error) = emit_error {
            return Err(error);
        }
        let response = response?;
        usage.accumulate(&response.usage);
        *calls += 1;
        if !response.tool_calls.is_empty() {
            return Err(
                "模型在回答续写阶段返回了工具调用，已停止以避免执行不完整参数。".to_string(),
            );
        }
        if content.len() == previous_length {
            return Err("模型续写未产生新内容，已停止重复请求；当前已生成内容仍保留。".to_string());
        }
        if matches!(
            response.finish_reason.as_deref(),
            Some("content_filter" | "refusal")
        ) {
            return Err("模型未正常完成回答，已停止自动续写。".to_string());
        }
        if !response.output_truncated() {
            return Ok(());
        }
    }
    Err(format!(
        "回答连续 {MAX_RESPONSE_CONTINUATIONS} 段仍未完成，已安全停止；请将任务拆分后重试。"
    ))
}
async fn deliver_requested_document(
    context: &mut TurnContext,
    content: &str,
) -> Result<(), String> {
    let note_results = context
        .events
        .iter()
        .filter(|event| {
            event["type"] == "tool_result" && event["metadata"]["tool_name"] == "write_note"
        })
        .collect::<Vec<_>>();
    if note_results.iter().any(|event| {
        event["metadata"]["call_state"] == "complete"
            && event
                .pointer("/metadata/tool_metadata/page/id")
                .and_then(Value::as_str)
                .is_some()
    }) {
        return Ok(());
    }
    if note_results.iter().any(|event| {
        event["metadata"]["call_state"] == "error"
            && event["metadata"]["tool_metadata"]["kind"] != "argument_error"
    }) {
        return Err("文档保存失败，请查看工具错误后重试；聊天正文仍然保留。".to_string());
    }
    let call = llm::ToolCall {
        id: format!("document-delivery-{}", context.turn_id),
        name: "write_note".to_string(),
        arguments_error: None,
        arguments: json!({
            "title": super::document_delivery::title(content),
            "content": content
        }),
    };
    let outcome = tools::execute_with_runtime(
        &call.name,
        &call.arguments,
        tools::ToolRuntime {
            state: &context.state,
            request: Some(&context.request),
            llm: Some(&context.llm),
            cancel: Some(&context.cancel),
            turn_id: &context.turn_id,
            session_id: &context.session_id,
            language: &context.language,
            source_index: Some(&context.source_index),
        },
    )
    .await;
    emit_tool_events(context, &call, &outcome)?;
    if !outcome.success {
        return Err(outcome.content);
    }
    collect_tool_attachments(context, &outcome.metadata);
    Ok(())
}

fn emit_tool_events(
    context: &mut TurnContext,
    call: &llm::ToolCall,
    outcome: &tools::ToolOutcome,
) -> Result<(), String> {
    let call_id = call.id.clone();
    let mut call_metadata = json!({
        "args": call.arguments,
        "tool_name": call.name,
        "tool_call_id": call_id,
        "call_id": call_id,
        "phase": context.emitter.stage,
        "label": call.name,
        "call_kind": format!("tool_{}", call.name),
        "trace_id": call_id,
        "trace_role": "tool",
        "trace_group": "tool_call",
        "trace_kind": "tool_call",
        "call_state": "running",
        "tool_source": "builtin"
    });
    if let Some(provider) = outcome.metadata.get("provider").and_then(Value::as_str) {
        call_metadata["tool_provider"] = Value::String(provider.to_string());
    }
    let call_event = context
        .emitter
        .emit("tool_call", call.name.clone(), call_metadata)?;
    context.events.push(call_event);

    let result_event = context.emitter.emit(
        "tool_result",
        outcome.content.clone(),
        json!({
            "tool": call.name,
            "tool_name": call.name,
            "tool_call_id": call_id,
            "call_id": call_id,
            "phase": context.emitter.stage,
            "label": call.name,
            "call_kind": format!("tool_{}", call.name),
            "trace_id": call_id,
            "trace_role": "tool",
            "trace_group": "tool_call",
            "trace_kind": "tool_result",
            "call_state": if outcome.success { "complete" } else { "error" },
            "result_text": outcome.content,
            "tool_metadata": outcome.metadata,
            "tool_source": "builtin"
        }),
    )?;
    context.events.push(result_event);
    Ok(())
}

fn collect_tool_sources(context: &mut TurnContext, metadata: &Value) {
    let mut discovered = Vec::new();
    if let Some(sources) = metadata.get("sources").and_then(Value::as_array) {
        discovered.extend(sources.iter().cloned());
    }
    if let Some(results) = metadata.get("results").and_then(Value::as_array) {
        for item in results {
            if item.get("url").and_then(Value::as_str).is_some() {
                discovered.push(item.clone());
            }
        }
    }
    if discovered.is_empty() {
        return;
    }
    let mut seen = context
        .sources
        .iter()
        .filter_map(|item| item.get("url").and_then(Value::as_str).map(str::to_string))
        .collect::<BTreeSet<_>>();
    discovered.retain(|item| {
        item.get("url")
            .and_then(Value::as_str)
            .map(|url| seen.insert(url.to_string()))
            .unwrap_or(false)
    });
    if discovered.is_empty() {
        return;
    }
    context.sources.extend(discovered.clone());
    if let Ok(event) = context.emitter.emit(
        "sources",
        "",
        json!({
            "sources": discovered,
            "trace_kind": "sources"
        }),
    ) {
        context.events.push(event);
    }
}

fn collect_tool_attachments(context: &mut TurnContext, metadata: &Value) {
    let mut discovered = Vec::new();
    for key in ["artifacts", "workspace_items"] {
        for item in metadata
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if item.get("url").is_none()
                && item.get("relative_path").is_none()
                && item.get("path").is_none()
            {
                continue;
            }
            let mut normalized = item.clone();
            if normalized.get("relative_path").is_none() {
                if let Some(path) = normalized.get("path").and_then(Value::as_str) {
                    normalized["relative_path"] = Value::String(path.to_string());
                }
            }
            if normalized.get("type").is_none() {
                let mime = normalized
                    .get("mime_type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                normalized["type"] = Value::String(if mime.starts_with("image/") {
                    "image".to_string()
                } else if mime.starts_with("video/") {
                    "video".to_string()
                } else {
                    "document".to_string()
                });
            }
            discovered.push(normalized);
        }
    }
    let mut seen = context
        .tool_attachments
        .iter()
        .filter_map(attachment_identity)
        .collect::<BTreeSet<_>>();
    discovered.retain(|item| {
        attachment_identity(item)
            .map(|identity| seen.insert(identity))
            .unwrap_or(false)
    });
    if discovered.is_empty() {
        return;
    }
    context.tool_attachments.extend(discovered.clone());
    if let Ok(event) = context.emitter.emit(
        "workspace_items",
        "",
        json!({
            "items": discovered,
            "trace_kind": "workspace_items"
        }),
    ) {
        context.events.push(event);
    }
}

fn dedupe_attachments(attachments: &mut Vec<Value>) {
    let mut seen = BTreeSet::new();
    attachments.retain(|item| {
        attachment_identity(item)
            .map(|identity| seen.insert(identity))
            .unwrap_or(false)
    });
}

fn attachment_identity(item: &Value) -> Option<String> {
    ["relative_path", "path", "url", "filename"]
        .iter()
        .find_map(|key| {
            item.get(*key)
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(|value| {
                    format!(
                        "{}:{value}",
                        item.get("type").and_then(Value::as_str).unwrap_or("file")
                    )
                })
        })
}

fn finalize_capability(
    context: &TurnContext,
    raw: &str,
    usage: &Value,
) -> Result<(String, Result<Value, String>, Vec<Value>), String> {
    match context.capability.as_str() {
        "deep_question" => finalize_question(context, raw, usage),
        "visualize" => finalize_visualize(context, raw, usage),
        "math_animator" => finalize_math_animator(context, raw, usage),
        "video_lesson" => finalize_video_lesson(context, raw, usage),
        "deep_research" => {
            let event = context.emitter.emit(
                "result",
                "",
                json!({
                    "response": raw,
                    "artifacts": context.tool_attachments,
                    "workspace_items": context.tool_attachments,
                    "metadata": {
                        "mode": "agentic_research",
                        "usage_summary": usage
                    }
                }),
            )?;
            Ok((raw.to_string(), Ok(event), Vec::new()))
        }
        "audio_overview" => {
            let mut payload = context
                .capability_result
                .clone()
                .ok_or_else(|| "音频概览结果没有生成。".to_string())?;
            payload["metadata"]["usage_summary"] = usage.clone();
            let display = context.emitter.emit(
                "content",
                raw,
                json!({
                    "call_kind": "llm_final_response",
                    "trace_kind": "llm_output"
                }),
            )?;
            let _ = display;
            let event = context.emitter.emit("result", "", payload)?;
            Ok((
                raw.to_string(),
                Ok(event),
                context.capability_attachments.clone(),
            ))
        }
        _ => {
            let mut payload = context
                .capability_result
                .clone()
                .unwrap_or_else(|| json!({}));
            if !payload.is_object() {
                payload = json!({});
            }
            if payload.get("response").is_none() {
                payload["response"] = Value::String(raw.to_string());
            }
            if payload.get("artifacts").is_none() {
                payload["artifacts"] = Value::Array(context.tool_attachments.clone());
            }
            if payload.get("workspace_items").is_none() {
                payload["workspace_items"] = Value::Array(context.tool_attachments.clone());
            }
            let metadata = payload
                .get_mut("metadata")
                .and_then(Value::as_object_mut)
                .map(|metadata| {
                    metadata
                        .entry("usage_summary")
                        .or_insert_with(|| usage.clone());
                });
            if metadata.is_none() {
                payload["metadata"] = json!({"usage_summary": usage});
            }
            let event = context.emitter.emit("result", "", payload)?;
            Ok((
                raw.to_string(),
                Ok(event),
                context.capability_attachments.clone(),
            ))
        }
    }
}

fn finalize_question(
    context: &TurnContext,
    raw: &str,
    usage: &Value,
) -> Result<(String, Result<Value, String>, Vec<Value>), String> {
    let parsed = parse_json_object(raw).ok_or_else(|| {
        "测验生成结果不是合法 JSON。请重试；模型必须只输出题目 JSON 对象。".to_string()
    })?;
    let questions = parsed
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if questions.is_empty() {
        return Err("测验生成结果中没有题目。".to_string());
    }
    let intro = parsed
        .get("intro")
        .and_then(Value::as_str)
        .unwrap_or("测验已生成。")
        .to_string();
    let total = questions.len();
    let mut results = Vec::with_capacity(total);
    for (index, mut question) in questions.into_iter().enumerate() {
        if question.get("question_id").is_none() {
            question["question_id"] = Value::String(format!("q_{}", index + 1));
        }
        let event = context.emitter.emit(
            "content",
            question
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or(""),
            json!({
                "call_id": format!("{}-quiz-{}", context.turn_id, index + 1),
                "call_kind": "quiz_question_emitted",
                "trace_role": "quiz_question",
                "trace_group": "quizzing",
                "trace_kind": "quiz_question",
                "question_index": index,
                "total_questions": total,
                "qa_pair": question
            }),
        )?;
        let _ = event;
        results.push(json!({"qa_pair": question}));
    }
    let display_event = context.emitter.emit(
        "content",
        intro.clone(),
        json!({
            "call_kind": "llm_final_response",
            "trace_kind": "llm_output"
        }),
    )?;
    let result = context.emitter.emit(
        "result",
        "",
        json!({
            "response": intro,
            "metadata": {
                "summary": {
                    "results": results,
                    "num_questions": total
                },
                "usage_summary": usage
            }
        }),
    )?;
    let _ = display_event;
    Ok((intro, Ok(result), Vec::new()))
}

fn finalize_visualize(
    context: &TurnContext,
    raw: &str,
    usage: &Value,
) -> Result<(String, Result<Value, String>, Vec<Value>), String> {
    let parsed = parse_json_object(raw).ok_or_else(|| {
        "可视化结果不是合法 JSON。请重试并要求模型只输出单个 JSON 对象。".to_string()
    })?;
    let render_type = parsed
        .get("render_type")
        .and_then(Value::as_str)
        .unwrap_or("html");
    let code = parsed
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| parsed.pointer("/payload/data").and_then(Value::as_str))
        .unwrap_or("");
    if code.trim().is_empty() {
        return Err("可视化结果缺少代码或数据载荷。".to_string());
    }
    let response = parsed
        .get("response")
        .and_then(Value::as_str)
        .unwrap_or("可视化已生成。")
        .to_string();
    let language = parsed
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or(match render_type {
            "svg" => "svg",
            "chartjs" => "json",
            "mermaid" | "mindmap" => "mermaid",
            _ => "html",
        });
    let display = context.emitter.emit(
        "content",
        response.clone(),
        json!({
            "call_kind": "llm_final_response",
            "trace_kind": "llm_output"
        }),
    )?;
    let title = parsed
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("可视化");
    let description = parsed
        .get("description")
        .or_else(|| parsed.pointer("/analysis/description"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let alt_text = parsed
        .get("alt_text")
        .and_then(Value::as_str)
        .unwrap_or(title);
    let result = context.emitter.emit(
        "result",
        "",
        json!({
            "schema_version": "deeptutor.visualization/1",
            "response": response,
            "render_type": render_type,
            "renderer": {
                "id": render_type,
                "version": "1.0.0",
                "target": "native",
                "native_renderer": if render_type == "mindmap" { "mermaid" } else { render_type },
                "entry_url": ""
            },
            "payload": {
                "format": language,
                "data": code
            },
            "presentation": {
                "title": title,
                "description": description,
                "alt_text": alt_text,
                "aspect_ratio": ""
            },
            "interaction": {"events": []},
            "code": {"language": language, "content": code},
            "analysis": parsed.get("analysis").cloned().unwrap_or_else(|| json!({
                "render_type": render_type,
                "description": description,
                "visual_elements": []
            })),
            "review": {
                "changed": false,
                "review_notes": "Rust 原生输出已通过结构校验。"
            },
            "metadata": {"usage_summary": usage}
        }),
    )?;
    let _ = display;
    Ok((response, Ok(result), Vec::new()))
}

fn finalize_math_animator(
    context: &TurnContext,
    raw: &str,
    usage: &Value,
) -> Result<(String, Result<Value, String>, Vec<Value>), String> {
    let parsed = parse_json_object(raw).ok_or_else(|| "数学动画结果不是合法 JSON。".to_string())?;
    let response = parsed
        .get("response")
        .and_then(Value::as_str)
        .unwrap_or("数学动画已生成。")
        .to_string();
    let title = parsed
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("数学动画");
    let svg = parsed
        .get("svg")
        .and_then(Value::as_str)
        .or_else(|| parsed.get("html").and_then(Value::as_str))
        .unwrap_or("");
    if svg.trim().is_empty() {
        return Err("数学动画结果缺少 SVG。".to_string());
    }
    let filename = format!("{}.svg", safe_filename(&context.turn_id));
    let relative = write_output(&context.state, "math", &filename, svg.as_bytes())?;
    let artifact = json!({
        "type": "image",
        "url": format!("/files/outputs/{relative}"),
        "filename": filename,
        "content_type": "image/svg+xml",
        "label": title
    });
    let summary_text = parsed
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or(&response);
    let display = context.emitter.emit(
        "content",
        summary_text.to_string(),
        json!({
            "call_kind": "llm_final_response",
            "trace_kind": "llm_output"
        }),
    )?;
    let result = context.emitter.emit(
        "result",
        "",
        json!({
            "response": response,
            "output_mode": "image",
            "summary": {
                "summary_text": summary_text,
                "user_request": context.request.get("content"),
                "generated_output": title,
                "key_points": parsed.get("key_points").cloned().unwrap_or_else(|| json!([]))
            },
            "code": {"language": "svg", "content": svg},
            "artifacts": [artifact],
            "timings": {},
            "render": {
                "quality": "portable",
                "retry_attempts": 0,
                "retry_history": []
            },
            "metadata": {"usage_summary": usage}
        }),
    )?;
    let _ = display;
    Ok((
        response,
        Ok(result),
        vec![json!({
            "type": "image",
            "url": format!("/files/outputs/{relative}"),
            "filename": filename,
            "generated": true
        })],
    ))
}

fn finalize_video_lesson(
    context: &TurnContext,
    raw: &str,
    usage: &Value,
) -> Result<(String, Result<Value, String>, Vec<Value>), String> {
    let parsed = parse_json_object(raw).ok_or_else(|| "视频课件结果不是合法 JSON。".to_string())?;
    let response = parsed
        .get("response")
        .and_then(Value::as_str)
        .unwrap_or("视频课件已生成。")
        .to_string();
    let title = parsed
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("视频课件");
    let html = parsed.get("html").and_then(Value::as_str).unwrap_or("");
    if html.trim().is_empty() {
        return Err("视频课件结果缺少 HTML。".to_string());
    }
    let filename = format!("{}.html", safe_filename(&context.turn_id));
    let relative = write_output(&context.state, "lessons", &filename, html.as_bytes())?;
    let duration = parsed
        .get("duration_seconds")
        .and_then(Value::as_f64)
        .unwrap_or(60.0);
    let artifact = json!({
        "type": "html",
        "url": format!("/files/outputs/{relative}"),
        "filename": filename,
        "content_type": "text/html",
        "label": title
    });
    let display = context.emitter.emit(
        "content",
        response.clone(),
        json!({
            "call_kind": "llm_final_response",
            "trace_kind": "llm_output"
        }),
    )?;
    let result = context.emitter.emit(
        "result",
        "",
        json!({
            "response": response,
            "title": title,
            "artifacts": [artifact],
            "code": {"language": "html", "content": html},
            "render": {
                "attempts": [],
                "duration_seconds": duration,
                "narrated": true
            },
            "metadata": {"usage_summary": usage}
        }),
    )?;
    let _ = display;
    Ok((
        response,
        Ok(result),
        vec![json!({
            "type": "html",
            "url": format!("/files/outputs/{relative}"),
            "filename": filename,
            "generated": true
        })],
    ))
}

fn write_output(
    state: &AppState,
    category: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let directory = state.paths.outputs.join(category);
    std::fs::create_dir_all(&directory).map_err(|error| format!("无法创建输出目录：{error}"))?;
    let path = directory.join(safe_filename(filename));
    std::fs::write(&path, bytes)
        .map_err(|error| format!("无法写入生成文件 {}：{error}", path.display()))?;
    Ok(format!(
        "{category}/{}",
        path.file_name().unwrap_or_default().to_string_lossy()
    ))
}

fn ensure_session(
    state: &AppState,
    request: &Value,
    content: &str,
    capability: &str,
) -> Result<(String, bool), String> {
    if let Some(session_id) = non_empty(request, "session_id") {
        let Some(session) = state.database.get_session_meta(session_id)? else {
            return Err(format!("会话不存在：{session_id}"));
        };
        let requested_workspace = request
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let session_workspace = session
            .get("content_workspace_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if session_workspace != requested_workspace {
            return Err("该会话属于另一个工作区。".to_string());
        }
        return Ok((session_id.to_string(), false));
    }
    let session_id = new_id("session");
    let title = session_title(content);
    let preferences = json!({
        "capability": capability,
        "language": request.get("language").cloned().unwrap_or_else(|| Value::String("zh".into())),
        "workspace_id": request.get("workspace_id").cloned().unwrap_or(Value::Null),
        "workspace_mode": request.get("workspace_mode").cloned().unwrap_or(Value::Null)
    });
    let workspace_id = request
        .get("workspace_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    state
        .database
        .create_session(&session_id, &title, &preferences, workspace_id)?;
    Ok((session_id, true))
}

pub(super) async fn build_provider_messages(
    state: &AppState,
    request: &Value,
    session_id: &str,
    content: &str,
    language: &str,
    source_manifest: &str,
) -> Result<Vec<Value>, String> {
    let capability = normalize_capability(
        state,
        request
            .get("capability")
            .and_then(Value::as_str)
            .unwrap_or("chat"),
    );
    let mut system = prompts::system_prompt(&capability, language);
    if super::reading::is_reading_turn(request) && capability != "immersive_reading" {
        let playbook = prompts::reading_playbook(language);
        if !playbook.trim().is_empty() {
            system.push_str("\n\n");
            system.push_str(playbook.trim());
        }
    }
    if let Some(custom_prompt) = non_empty(request, "system_prompt") {
        system = format!("{custom_prompt}\n\n{system}");
    }
    if super::document_delivery::requested(request, &capability) {
        system.push_str("\n\n本轮用户明确要求创建文档。先核实资料，准备完成后调用 write_note，只传 title，不要把正文塞入 JSON，不要创建测试或占位文档。客户端将启动独立纯 Markdown 写作，并在正文完整后保存。正文必须覆盖用户完整提纲；未核实的内容明确说明，不得假装已覆盖。");
    }
    let extra_context = build_turn_context(
        state,
        request,
        session_id,
        content,
        language,
        source_manifest,
    )
    .await?;
    let isolated_context = request
        .get("isolated_context")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut history = if isolated_context {
        Vec::new()
    } else {
        state.database.get_messages(session_id)?
    };
    if request
        .get("regenerate")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        if history
            .last()
            .and_then(|message| message.get("role"))
            .and_then(Value::as_str)
            == Some("assistant")
        {
            history.pop();
        }
    }

    let mut selected = Vec::<(String, Value)>::new();
    for message in history {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "user" && role != "assistant" {
            continue;
        }
        let text = message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let content = provider_content(
            state,
            text,
            message.get("attachments").and_then(Value::as_array),
        );
        if content.as_str().is_some_and(str::is_empty)
            || content.as_array().is_some_and(Vec::is_empty)
        {
            continue;
        }
        selected.push((role.to_string(), content));
    }

    let current_text = if extra_context.trim().is_empty() {
        content.to_string()
    } else {
        format!("{content}\n\n[回合上下文]\n{extra_context}")
    };
    let mut current_attachments = request
        .get("attachments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    current_attachments.extend(super::reading::viewport_image_attachments(state, request));
    let current = provider_content(state, &current_text, Some(&current_attachments));
    let has_last_user = selected.last().is_some_and(|(role, _)| role == "user");
    if has_last_user {
        if let Some((_, message_content)) = selected.last_mut() {
            *message_content = current;
        }
    } else {
        selected.push(("user".to_string(), current));
    }

    let mut total = 0usize;
    let mut ordered = Vec::new();
    for (role, message_content) in selected.into_iter().rev() {
        let length = provider_content_text_len(&message_content);
        if total + length > MAX_CONTEXT_CHARS && !ordered.is_empty() {
            break;
        }
        total += length;
        ordered.push(json!({"role": role, "content": message_content}));
    }
    ordered.reverse();

    let mut messages = vec![json!({"role": "system", "content": system})];
    messages.extend(ordered);
    Ok(messages)
}

fn provider_content(state: &AppState, text: &str, attachments: Option<&Vec<Value>>) -> Value {
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(json!({"type": "text", "text": text}));
    }
    let mut image_bytes = 0usize;
    for attachment in attachments.into_iter().flatten() {
        let mime = attachment
            .get("mime_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_image = attachment.get("type").and_then(Value::as_str) == Some("image")
            || (mime.starts_with("image/") && mime != "image/svg+xml");
        if !is_image {
            continue;
        }
        let Some(bytes) = attachment_bytes(state, attachment) else {
            continue;
        };
        if bytes.is_empty() || image_bytes.saturating_add(bytes.len()) > 32 * 1024 * 1024 {
            continue;
        }
        image_bytes += bytes.len();
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        parts.push(json!({
            "type": "image_url",
            "image_url": {"url": format!("data:{mime};base64,{encoded}")}
        }));
    }
    if parts.len() == 1 {
        if let Some(text) = parts[0].get("text").cloned() {
            return text;
        }
    }
    Value::Array(parts)
}

fn attachment_bytes(state: &AppState, attachment: &Value) -> Option<Vec<u8>> {
    if let Some(base64) = attachment.get("base64").and_then(Value::as_str) {
        use base64::Engine;
        return base64::engine::general_purpose::STANDARD
            .decode(base64)
            .ok();
    }
    let relative = attachment
        .get("relative_path")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            attachment
                .get("url")
                .and_then(Value::as_str)
                .and_then(|url| url.strip_prefix("/files/attachments/").map(str::to_string))
        })?;
    let root = state.paths.uploads.join("attachments");
    let path = relative
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != "." && *segment != "..")
        .fold(root.clone(), |path, segment| path.join(segment));
    if !path.starts_with(&root) {
        return None;
    }
    std::fs::read(path).ok()
}

fn provider_content_text_len(content: &Value) -> usize {
    match content {
        Value::String(text) => text.chars().count(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .map(|text| text.chars().count())
            .sum(),
        _ => 0,
    }
}

async fn build_turn_context(
    state: &AppState,
    request: &Value,
    session_id: &str,
    content: &str,
    language: &str,
    source_manifest: &str,
) -> Result<String, String> {
    let mut parts = Vec::new();
    if let Some(reading) = super::reading::turn_context(state, request, content, language).await? {
        if !reading.trim().is_empty() {
            parts.push(reading);
        }
    }
    if let Some(knowledge_bases) = request.get("knowledge_bases").and_then(Value::as_array) {
        let names = knowledge_bases
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if !names.is_empty() {
            parts.push(format!(
                "本轮可检索知识库：{}。需要原文证据时调用 rag，逐字传入知识库名称。",
                names.join("、")
            ));
        }
    }
    if let Some(persona) = non_empty(request, "persona") {
        if let Some(value) = state.database.get_resource("persona", persona)? {
            if let Some(prompt) = value
                .get("system_prompt")
                .or_else(|| value.get("prompt"))
                .or_else(|| value.get("description"))
                .and_then(Value::as_str)
            {
                parts.push(format!("当前人格设定：{prompt}"));
            }
        }
    }
    if let Some(config) = request.get("config").filter(|value| value.is_object()) {
        parts.push(format!(
            "本轮能力参数（必须严格遵守）：{}",
            serde_json::to_string_pretty(config).unwrap_or_default()
        ));
    }
    if let Some(followup) = request
        .get("followup_question_context")
        .filter(|value| value.is_object())
    {
        parts.push(format!(
            "测验跟进上下文：{}",
            serde_json::to_string_pretty(followup).unwrap_or_default()
        ));
    }
    if !source_manifest.trim().is_empty() {
        parts.push(source_manifest.to_string());
    }
    if let Ok(journal) = super::learning_journal::load(state) {
        let journal_context = super::learning_journal::injection_markdown(&journal);
        if !journal_context.trim().is_empty() {
            parts.push(journal_context);
        }
    }
    if !session_id.is_empty() {
        if let Ok(Some(session)) = state.database.get_session_meta(session_id) {
            if let Some(workspace) = session
                .get("preferences")
                .and_then(|value| value.get("workspace_mode"))
                .and_then(Value::as_str)
            {
                if !workspace.is_empty() {
                    parts.push(format!("当前工作区模式：{workspace}"));
                }
            }
        }
    }
    Ok(parts.join("\n\n"))
}

fn append_resource_context(
    state: &AppState,
    parts: &mut Vec<String>,
    id: Option<&str>,
    domains: &[&str],
    label: &str,
) -> Result<(), String> {
    let Some(id) = id.filter(|value| !value.trim().is_empty()) else {
        return Ok(());
    };
    for domain in domains {
        if let Some(value) = state.database.get_resource(domain, id)? {
            let text = extract_resource_text(&value);
            if !text.trim().is_empty() {
                parts.push(format!("{label} {id}：\n{}", truncate(&text, 24000)));
                return Ok(());
            }
        }
    }
    Ok(())
}

fn extract_resource_text(value: &Value) -> String {
    for pointer in [
        "/content",
        "/text",
        "/markdown",
        "/body",
        "/description",
        "/summary",
        "/payload/render/content",
    ] {
        if let Some(text) = value.pointer(pointer).and_then(Value::as_str) {
            return text.to_string();
        }
    }
    truncated_json(value, 12000)
}

fn attachment_context(attachment: &Value) -> Option<String> {
    let filename = attachment
        .get("filename")
        .and_then(Value::as_str)
        .unwrap_or("附件");
    let mime = attachment
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(text) = attachment
        .get("extracted_text")
        .or_else(|| attachment.get("text"))
        .and_then(Value::as_str)
    {
        return Some(format!("附件 {filename}：\n{}", truncate(text, 20000)));
    }
    if let Some(base64) = attachment.get("base64").and_then(Value::as_str) {
        if mime.starts_with("text/") || mime == "application/json" {
            use base64::Engine;
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(base64) {
                if let Ok(text) = String::from_utf8(bytes) {
                    return Some(format!("附件 {filename}：\n{}", truncate(&text, 20000)));
                }
            }
        }
    }
    Some(format!(
        "附件 {filename}（{mime}）已随回合上传；仅在其文本已可读取时引用其内容。"
    ))
}

async fn prepare_attachments(
    state: &AppState,
    session_id: &str,
    request: &mut Value,
) -> Result<Vec<AttachmentProgress>, String> {
    let Some(attachments) = request
        .get("attachments")
        .and_then(Value::as_array)
        .cloned()
    else {
        return Ok(Vec::new());
    };
    if attachments.is_empty() {
        return Ok(Vec::new());
    }

    let mut prepared = Vec::with_capacity(attachments.len());
    let limits =
        super::settings_contracts::read(state, "chat_attachments").map_err(|e| e.to_string())?;
    let max_file = limits["max_file_mb"].as_u64().unwrap_or(20) as usize * 1024 * 1024;
    let max_total = limits["max_total_mb"].as_u64().unwrap_or(25) as usize * 1024 * 1024;
    let mut total = 0usize;
    // 在任何文件写入之前检查整个上传批次，避免后续附件越限留下半批记录。
    for attachment in &attachments {
        let size = if let Some(encoded) = attachment.get("base64").and_then(Value::as_str) {
            encoded
                .len()
                .saturating_div(4)
                .saturating_mul(3)
                .saturating_sub(
                    encoded
                        .chars()
                        .rev()
                        .take_while(|c| *c == '=')
                        .count()
                        .min(2),
                )
        } else {
            attachment
                .get("size_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize
        };
        total = total.saturating_add(size);
        if size > max_file || total > max_total {
            return Err(format!(
                "附件超过设置中的限制：单文件 {} MB，本轮合计 {} MB。",
                limits["max_file_mb"], limits["max_total_mb"]
            ));
        }
    }
    for (index, attachment) in attachments.into_iter().enumerate() {
        let id = attachment
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("att-{}", Uuid::new_v4()));
        let filename = sanitize_attachment_filename(
            attachment
                .get("filename")
                .and_then(Value::as_str)
                .unwrap_or("attachment.bin"),
            index,
        );
        let mime_type = attachment
            .get("mime_type")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                mime_guess::from_path(&filename)
                    .first_or_octet_stream()
                    .to_string()
            });
        let base64 = attachment.get("base64").and_then(Value::as_str);
        if base64.is_none() {
            prepared.push((index, id, filename, mime_type, None, None, attachment));
            continue;
        }
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(base64.unwrap_or_default())
            .map_err(|error| format!("附件 {filename} 不是有效的 Base64 数据：{error}"))?;
        if bytes.len() > max_file {
            return Err(format!("附件 {filename} 超过已设置的单文件上限。"));
        }
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        let parsed = super::parsing::extract(state, &filename, &bytes)
            .await
            .map_err(|error| format!("附件 {filename} 解析失败：{error}"));
        let session = session_id.to_string();
        let id_for_write = id.clone();
        let filename_for_write = filename.clone();
        let root = state.paths.uploads.join("attachments");
        let size = tokio::task::spawn_blocking(move || {
            let directory = root.join(&session).join(&id_for_write);
            std::fs::create_dir_all(&directory)
                .map_err(|error| format!("无法创建附件目录 {}：{error}", directory.display()))?;
            let path = directory.join(&filename_for_write);
            std::fs::write(&path, &bytes)
                .map_err(|error| format!("无法保存附件 {filename_for_write}：{error}"))?;
            Ok::<_, String>(bytes.len() as i64)
        })
        .await
        .map_err(|error| format!("附件保存任务失败：{error}"))??;
        prepared.push((
            index,
            id,
            filename,
            mime_type,
            Some(sha256),
            Some((parsed, size)),
            attachment,
        ));
    }

    let mut enriched = Vec::with_capacity(prepared.len());
    let mut progress = Vec::new();
    let mut remaining_chars = limits["max_chars_total"].as_u64().unwrap_or(150000) as usize;
    for (index, id, filename, mime_type, sha256, extracted, mut attachment) in prepared {
        let relative_path = format!("{session_id}/{id}/{filename}");
        let (size_bytes, extracted_text, parse_result) = if let Some((parsed, size)) = extracted {
            match parsed {
                Ok(document) => (
                    size,
                    Some(document.text),
                    ("completed", "文档文本已提取并加入本轮上下文。".to_string()),
                ),
                Err(error) => (
                    size,
                    None,
                    ("fallback", format!("附件已保存，但未能提取文本：{error}")),
                ),
            }
        } else {
            (
                attachment
                    .get("size_bytes")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                attachment
                    .get("extracted_text")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                ("received", "附件已接收。".to_string()),
            )
        };
        let sha256 = sha256.unwrap_or_else(|| {
            format!(
                "{:x}",
                Sha256::digest(
                    attachment
                        .get("base64")
                        .and_then(Value::as_str)
                        .unwrap_or(filename.as_str())
                        .as_bytes()
                )
            )
        });
        attachment["id"] = Value::String(id.clone());
        attachment["filename"] = Value::String(filename.clone());
        attachment["mime_type"] = Value::String(mime_type.clone());
        attachment["size_bytes"] = Value::from(size_bytes);
        attachment["sha256"] = Value::String(sha256.clone());
        attachment["url"] = Value::String(format!("/files/attachments/{relative_path}"));
        attachment["relative_path"] = Value::String(relative_path.clone());
        let extracted_text = extracted_text.map(|text| {
            let text = truncate(
                &text,
                remaining_chars
                    .min(limits["max_chars_per_doc"].as_u64().unwrap_or(200000) as usize),
            );
            remaining_chars = remaining_chars.saturating_sub(text.chars().count());
            text
        });
        if let Some(text) = &extracted_text {
            attachment["extracted_text"] = Value::String(text.clone());
        }
        attachment
            .as_object_mut()
            .map(|object| object.remove("base64"));

        if size_bytes > 0 {
            state
                .database
                .add_attachment(crate::storage::NewAttachment {
                    id: &id,
                    session_id,
                    filename: &filename,
                    mime_type: &mime_type,
                    relative_path: &relative_path,
                    size_bytes,
                    sha256: &sha256,
                    metadata: &json!({
                        "attachment_id": id,
                        "index": index,
                        "type": attachment.get("type").cloned().unwrap_or(Value::Null),
                        "extracted_text": extracted_text
                    }),
                })?;
        }
        progress.push(AttachmentProgress {
            attachment_id: id,
            filename,
            phase: parse_result.0,
            detail: parse_result.1,
        });
        enriched.push(attachment);
    }
    request["attachments"] = Value::Array(enriched);
    Ok(progress)
}

fn sanitize_attachment_filename(value: &str, index: usize) -> String {
    let base = Path::new(value)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment.bin")
        .chars()
        .map(|character| {
            if matches!(
                character,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            ) {
                '_'
            } else {
                character
            }
        })
        .take(180)
        .collect::<String>();
    if base.trim().is_empty() || base == "." || base == ".." {
        format!("attachment-{index}.bin")
    } else {
        base
    }
}

pub(super) fn resolve_llm_settings(
    state: &AppState,
    request: &Value,
) -> Result<LlmSettings, String> {
    let catalog = state
        .database
        .get_setting("catalog")?
        .unwrap_or_else(|| json!({}));
    let (profile, model) = resolve_llm_catalog_selection(&catalog, request)?;
    let mut settings = super::provider_probe::llm_settings(&profile, &model)?;
    let capability = request
        .get("capability")
        .and_then(Value::as_str)
        .unwrap_or("chat");
    let block = super::settings_contracts::capability_block(state, capability)
        .map_err(|error| format!("无法读取能力设置：{error:?}"))?;
    settings.temperature = block["temperature"].as_f64();
    settings.max_tokens = block["max_tokens"].as_u64().or_else(|| {
        block
            .pointer("/stage_budgets/responding")
            .and_then(Value::as_u64)
    });
    Ok(settings)
}

/// 统一解析本回合实际选择，供模型请求与 OCR 审核来源记录共用。
pub(super) fn resolve_llm_catalog_selection(
    catalog: &Value,
    request: &Value,
) -> Result<(Value, Value), String> {
    let service = catalog
        .pointer("/services/llm")
        .ok_or_else(|| "尚未配置语言模型。请先打开设置 → 语言模型添加服务。".to_string())?;
    let requested_profile = request
        .pointer("/llm_selection/profile_id")
        .and_then(Value::as_str);
    let requested_model = request
        .pointer("/llm_selection/model_id")
        .and_then(Value::as_str);
    let profiles = service
        .get("profiles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let active_profile_id = service.get("active_profile_id").and_then(Value::as_str);
    let profile = profiles
        .iter()
        .find(|profile| {
            requested_profile.is_some()
                && profile.get("id").and_then(Value::as_str) == requested_profile
        })
        .or_else(|| {
            profiles.iter().find(|profile| {
                profile.get("id").and_then(Value::as_str) == active_profile_id
                    && profile.get("provider_only").and_then(Value::as_bool) != Some(true)
            })
        })
        .or_else(|| {
            profiles.iter().find(|profile| {
                profile
                    .get("models")
                    .and_then(Value::as_array)
                    .is_some_and(|models| !models.is_empty())
            })
        })
        .ok_or_else(|| "语言模型服务没有可用配置。".to_string())?;
    let models = profile
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let active_model_id = service.get("active_model_id").and_then(Value::as_str);
    let model = models
        .iter()
        .find(|model| {
            requested_model.is_some() && model.get("id").and_then(Value::as_str) == requested_model
        })
        .or_else(|| {
            models
                .iter()
                .find(|model| model.get("id").and_then(Value::as_str) == active_model_id)
        })
        .or_else(|| models.first())
        .ok_or_else(|| "当前模型服务没有配置模型。".to_string())?;
    let profile = super::catalog::resolve_profile_provider(catalog, "llm", profile, Some(model))?;
    Ok((profile, model.clone()))
}

fn enabled_tools(state: &AppState, request: &Value) -> Result<Vec<String>, String> {
    if let Some(requested) = request.get("enabled_tools").and_then(Value::as_array) {
        return Ok(requested
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect());
    }
    Ok(state
        .database
        .get_setting("enabled_tools")?
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect())
}

fn normalize_capability(state: &AppState, value: &str) -> String {
    let value = value.trim();
    if CAPABILITIES.contains(&value) {
        value.to_string()
    } else if plugins::plugin_capability_names(state)
        .map(|names| names.iter().any(|name| name == value))
        .unwrap_or(false)
    {
        value.to_string()
    } else {
        "chat".to_string()
    }
}

fn initial_stage(capability: &str) -> &'static str {
    match capability {
        "deep_research" => "researching",
        "visualize" => "generating",
        "math_animator" | "video_lesson" => "code_generation",
        "deep_question" => "generation",
        "audio_overview" => "retrieving",
        "chat" => "exploring",
        _ => "responding",
    }
}

fn is_structured_capability(capability: &str) -> bool {
    matches!(
        capability,
        "deep_question" | "visualize" | "math_animator" | "video_lesson" | "audio_overview"
    )
}

fn format_user_reply(reply: &Value) -> String {
    let text = reply
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let answers = reply.get("answers").cloned().unwrap_or(Value::Null);
    if answers.is_null() {
        text.to_string()
    } else if text.is_empty() {
        format!(
            "用户回答：{}",
            serde_json::to_string(&answers).unwrap_or_default()
        )
    } else {
        format!(
            "用户补充说明：{text}\n结构化回答：{}",
            serde_json::to_string(&answers).unwrap_or_default()
        )
    }
}

fn parse_json_object(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    let without_fence = if trimmed.starts_with("```") {
        let content = trimmed
            .trim_start_matches("```json")
            .trim_start_matches("```JSON")
            .trim_start_matches("```");
        content.trim_end_matches("```").trim()
    } else {
        trimmed
    };
    if let Ok(value) = serde_json::from_str::<Value>(without_fence) {
        if value.is_object() {
            return Some(value);
        }
    }
    let start = without_fence.find('{')?;
    let end = without_fence.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&without_fence[start..=end])
        .ok()
        .filter(Value::is_object)
}

fn non_empty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// 生成跨进程稳定的请求摘要。
///
/// 会话和工作区属于传输绑定，不参与内容一致性判断；协议外壳字段也不应
/// 让同一份用户输入在重试时被视为不同请求。
fn submission_digest(request: &Value) -> Result<String, String> {
    let mut identity = request.clone();
    if let Some(object) = identity.as_object_mut() {
        for key in ["session_id", "workspace_id", "type", "protocol_version"] {
            object.remove(key);
        }
    }
    let encoded =
        serde_json::to_vec(&identity).map_err(|error| format!("无法计算提交摘要：{error}"))?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4().simple())
}

fn session_title(content: &str) -> String {
    let first_line = content
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let title = first_line.trim().chars().take(48).collect::<String>();
    if title.is_empty() {
        "新对话".to_string()
    } else {
        title
    }
}

fn safe_filename(value: &str) -> String {
    let cleaned = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if cleaned.trim_matches(['.', '_']).is_empty() {
        format!("artifact-{}", Uuid::new_v4().simple())
    } else {
        cleaned
    }
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_string();
    }
    let mut output = value.chars().take(limit).collect::<String>();
    output.push_str("\n…（内容已截断）");
    output
}

fn truncated_json(value: &Value, limit: usize) -> String {
    truncate(
        &serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
        limit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable::PortablePaths;
    use crate::storage::Database;
    use axum::body::Body;
    use axum::http::{header, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::Router;
    use std::path::PathBuf;
    use tempfile::TempDir;
    use tokio::net::TcpListener;

    fn test_paths(root: PathBuf) -> PortablePaths {
        PortablePaths {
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
        }
    }

    fn test_state() -> (AppState, TempDir) {
        let temporary = tempfile::tempdir().expect("创建测试目录");
        let paths = test_paths(temporary.path().to_path_buf());
        let database = Database::new(&paths.database);
        database.initialize().expect("初始化测试数据库");
        let state = AppState::new(database, paths).expect("创建测试应用状态");
        (state, temporary)
    }

    fn create_session(state: &AppState) -> String {
        let session_id = "session-test".to_string();
        state
            .database
            .create_session(&session_id, "测试会话", &json!({}), "")
            .expect("创建测试会话");
        session_id
    }

    #[test]
    fn 阅读切换会更新本轮后续工具的材料绑定() {
        let mut request = json!({
            "reading_workspace_id": "workspace-a",
            "reading_material_id": "material-a",
            "reading_material_revision": 1
        });
        let metadata = json!({
            "reader_action": "switch_tab",
            "material_id": "material-b",
            "material_revision": 3
        });

        let switched = apply_reading_switch(&mut request, &metadata);

        assert_eq!(switched, Some(("material-b".to_string(), json!(3))));
        assert_eq!(request["reading_material_id"], "material-b");
        assert_eq!(request["reading_material_revision"], 3);
        assert_eq!(
            apply_reading_switch(&mut request, &json!({"material_id": "ignored"})),
            None
        );
    }

    #[test]
    fn 重新生成会恢复原始阅读材料和视口() {
        let user_message = json!({
            "metadata": {
                "request_snapshot": {
                    "readingWorkspaceId": "workspace-a",
                    "readingMaterialId": "material-a",
                    "readingMaterialRevision": 2,
                    "workspaceMode": "immersive_reading",
                    "readingTurnFields": {
                        "reading_viewport": {
                            "locator": 7,
                            "selection": "原始选区"
                        }
                    }
                }
            }
        });
        let mut request = json!({
            "reading_workspace_id": null,
            "reading_material_id": null,
            "reading_viewport": null,
            "workspace_mode": null
        });

        restore_reading_snapshot(&user_message, &mut request);

        assert_eq!(request["reading_workspace_id"], "workspace-a");
        assert_eq!(request["reading_material_id"], "material-a");
        assert_eq!(request["reading_material_revision"], 2);
        assert_eq!(request["workspace_mode"], "immersive_reading");
        assert_eq!(
            request.pointer("/reading_viewport/locator"),
            Some(&json!(7))
        );
        assert_eq!(
            request.pointer("/reading_viewport/selection"),
            Some(&json!("原始选区"))
        );
    }

    fn configure_mock_model(state: &AppState, base_url: String) {
        state
            .database
            .set_setting(
                "catalog",
                &json!({
                    "services": {
                        "llm": {
                            "active_profile_id": "profile-test",
                            "active_model_id": "model-test",
                            "profiles": [{
                                "id": "profile-test",
                                "binding": "openai",
                                "base_url": base_url,
                                "api_format": "openai_chat",
                                "models": [{
                                    "id": "model-test",
                                    "model": "mock-model"
                                }]
                            }]
                        }
                    }
                }),
            )
            .expect("写入测试模型配置");
    }

    #[test]
    fn linked_connection_address_overrides_stale_chat_address() {
        let (state, _temporary) = test_state();
        state
            .database
            .set_setting(
                "catalog",
                &json!({
                    "connections": [{
                        "id": "conn-tju",
                        "api_key": "linked-key",
                        "base_url": "https://gateway.example/v1"
                    }],
                    "services": {
                        "llm": {
                            "active_profile_id": "profile-test",
                            "active_model_id": "model-test",
                            "profiles": [{
                                "id": "profile-test",
                                "connection_id": "conn-tju",
                                "binding": "openai",
                                "base_url": "https://api.openai.com/v1",
                                "api_format": "openai_chat",
                                "models": [{
                                    "id": "model-test",
                                    "model": "deepseek-v4.1-flash"
                                }]
                            }]
                        }
                    }
                }),
            )
            .expect("写入连接测试配置");

        let settings = resolve_llm_settings(&state, &json!({})).expect("解析聊天模型设置");
        assert_eq!(settings.base_url, "https://gateway.example/v1");
        assert_eq!(settings.api_key, "linked-key");
    }

    #[test]
    fn 新版提供方引用在未选择默认模型时仍使用网关地址() {
        let (state, _temporary) = test_state();
        let catalog: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/referenced-catalog.json"))
                .expect("读取脱敏配置");
        state
            .database
            .set_setting("catalog", &catalog)
            .expect("保存配置");
        let settings = resolve_llm_settings(&state, &json!({})).expect("解析模型");
        assert_eq!(settings.base_url, "https://gateway.example/api/v3");
        assert_eq!(settings.api_key, "fixture-key");
        assert_eq!(settings.provider, "custom");
        assert_eq!(settings.model, "deepseek-v4.1-flash");
    }

    #[test]
    fn 自定义提供方缺少地址或引用失效时不回退到官方地址() {
        let (state, _temporary) = test_state();
        let mut catalog: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/referenced-catalog.json"))
                .expect("读取脱敏配置");
        catalog["connections"][0]["base_url"] = json!("");
        state
            .database
            .set_setting("catalog", &catalog)
            .expect("保存空地址配置");
        let error = resolve_llm_settings(&state, &json!({})).expect_err("禁止空地址请求");
        assert!(error.contains("请求尚未发送"));
        catalog["connections"] = json!([]);
        state
            .database
            .set_setting("catalog", &catalog)
            .expect("保存失效引用配置");
        let error = resolve_llm_settings(&state, &json!({})).expect_err("禁止失效引用请求");
        assert!(error.contains("提供方已不存在"));
    }

    async fn start_mock_openai() -> (String, tokio::task::JoinHandle<()>) {
        async fn completion() -> impl IntoResponse {
            let stream = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"你好，\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"这是 Rust 引擎。\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],",
                "\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":8,\"total_tokens\":20}}\n\n",
                "data: [DONE]\n\n"
            );
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/event-stream")],
                Body::from(stream),
            )
        }

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定模拟模型端口");
        let address = listener.local_addr().expect("读取模拟模型地址");
        let app = Router::new().route("/v1/chat/completions", post(completion));
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}/v1"), task)
    }

    #[tokio::test]
    async fn 缺少模型配置时不会留下活动回合() {
        let (state, _temporary) = test_state();
        let session_id = create_session(&state);
        let error = start_turn(
            state.clone(),
            json!({
                "protocol_version": "2.0",
                "session_id": session_id,
                "content": "你好",
                "capability": "chat"
            }),
        )
        .await
        .expect_err("缺少模型配置时应失败");

        assert!(error.contains("语言模型"));
        assert!(state
            .database
            .get_active_turn("session-test")
            .expect("读取活动回合")
            .is_none());
        assert!(state
            .database
            .get_messages("session-test")
            .expect("读取消息")
            .is_empty());
    }

    async fn wait_for_finished_turn(state: &AppState, turn_id: &str) -> Value {
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                if !state.active_turns.lock().contains_key(turn_id) {
                    return state.database.get_turn(turn_id).unwrap().unwrap();
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("等待回合结束")
    }

    #[tokio::test]
    async fn 工具达到上限后关闭工具并生成最终答案() {
        let (state, _temporary) = test_state();
        let max_tool_rounds = 2;
        state
            .database
            .set_setting(
                "capability_settings",
                &json!({"chat": {"max_rounds": max_tool_rounds}}),
            )
            .unwrap();
        let requests = std::sync::Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured = requests.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |axum::Json(body): axum::Json<Value>| {
                let captured = captured.clone();
                async move {
                    captured.lock().push(body.clone());
                    let response = if body.get("tools").is_some() {
                        json!({"choices": [{"delta": {"tool_calls": [{
                            "index": 0, "id": format!("call-{}", captured.lock().len()),
                            "function": {"name": "load_tools", "arguments": "{\"names\":[]}"}
                        }]}}]})
                    } else {
                        json!({"choices": [{"delta": {"content": "根据工具结果整理的最终答案"}}]})
                    };
                    (
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        format!("data: {response}\n\ndata: [DONE]\n\n"),
                    )
                }
            }),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        configure_mock_model(&state, format!("http://{address}/v1"));
        let receipt = start_turn(
            state.clone(),
            json!({"content": "检查工具上限", "capability": "chat"}),
        )
        .await
        .unwrap();
        let turn_id = receipt["turn_id"].as_str().unwrap();
        let turn = wait_for_finished_turn(&state, turn_id).await;
        assert_eq!(turn["status"], "completed");
        assert_eq!(turn["error_code"], "");
        let requests = requests.lock();
        assert_eq!(requests.len(), max_tool_rounds + 1);
        assert!(requests[max_tool_rounds].get("tools").is_none());
        assert_eq!(
            requests[max_tool_rounds]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|message| message["role"] == "tool")
                .count(),
            max_tool_rounds
        );
        let events = state.database.get_turn_events(turn_id, 0).unwrap();
        assert!(!events.iter().any(|event| event["type"] == "error"));
        let messages = state
            .database
            .get_messages(receipt["session_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            messages.last().unwrap()["content"],
            "根据工具结果整理的最终答案"
        );
        task.abort();
    }

    #[tokio::test]
    async fn 超过七轮后仍能继续并将模型正文交付为真实文档() {
        let (state, _temporary) = test_state();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|axum::Json(body): axum::Json<Value>| async move {
                let count = body["messages"].as_array().unwrap().iter()
                    .filter(|message| message["role"] == "tool").count();
                let delta = if count < 10 {
                    assert!(body.get("tools").is_some(), "第十轮前不应禁止工具");
                    json!({"tool_calls": [{
                        "index": 0, "id": format!("call-{count}"),
                        "function": {"name": "load_tools", "arguments": "{\"names\":[]}"}
                    }]})
                } else {
                    json!({"content": "# 精密测量复习资料\n\n一、绪论\n来源已核实。[p.1]\n\n二、测量系统\n已核实第二章。"})
                };
                ([(header::CONTENT_TYPE, "text/event-stream")],
                 format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices":[{"delta":delta}]})))
            }),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        configure_mock_model(&state, format!("http://{address}/v1"));
        let request = json!({
            "content": "严格按照这个提纲来补全内容，形成一个复习资料",
            "capability": "immersive_reading", "client_submission_id": "document-submission"
        });
        let receipt = start_turn(state.clone(), request.clone()).await.unwrap();
        let turn_id = receipt["turn_id"].as_str().unwrap();
        assert_eq!(
            wait_for_finished_turn(&state, turn_id).await["status"],
            "completed"
        );
        let documents = state.database.list_resources("document").unwrap();
        assert_eq!(documents.len(), 1);
        assert_eq!(documents[0]["title"], "精密测量复习资料");
        assert!(documents[0]["content"]
            .as_str()
            .unwrap()
            .contains("二、测量系统"));
        let events = state.database.get_turn_events(turn_id, 0).unwrap();
        assert_eq!(
            events.iter().filter(|e| e["type"] == "tool_result").count(),
            11
        );
        let saved = events
            .iter()
            .find(|e| e["type"] == "workspace_items")
            .unwrap();
        assert_eq!(saved["metadata"]["items"][0]["id"], documents[0]["id"]);
        let messages = state
            .database
            .get_messages(receipt["session_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            messages.last().unwrap()["attachments"][0]["id"],
            documents[0]["id"]
        );
        let replay = start_turn(state.clone(), request).await.unwrap();
        assert_eq!(replay["turn_id"], receipt["turn_id"]);
        assert_eq!(state.database.list_resources("document").unwrap().len(), 1);
        task.abort();
    }

    #[tokio::test]
    async fn 文档保存失败明确失败且不虚报成功() {
        let (state, _temporary) = test_state();
        let (url, task) = start_mock_openai().await;
        configure_mock_model(&state, url);
        let db = rusqlite::Connection::open(&state.paths.database).unwrap();
        db.execute_batch("CREATE TRIGGER reject_document BEFORE INSERT ON resources WHEN NEW.domain='document' BEGIN SELECT RAISE(ABORT,'测试注入：文档不可写'); END;").unwrap();
        let receipt = start_turn(
            state.clone(),
            json!({
                "content": "请写一个总结文档", "capability": "chat"
            }),
        )
        .await
        .unwrap();
        let turn = wait_for_finished_turn(&state, receipt["turn_id"].as_str().unwrap()).await;
        assert_eq!(turn["status"], "failed");
        assert_eq!(turn["error_code"], "document_delivery_failed");
        assert!(state
            .database
            .list_resources("document")
            .unwrap()
            .is_empty());
        let events = state
            .database
            .get_turn_events(receipt["turn_id"].as_str().unwrap(), 0)
            .unwrap();
        assert!(!events
            .iter()
            .any(|e| e["type"] == "workspace_items" || e["type"] == "result"));
        task.abort();
    }

    #[tokio::test]
    async fn 长文参数损坏或测试占位均转入独立写作并续写后只保存一次() {
        for broken in [true, false] {
            let (state, _temporary) = test_state();
            let requests = std::sync::Arc::new(Mutex::new(Vec::<Value>::new()));
            let captured = requests.clone();
            let app = Router::new().fallback(post(move |axum::Json(body): axum::Json<Value>| {
                let captured = captured.clone();
                async move {
                    let mut requests = captured.lock();
                    requests.push(body.clone());
                    let n = requests.len();
                    let (delta, reason) = if body.get("tools").is_some() {
                        (json!({"tool_calls":[{"index":0,"id":"note","function":{
                            "name":"write_note", "arguments": if broken { "{\"title\":\"资料\",\"content\":\"被截断的正文" } else { "{\"title\":\"测试\",\"content\":\"测试内容\"}" }
                        }}]}), if broken { "length" } else { "tool_calls" })
                    } else if n == 2 {
                        (json!({"content":"# 完整复习资料\n\n## 一、绪论\n保留公式 $\\sigma"}), "length")
                    } else {
                        (json!({"content":"$ 和来源。\n\n## 六、数据处理\n完整末尾。"}), "stop")
                    };
                    ([(header::CONTENT_TYPE,"text/event-stream")],
                     format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices":[{"delta":delta,"finish_reason":reason}]})))
                }
            }));
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let address = listener.local_addr().unwrap();
            let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            configure_mock_model(&state, format!("http://{address}/v1"));
            let request = json!({"content":"请写一份完整复习文档", "capability":"chat", "client_submission_id":"long-document"});
            let receipt = start_turn(state.clone(), request.clone()).await.unwrap();
            let turn_id = receipt["turn_id"].as_str().unwrap();
            assert_eq!(
                wait_for_finished_turn(&state, turn_id).await["status"],
                "completed"
            );
            let documents = state.database.list_resources("document").unwrap();
            assert_eq!(documents.len(), 1);
            assert_eq!(documents[0]["title"], "完整复习资料");
            let text = documents[0]["content"].as_str().unwrap();
            assert!(text.contains("$\\sigma$"));
            assert!(text.ends_with("完整末尾。"));
            assert!(!text.contains("测试内容"));
            assert_eq!(requests.lock().len(), 3);
            assert!(requests.lock()[1].get("tools").is_none());
            let events = state.database.get_turn_events(turn_id, 0).unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e["type"] == "workspace_items")
                    .count(),
                1
            );
            assert!(!events.iter().any(|e| e["type"] == "error"));
            let replay = start_turn(state.clone(), request).await.unwrap();
            assert_eq!(replay["turn_id"], receipt["turn_id"]);
            assert_eq!(state.database.list_resources("document").unwrap().len(), 1);
            task.abort();
        }
    }

    #[tokio::test]
    async fn 连续截断达到续写上限不保存残缺文档() {
        let (state, _temporary) = test_state();
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let captured = counter.clone();
        let app = Router::new().fallback(post(move |axum::Json(body): axum::Json<Value>| {
            let n = captured.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
            async move {
                let delta = if body.get("tools").is_some() {
                    json!({"tool_calls":[{"index":0,"id":"note","function":{"name":"write_note","arguments":"{\"title\":\"资料\"}"}}]})
                } else { json!({"content":format!("第 {n} 段未完正文\n")}) };
                ([(header::CONTENT_TYPE,"text/event-stream")], format!("data: {}\n\ndata: [DONE]\n\n",json!({"choices":[{"delta":delta,"finish_reason":"length"}]})))
            }
        }));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        configure_mock_model(&state, format!("http://{address}/v1"));
        let receipt = start_turn(state.clone(), json!({"content":"请生成一个总结文档"}))
            .await
            .unwrap();
        let turn_id = receipt["turn_id"].as_str().unwrap();
        let turn = wait_for_finished_turn(&state, turn_id).await;
        assert_eq!(turn["status"], "failed");
        assert_eq!(turn["error_code"], "document_generation_incomplete");
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 9);
        assert!(state
            .database
            .list_resources("document")
            .unwrap()
            .is_empty());
        assert!(!state
            .database
            .get_turn_events(turn_id, 0)
            .unwrap()
            .iter()
            .any(|e| e["type"] == "workspace_items"));
        task.abort();
    }

    #[tokio::test]
    async fn 取消独立文档写作不保存不产生文档卡片() {
        let (state, _temporary) = test_state();
        let writing = std::sync::Arc::new(tokio::sync::Notify::new());
        let ready = writing.clone();
        let app = Router::new().fallback(post(move |axum::Json(body): axum::Json<Value>| {
            let ready = ready.clone();
            async move {
                if body.get("tools").is_none() {
                    ready.notify_one();
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                }
                ([(header::CONTENT_TYPE,"text/event-stream")], format!("data: {}\n\ndata: [DONE]\n\n",json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"note","function":{"name":"write_note","arguments":"{\"title\":\"资料\"}"}}]}}]})))
            }
        }));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        configure_mock_model(&state, format!("http://{address}/v1"));
        let receipt = start_turn(state.clone(), json!({"content":"请写一个总结文档"}))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), writing.notified())
            .await
            .unwrap();
        let turn_id = receipt["turn_id"].as_str().unwrap();
        state.cancel_turn(turn_id);
        assert_eq!(
            wait_for_finished_turn(&state, turn_id).await["status"],
            "cancelled"
        );
        assert!(state
            .database
            .list_resources("document")
            .unwrap()
            .is_empty());
        assert!(!state
            .database
            .get_turn_events(turn_id, 0)
            .unwrap()
            .iter()
            .any(|e| e["type"] == "workspace_items"));
        task.abort();
    }

    #[tokio::test]
    async fn 写入流事件失败不会标记完成也不会覆盖原始错误() {
        let (state, _temporary) = test_state();
        let (base_url, task) = start_mock_openai().await;
        configure_mock_model(&state, base_url);
        state
            .database
            .with_connection(|connection| {
                connection
                    .execute_batch(
                        "CREATE TRIGGER reject_content BEFORE INSERT ON turn_events
                 WHEN json_extract(NEW.event_json, '$.type') = 'content'
                 BEGIN SELECT RAISE(ABORT, '测试注入：内容事件落库失败'); END;",
                    )
                    .map_err(|error| error.to_string())
            })
            .unwrap();
        let receipt = start_turn(state.clone(), json!({"content": "验证落库失败"}))
            .await
            .unwrap();
        let turn_id = receipt["turn_id"].as_str().unwrap();
        let turn = wait_for_finished_turn(&state, turn_id).await;
        assert_eq!(turn["status"], "failed");
        assert_eq!(turn["error_code"], "event_persist_failed");
        assert!(turn["error"].as_str().unwrap().contains("测试注入"));
        let events = state.database.get_turn_events(turn_id, 0).unwrap();
        assert!(!events.iter().any(|event| event["type"] == "result"));
        let done = events.iter().find(|event| event["type"] == "done").unwrap();
        assert_eq!(done["metadata"]["status"], "failed");
        assert_eq!(done["metadata"]["error_code"], "event_persist_failed");
        task.abort();
    }

    #[tokio::test]
    async fn 真正空响应仍然报告明确错误() {
        let (state, _temporary) = test_state();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().fallback(|| async {
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
        });
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        configure_mock_model(&state, format!("http://{address}/v1"));
        let receipt = start_turn(state.clone(), json!({"content": "验证空响应"}))
            .await
            .unwrap();
        let turn = wait_for_finished_turn(&state, receipt["turn_id"].as_str().unwrap()).await;
        assert_eq!(turn["status"], "failed");
        assert_eq!(turn["error_code"], "empty_response");
        task.abort();
    }

    #[tokio::test]
    async fn 原生流式回合会持久化正文结果和完成事件() {
        let (state, _temporary) = test_state();
        let session_id = create_session(&state);
        let (base_url, mock_task) = start_mock_openai().await;
        configure_mock_model(&state, base_url);
        let mut events = state.turn_events.subscribe();

        let receipt = start_turn(
            state.clone(),
            json!({
                "protocol_version": "2.0",
                "session_id": session_id,
                "content": "测试流式输出",
                "capability": "chat"
            }),
        )
        .await
        .expect("启动测试回合");
        let turn_id = receipt["turn_id"].as_str().expect("回合 ID");

        let done = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let event = events.recv().await.expect("读取实时事件");
                if event.get("turn_id").and_then(Value::as_str) == Some(turn_id)
                    && event.get("type").and_then(Value::as_str) == Some("done")
                {
                    break event;
                }
            }
        })
        .await
        .expect("等待回合完成超时");

        assert_eq!(
            done.pointer("/metadata/status").and_then(Value::as_str),
            Some("completed")
        );
        let persisted = state
            .database
            .get_turn_events(turn_id, 0)
            .expect("读取持久化事件");
        assert!(persisted
            .iter()
            .any(|event| event.get("type").and_then(Value::as_str) == Some("session")));
        assert!(persisted
            .iter()
            .any(|event| event.get("type").and_then(Value::as_str) == Some("result")));
        assert_eq!(
            persisted
                .iter()
                .find(|event| event.get("type").and_then(Value::as_str) == Some("done"))
                .and_then(|event| event.pointer("/metadata/status"))
                .and_then(Value::as_str),
            Some("completed")
        );

        let messages = state
            .database
            .get_messages(&session_id)
            .expect("读取持久化消息");
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[1].get("role").and_then(Value::as_str),
            Some("assistant")
        );
        assert_eq!(
            messages[1].get("content").and_then(Value::as_str),
            Some("你好，这是 Rust 引擎。")
        );
        mock_task.abort();
    }

    #[tokio::test]
    async fn 普通回答达到单次上限后会在同一回合续写并合并正文() {
        let (state, _temporary) = test_state();
        let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |axum::Json(body): axum::Json<Value>| {
                let captured = captured.clone();
                async move {
                    let mut requests = captured.lock();
                    requests.push(body.clone());
                    let response = if requests.len() == 1 {
                        json!({
                            "choices": [{
                                "delta": {"content": "第一段正文，"},
                                "finish_reason": "length"
                            }]
                        })
                    } else {
                        json!({
                            "choices": [{
                                "delta": {"content": "第二段正文。"},
                                "finish_reason": "stop"
                            }]
                        })
                    };
                    (
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        format!("data: {response}\n\ndata: [DONE]\n\n"),
                    )
                }
            }),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        configure_mock_model(&state, format!("http://{address}/v1"));

        let receipt = start_turn(
            state.clone(),
            json!({"content": "请完成一个较长的回答", "capability": "chat"}),
        )
        .await
        .unwrap();
        let turn_id = receipt["turn_id"].as_str().unwrap();
        let turn = wait_for_finished_turn(&state, turn_id).await;
        assert_eq!(turn["status"], "completed");
        assert_eq!(turn["error_code"], "");

        let messages = state
            .database
            .get_messages(receipt["session_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            messages.last().unwrap()["content"],
            "第一段正文，第二段正文。"
        );
        let requests = requests.lock();
        assert_eq!(requests.len(), 2);
        let continuation_messages = requests[1]["messages"].as_array().unwrap();
        assert!(continuation_messages.iter().any(|message| {
            message["role"] == "assistant" && message["content"] == "第一段正文，"
        }));
        assert!(continuation_messages.iter().any(|message| {
            message["role"] == "system"
                && message["content"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("从最后一个字符后直接继续")
        }));
        let events = state.database.get_turn_events(turn_id, 0).unwrap();
        assert!(events.iter().any(|event| {
            event["type"] == "progress"
                && event["metadata"]["trace_kind"] == "response_continuation"
        }));
        task.abort();
    }
}
