use super::*;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

type ToolResult = Result<(String, Value), (String, String)>;

struct ActiveReading {
    state: AppState,
    lease: ReadingLease,
    workspace: Value,
    material: Value,
    data: Value,
}

pub(super) fn definitions() -> Vec<Tool> {
    vec![
        read_only_tool(
            "deeptutor_reading_get_context",
            "获取当前阅读上下文",
            "返回当前沉浸式阅读资料集、活动材料、版本、定位号、索引状态和租约到期时间。",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "deeptutor_reading_list_materials",
            "列出资料集材料",
            "只列出当前阅读资料集内的材料、状态和活动标记，不访问其他资料集。",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "deeptutor_reading_outline",
            "读取材料目录",
            "返回当前或指定活动资料集材料的目录、定位号和页码依据。",
            schema(
                json!({
                    "material_id": {"type": "string", "description": "可选；当前资料集内的材料 ID"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "deeptutor_reading_search_workspace",
            "检索当前资料集",
            "使用页向量、段落向量和关键词融合检索当前资料集全部材料；向量不可用时自动保留关键词结果。",
            schema(
                json!({
                    "query": {"type": "string", "description": "检索问题或原文短语"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 20}
                }),
                &["query"],
            ),
        ),
        read_only_tool(
            "deeptutor_reading_search_material",
            "检索当前材料",
            "检索当前或指定活动资料集材料，返回可追溯的定位号、页码和片段。",
            schema(
                json!({
                    "query": {"type": "string", "description": "检索问题或原文短语"},
                    "material_id": {"type": "string", "description": "可选；当前资料集内的材料 ID"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 20}
                }),
                &["query"],
            ),
        ),
        read_only_tool(
            "deeptutor_reading_read_material",
            "读取原文",
            "按单个定位号、范围或列表读取权威正文，保留材料版本和页码依据。",
            schema(
                json!({
                    "locators": {"type": "string", "description": "例如 12、12-14 或 3,12,17"},
                    "material_id": {"type": "string", "description": "可选；当前资料集内的材料 ID"}
                }),
                &["locators"],
            ),
        ),
        read_only_tool(
            "deeptutor_reading_get_page_image",
            "读取页面图片",
            "渲染 PDF 页面并返回图片、当前 OCR 文本、页面 SHA-256 和外部校正证据 ID。图片只以 MCP ImageContent 返回，不暴露本地路径。",
            schema(
                json!({
                    "locator": {"type": "integer", "minimum": 1},
                    "material_id": {"type": "string", "description": "可选；当前资料集内的材料 ID"},
                    "model_label": {"type": "string", "description": "可选；外部 Agent 自报的模型名称，仅作元数据"}
                }),
                &["locator"],
            ),
        ),
        write_tool(
            "deeptutor_reading_switch_material",
            "切换阅读材料",
            "在当前资料集内切换活动材料，并请求 DeepTutor 阅读器同步切换。",
            schema(
                json!({
                    "material_id": {"type": "string"}
                }),
                &["material_id"],
            ),
        ),
        write_tool(
            "deeptutor_reading_goto",
            "跳转阅读位置",
            "把阅读器跳转到当前材料的定位号；提供的引文必须能在原文中核验。",
            schema(
                json!({
                    "locator": {"type": "integer", "minimum": 1},
                    "quote": {"type": "string", "description": "可选；逐字原文，用于高亮"}
                }),
                &["locator"],
            ),
        ),
        write_tool(
            "deeptutor_reading_annotate",
            "创建阅读标注",
            "在当前材料创建逐字原文标注，并通知阅读器显示；外部来源会记录为 external_mcp。",
            schema(
                json!({
                    "locator": {"type": "integer", "minimum": 1},
                    "quote": {"type": "string"},
                    "note": {"type": "string"},
                    "color": {"type": "string", "enum": ["yellow", "green", "blue", "pink", "purple"]}
                }),
                &["locator", "quote"],
            ),
        ),
        read_only_tool(
            "deeptutor_reading_list_ocr_corrections",
            "列出 OCR 校正建议",
            "只读列出当前材料的 OCR 校正建议和审核状态；不会接受或拒绝建议。",
            schema(json!({}), &[]),
        ),
        write_tool(
            "deeptutor_reading_propose_ocr_correction",
            "提交 OCR 校正建议",
            "提交完整页 OCR 校正建议，必须引用当前 MCP 会话的 get_page_image evidence_id。仅创建 pending 建议，不会修改材料，必须由用户在 DeepTutor 中确认。",
            schema(
                json!({
                    "evidence_id": {"type": "string"},
                    "text": {"type": "string", "description": "完整页校正后的文本"},
                    "confidence": {"type": "number", "minimum": 0, "maximum": 1},
                    "summary": {"type": "string"},
                    "model_label": {"type": "string", "description": "可选；外部模型自报名称，仅作元数据"}
                }),
                &["evidence_id", "text", "confidence", "summary"],
            ),
        ),
    ]
}

pub(super) async fn call(
    server: &ReadingMcpServer,
    name: &str,
    arguments: &Value,
) -> CallToolResult {
    if name == "deeptutor_reading_get_page_image" {
        return match get_page_image(server, arguments).await {
            Ok((text, structured, encoded)) => {
                let mut result = CallToolResult::success(vec![
                    ContentBlock::text(text),
                    ContentBlock::image(encoded, "image/jpeg"),
                ]);
                result.structured_content = Some(structured);
                result
            }
            Err((code, message)) => tool_error(&code, message),
        };
    }
    let result = match name {
        "deeptutor_reading_get_context" => get_context(server),
        "deeptutor_reading_list_materials" => list_materials(server),
        "deeptutor_reading_outline" => outline(server, arguments),
        "deeptutor_reading_search_workspace" => search_workspace(server, arguments).await,
        "deeptutor_reading_search_material" => search_material(server, arguments).await,
        "deeptutor_reading_read_material" => read_material(server, arguments),
        "deeptutor_reading_switch_material" => switch_material(server, arguments).await,
        "deeptutor_reading_goto" => goto(server, arguments).await,
        "deeptutor_reading_annotate" => annotate(server, arguments).await,
        "deeptutor_reading_list_ocr_corrections" => list_ocr_corrections(server),
        "deeptutor_reading_propose_ocr_correction" => propose_ocr_correction(server, arguments),
        _ => Err((
            "reading_material_not_active".into(),
            format!("未知阅读工具：{name}"),
        )),
    };
    match result {
        Ok((text, structured)) => tool_success(text, structured),
        Err((code, message)) => tool_error(&code, message),
    }
}

fn write_tool(
    name: &'static str,
    title: &'static str,
    description: &'static str,
    input: Arc<serde_json::Map<String, Value>>,
) -> Tool {
    let mut tool = Tool::new(name, description, input).with_title(title);
    tool.annotations = Some(
        rmcp::model::ToolAnnotations::new()
            .read_only(false)
            .destructive(false)
            .idempotent(false)
            .open_world(false),
    );
    tool
}

fn active(server: &ReadingMcpServer) -> Result<ActiveReading, (String, String)> {
    let lease = server
        .active_lease()
        .map_err(|code| (code, "沉浸式阅读上下文未激活或租约已过期。".into()))?;
    if lease.expires_at <= crate::storage::now() {
        return Err((
            "reading_context_inactive".into(),
            "沉浸式阅读租约已过期，请重新进入阅读页面。".into(),
        ));
    }
    let state = server
        .resolve_state_for(&lease)
        .map_err(|code| (code, "当前阅读用户状态不可用。".into()))?;
    if !server
        .state
        .reading_mcp
        .current_lease()
        .is_some_and(|current| {
            current.lease_id == lease.lease_id
                && current.state_scope == lease.state_scope
                && current.user_id == lease.user_id
        })
    {
        return Err((
            "reading_context_inactive".into(),
            "阅读上下文已切换，请重新读取当前阅读状态。".into(),
        ));
    }
    let workspace = reading::workspace_record(&state, &lease.workspace_id).map_err(|error| {
        interface_error_owned(&error, "reading_context_stale", "当前阅读资料集不可用。")
    })?;
    if !workspace
        .get("tabs")
        .and_then(Value::as_array)
        .is_some_and(|tabs| {
            tabs.iter().any(|tab| {
                tab.get("material_id").and_then(Value::as_str) == Some(&lease.material_id)
            })
        })
    {
        return Err((
            "reading_material_forbidden".into(),
            "活动材料不属于当前阅读资料集。".into(),
        ));
    }
    let material = reading::material_record(&state, &lease.material_id).map_err(|error| {
        interface_error_owned(
            &error,
            "reading_material_not_active",
            "活动阅读材料不存在。",
        )
    })?;
    if material
        .get("revision")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        != lease.material_revision
    {
        return Err((
            "reading_context_stale".into(),
            "阅读材料版本已变化，请刷新阅读页面后重试。".into(),
        ));
    }
    let data = reading::load_material_data(&state, &lease.material_id).map_err(|error| {
        interface_error_owned(&error, "reading_context_stale", "无法读取活动材料正文。")
    })?;
    Ok(ActiveReading {
        state,
        lease,
        workspace,
        material,
        data,
    })
}

fn interface_error_owned(error: &ApiError, code: &str, fallback: &str) -> (String, String) {
    let (mapped, message) = interface_error(error);
    let stable = if mapped == "reading_context_inactive" && !code.is_empty() {
        code.to_string()
    } else {
        mapped
    };
    (
        stable,
        if message.is_empty() {
            fallback.into()
        } else {
            message
        },
    )
}

fn material_for(
    active: &ActiveReading,
    requested: Option<&str>,
) -> Result<(Value, Value), (String, String)> {
    let id = requested
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&active.lease.material_id);
    if !active
        .workspace
        .get("tabs")
        .and_then(Value::as_array)
        .is_some_and(|tabs| {
            tabs.iter()
                .any(|tab| tab.get("material_id").and_then(Value::as_str) == Some(id))
        })
    {
        return Err((
            "reading_material_forbidden".into(),
            "该材料不属于当前阅读资料集。".into(),
        ));
    }
    let record = reading::material_record(&active.state, id).map_err(|error| {
        interface_error_owned(&error, "reading_material_not_active", "阅读材料不存在。")
    })?;
    let data = reading::load_material_data(&active.state, id).map_err(|error| {
        interface_error_owned(&error, "reading_context_stale", "无法读取阅读材料正文。")
    })?;
    Ok((record, data))
}

fn material_summary(record: &Value, active_material_id: &str) -> Value {
    json!({
        "material_id": record.get("material_id").cloned()
            .or_else(|| record.get("id").cloned()).unwrap_or(Value::Null),
        "title": record.get("title").cloned()
            .or_else(|| record.get("filename").cloned()).unwrap_or_else(|| json!("阅读材料")),
        "filename": record.get("filename").cloned().unwrap_or(Value::Null),
        "source_kind": record.get("source_kind").cloned().unwrap_or_else(|| json!("file")),
        "status": record.get("status").cloned().unwrap_or_else(|| json!("unknown")),
        "unit": record.get("unit").cloned().unwrap_or_else(|| json!("section")),
        "unit_count": record.get("unit_count").cloned().unwrap_or_else(|| json!(0)),
        "revision": record.get("revision").cloned().unwrap_or_else(|| json!(1)),
        "active": record.get("material_id").and_then(Value::as_str) == Some(active_material_id)
    })
}

fn get_context(server: &ReadingMcpServer) -> ToolResult {
    let active = active(server)?;
    let index = reading::index::status(&active.state, &active.lease.workspace_id)
        .unwrap_or_else(|_| json!({"status": "unavailable"}));
    let unit_count = active
        .data
        .get("units")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let structured = json!({
        "kind": "reading_context",
        "lease_id": active.lease.lease_id,
        "state_scope": active.lease.state_scope,
        "user_id": active.lease.user_id,
        "workspace_id": active.lease.workspace_id,
        "workspace_title": active.workspace.get("title").cloned().unwrap_or(Value::Null),
        "material_id": active.lease.material_id,
        "material_revision": active.material.get("revision").cloned().unwrap_or_else(|| json!(1)),
        "locator": active.lease.locator,
        "unit": active.material.get("unit").cloned().unwrap_or_else(|| json!("section")),
        "unit_count": unit_count,
        "index": index,
        "lease_expires_at": active.lease.expires_at,
        "materials": active.workspace.get("tabs").cloned().unwrap_or_else(|| json!([]))
    });
    let text = format!(
        "当前阅读资料集：{}\n活动材料：{}（版本 {}，{} 个单元）\n当前定位：{}\n租约到期：{:.0}",
        active
            .workspace
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("阅读资料集"),
        active
            .material
            .get("title")
            .or_else(|| active.material.get("filename"))
            .and_then(Value::as_str)
            .unwrap_or("阅读材料"),
        active
            .material
            .get("revision")
            .and_then(Value::as_u64)
            .unwrap_or(1),
        unit_count,
        active.lease.locator,
        active.lease.expires_at
    );
    Ok((text, structured))
}

fn list_materials(server: &ReadingMcpServer) -> ToolResult {
    let active = active(server)?;
    let active_id = active.lease.material_id.as_str();
    let tabs = active
        .workspace
        .get("tabs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut rows = Vec::new();
    for tab in tabs {
        let Some(id) = tab.get("material_id").and_then(Value::as_str) else {
            continue;
        };
        if let Ok(record) = reading::material_record(&active.state, id) {
            rows.push(material_summary(&record, active_id));
        }
    }
    let text = rows
        .iter()
        .map(|row| {
            format!(
                "- {}{} [{}; {}; revision={}; id={}]",
                if row["active"].as_bool() == Some(true) {
                    "当前："
                } else {
                    ""
                },
                row["title"].as_str().unwrap_or("阅读材料"),
                row["source_kind"].as_str().unwrap_or("file"),
                row["status"].as_str().unwrap_or("unknown"),
                row["revision"].as_u64().unwrap_or(1),
                row["material_id"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok((
        if text.is_empty() {
            "当前资料集没有可读取的材料。".into()
        } else {
            text
        },
        json!({
            "kind": "reading_materials",
            "workspace_id": active.lease.workspace_id,
            "active_material_id": active.lease.material_id,
            "materials": rows
        }),
    ))
}

fn outline(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    let active = active(server)?;
    let requested = arguments.get("material_id").and_then(Value::as_str);
    let (record, data) = material_for(&active, requested)?;
    let units = data
        .get("units")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut rows = data
        .get("outline")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if rows.is_empty() {
        rows = units
            .iter()
            .enumerate()
            .filter_map(|(index, value)| {
                let text = value.as_str()?.trim();
                if text.is_empty() {
                    return None;
                }
                Some(json!({
                    "locator": index + 1,
                    "title": text.lines().next().unwrap_or("").chars().take(120).collect::<String>(),
                    "level": 1
                }))
            })
            .collect();
    }
    let unit = record
        .get("unit")
        .and_then(Value::as_str)
        .unwrap_or("section");
    let text = rows
        .iter()
        .take(200)
        .map(|row| {
            format!(
                "{}{} {}: {}",
                "  ".repeat(
                    row.get("level")
                        .and_then(Value::as_u64)
                        .unwrap_or(1)
                        .saturating_sub(1) as usize
                ),
                unit,
                row.get("locator").and_then(Value::as_u64).unwrap_or(1),
                row.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("(无标题)")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok((
        format!(
            "{}目录（{} 个{}）：\n{}{}",
            record
                .get("title")
                .or_else(|| record.get("filename"))
                .and_then(Value::as_str)
                .unwrap_or("阅读材料"),
            units.len(),
            unit,
            text,
            if rows.len() > 200 {
                "\n（目录已截断）"
            } else {
                ""
            }
        ),
        json!({
            "kind": "reading_outline",
            "material_id": record.get("material_id").cloned()
                .or_else(|| record.get("id").cloned()).unwrap_or(Value::Null),
            "material_revision": record.get("revision").cloned().unwrap_or_else(|| json!(1)),
            "unit_count": units.len(),
            "outline": rows
        }),
    ))
}

async fn search_workspace(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    search_with_material(server, arguments, None).await
}

async fn search_material(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    let requested = arguments.get("material_id").and_then(Value::as_str);
    search_with_material(server, arguments, requested).await
}

async fn search_with_material(
    server: &ReadingMcpServer,
    arguments: &Value,
    requested: Option<&str>,
) -> ToolResult {
    let active = active(server)?;
    let filter = requested
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(id) = filter.as_deref() {
        material_for(&active, Some(id))?;
    }
    let query = arguments
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if query.is_empty() || query.chars().count() > 4000 {
        return Err((
            "reading_context_inactive".into(),
            "检索问题不能为空且不能超过 4000 字符。".into(),
        ));
    }
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(8)
        .clamp(1, 20) as usize;
    let result = reading::index::search(
        &active.state,
        &active.lease.workspace_id,
        filter.as_deref(),
        query,
        limit,
        &CancellationToken::new(),
    )
    .await
    .map_err(|error| interface_error_owned(&error, "reading_context_stale", "检索失败。"))?;
    let hits = result
        .get("hits")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let text = format!(
        "检索方式：{}\n命中 {} 条。\n{}\n{}",
        result
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("keyword"),
        hits.len(),
        hits.iter()
            .take(limit)
            .map(|hit| {
                format!(
                    "- [p.{}] {}：{}",
                    hit.get("page").and_then(Value::as_u64).unwrap_or(0),
                    hit.get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("阅读材料"),
                    hit.get("snippet").and_then(Value::as_str).unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        result
            .get("warning")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(|value| format!("\n提示：{value}"))
            .unwrap_or_default()
    );
    Ok((
        text,
        json!({
            "kind": "reading_search",
            "workspace_id": active.lease.workspace_id,
            "material_id": filter,
            "query": query,
            "mode": result.get("mode").cloned().unwrap_or_else(|| json!("keyword")),
            "warning": result.get("warning").cloned().unwrap_or(Value::Null),
            "hits": hits,
            "truncated": result.get("truncated").cloned().unwrap_or_else(|| json!(false))
        }),
    ))
}

fn read_material(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    let active = active(server)?;
    let requested = arguments.get("material_id").and_then(Value::as_str);
    let (record, data) = material_for(&active, requested)?;
    let units = data
        .get("units")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let spec = if let Some(value) = arguments.get("locators") {
        value.clone()
    } else if let Some(value) = arguments.get("locator") {
        json!(value.to_string())
    } else {
        return Err((
            "reading_context_inactive".into(),
            "read_material 需要 locators，例如“12”“12-14”或“3,12,17”。".into(),
        ));
    };
    let locators = reading::parse_read_locators(&spec, units.len())
        .map_err(|message| ("reading_context_stale".into(), message))?;
    let unit = record
        .get("unit")
        .and_then(Value::as_str)
        .unwrap_or("section");
    let material_id = record
        .get("material_id")
        .or_else(|| record.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let revision = record.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let turn_material = reading::TurnMaterial {
        material_id: material_id.clone(),
        workspace_id: active.lease.workspace_id.clone(),
        record: record.clone(),
        data: data.clone(),
    };
    let mut remaining = 60_000usize;
    let mut rendered = Vec::new();
    let mut sources = Vec::new();
    let mut truncated = false;
    for locator in &locators {
        let text = units
            .get(locator.saturating_sub(1))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if remaining == 0 {
            truncated = true;
            break;
        }
        reading::revisions::remember_citation(&active.state, &turn_material, *locator, "")
            .map_err(|error| {
                interface_error_owned(&error, "reading_context_stale", "无法保存引用依据。")
            })?;
        let block = format!("[{unit} {locator}]\n{text}");
        let clipped = reading::truncate(&block, remaining);
        if clipped.chars().count() < block.chars().count() {
            truncated = true;
        }
        remaining = remaining.saturating_sub(clipped.chars().count());
        rendered.push(clipped);
        sources.push(json!({
            "type": "reading",
            "material_id": material_id,
            "material_revision": revision,
            "title": record.get("title").cloned().unwrap_or_else(|| json!("阅读材料")),
            "page": locator
        }));
    }
    if rendered.iter().all(|text| text.trim().is_empty()) {
        return Err((
            "reading_material_not_active".into(),
            "这些定位号没有可提取文本，可能是纯图片页。请调用 get_page_image。".into(),
        ));
    }
    if truncated {
        rendered.push("[内容已截断；请减少一次读取的定位号数量。]".into());
    }
    Ok((
        rendered.join("\n\n"),
        json!({
            "kind": "reading_read_material",
            "material_id": material_id,
            "material_revision": revision,
            "locators": locators,
            "truncated": truncated,
            "sources": sources
        }),
    ))
}

async fn get_page_image(
    server: &ReadingMcpServer,
    arguments: &Value,
) -> Result<(String, Value, String), (String, String)> {
    let active = active(server)?;
    let requested = arguments.get("material_id").and_then(Value::as_str);
    let (record, _) = material_for(&active, requested)?;
    let material_id = record
        .get("material_id")
        .or_else(|| record.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let locator = arguments
        .get("locator")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    if locator == 0 {
        return Err((
            "reading_context_inactive".into(),
            "get_page_image 需要有效 locator。".into(),
        ));
    }
    let revision = record.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let page = reading::revisions::ensure_page(&active.state, &material_id, locator)
        .await
        .map_err(|error| {
            interface_error_owned(&error, "reading_context_stale", "无法生成页面图片。")
        })?;
    if page.get("revision").and_then(Value::as_u64).unwrap_or(1) != revision
        || revision != active.lease.material_revision
    {
        return Err((
            "reading_context_stale".into(),
            "页面版本已变化，请刷新阅读器后重试。".into(),
        ));
    }
    let directory = reading::material_directory(&active.state, &material_id).map_err(|error| {
        interface_error_owned(&error, "reading_context_stale", "无法定位页面图片。")
    })?;
    let name = page.get("name").and_then(Value::as_str).ok_or_else(|| {
        (
            "ocr_evidence_invalid".into(),
            "页面图片名称缺失。".to_string(),
        )
    })?;
    let path = reading::safe_child(&directory, &format!("media/{name}")).map_err(|_| {
        (
            "ocr_evidence_invalid".into(),
            "页面图片路径无效。".to_string(),
        )
    })?;
    let bytes = std::fs::read(&path).map_err(|error| {
        (
            "ocr_evidence_invalid".into(),
            format!("无法读取页面图片：{error}"),
        )
    })?;
    if bytes.is_empty() || bytes.len() > 40 * 1024 * 1024 {
        return Err((
            "ocr_evidence_invalid".into(),
            "页面图片为空或超过 40 MB。".into(),
        ));
    }
    // 证据必须对应用户即将看到的字节；不能信任生成阶段读取的旧摘要。
    let page_sha256 = hex::encode(Sha256::digest(&bytes));
    let client = server.client_info();
    let model_label = arguments
        .get("model_label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(500).collect::<String>());
    let evidence_id = format!("evidence_{}", Uuid::new_v4());
    let evidence = json!({
        "source_kind": "external_mcp",
        "material_id": material_id,
        "locator": locator,
        "revision": revision,
        "lease_id": active.lease.lease_id,
        "state_scope": active.lease.state_scope,
        "user_id": active.lease.user_id,
        "mcp_session_id": server.mcp_session_id,
        "client_name": client.0,
        "client_version": client.1,
        "page_sha256": page_sha256,
        "image_sha256": page_sha256,
        "image_name": name,
        "model_label": model_label,
        "prompt_version": reading::revisions::EXTERNAL_PROMPT_VERSION,
        "created_at": crate::storage::now()
    });
    active
        .state
        .database
        .put_resource("reading_image_evidence", &evidence_id, &evidence)
        .map_err(|error| {
            (
                "ocr_evidence_invalid".into(),
                format!("无法保存页面证据：{error}"),
            )
        })?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let text = format!(
        "PDF 第 {locator} 页页面图片已返回。当前 OCR 文本：\n{}\n\n页面 SHA-256：{}\n证据 ID：{}",
        reading::unit_text(&active.data, locator).unwrap_or_default(),
        page_sha256,
        evidence_id
    );
    let structured = json!({
        "kind": "reading_page_image",
        "material_id": material_id,
        "material_revision": revision,
        "locator": locator,
        "page_sha256": page_sha256,
        "evidence_id": evidence_id,
        "mime_type": "image/jpeg",
        "source_kind": "external_mcp"
    });
    Ok((text, structured, encoded))
}

async fn switch_material(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    let active = active(server)?;
    let target_id = arguments
        .get("material_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                "reading_material_not_active".into(),
                "switch_material 需要 material_id。".into(),
            )
        })?;
    let (target, _) = material_for(&active, Some(target_id))?;
    let revision = target.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let result = server
        .state
        .reading_mcp
        .dispatch_action(
            &active.lease,
            json!({
                "action": "switch_material",
                "material_id": target_id,
                "material_revision": revision,
                "locator": 1
            }),
        )
        .await
        .map_err(|code| (code, "阅读器未连接或未及时确认切换。".into()))?;
    server
        .state
        .reading_mcp
        .update_active_lease(&active.lease.lease_id, target_id, revision, 1)
        .map_err(|code| (code, "阅读租约已失效。".into()))?;
    Ok((
        format!("已请求阅读器切换到材料 {target_id}。"),
        json!({
            "kind": "reading_reader_action",
            "action": "switch_material",
            "material_id": target_id,
            "material_revision": revision,
            "locator": 1,
            "ack": result
        }),
    ))
}

async fn goto(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    let active = active(server)?;
    let locator = arguments
        .get("locator")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let units = active
        .data
        .get("units")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if locator == 0 || locator > units.len() {
        return Err((
            "reading_context_stale".into(),
            format!("定位号必须在 1..{} 范围内。", units.len()),
        ));
    }
    let quote = arguments
        .get("quote")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let mut verified_quote = String::new();
    if !quote.is_empty() {
        verified_quote = reading::verified_selection(
            quote,
            units.get(locator - 1).and_then(Value::as_str).unwrap_or(""),
        );
        if verified_quote.is_empty() {
            return Err((
                "ocr_evidence_invalid".into(),
                "引文不是当前定位号中的逐字原文，未执行跳转。".into(),
            ));
        }
    }
    let result = server
        .state
        .reading_mcp
        .dispatch_action(
            &active.lease,
            json!({
                "action": "goto",
                "material_id": active.lease.material_id,
                "material_revision": active.lease.material_revision,
                "locator": locator,
                "quote": verified_quote
            }),
        )
        .await
        .map_err(|code| (code, "阅读器未连接或未及时确认跳转。".into()))?;
    server
        .state
        .reading_mcp
        .update_active_lease(
            &active.lease.lease_id,
            &active.lease.material_id,
            active.lease.material_revision,
            locator as u64,
        )
        .map_err(|code| (code, "阅读租约已失效。".into()))?;
    Ok((
        format!("阅读器已跳转到定位 {locator}。"),
        json!({
            "kind": "reading_reader_action",
            "action": "goto",
            "material_id": active.lease.material_id,
            "material_revision": active.lease.material_revision,
            "locator": locator,
            "quote": verified_quote,
            "ack": result
        }),
    ))
}

async fn annotate(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    let active = active(server)?;
    let locator = arguments
        .get("locator")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let units = active
        .data
        .get("units")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let requested_text = units
        .get(locator.saturating_sub(1))
        .and_then(Value::as_str)
        .unwrap_or("");
    let quote = arguments
        .get("quote")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if locator == 0 || locator > units.len() || quote.is_empty() {
        return Err((
            "reading_context_stale".into(),
            "annotate 需要有效 locator 和逐字原文 quote。".into(),
        ));
    }
    let verified_quote = reading::verified_selection(quote, requested_text);
    if verified_quote.is_empty() {
        return Err((
            "ocr_evidence_invalid".into(),
            "引文不是当前定位号中的逐字原文，没有创建标注。".into(),
        ));
    }
    let color = match arguments.get("color").and_then(Value::as_str) {
        Some(value @ ("yellow" | "green" | "blue" | "pink" | "purple")) => value,
        _ => "yellow",
    };
    let annotation_id = format!("ann_{}", Uuid::new_v4().simple());
    let now = crate::storage::now();
    let annotation = json!({
        "annotation_id": annotation_id.clone(),
        "locator": locator,
        "material_revision": active.lease.material_revision,
        "kind": "highlight",
        "color": color,
        "quote": verified_quote,
        "note": arguments.get("note").and_then(Value::as_str).unwrap_or("").chars().take(20_000).collect::<String>(),
        "rects": [],
        "source_anchor": "",
        "selectors": [],
        "resolution": "resolved",
        "author": "external_mcp",
        "source_kind": "external_mcp",
        "created_at": now,
        "updated_at": now
    });
    active
        .state
        .database
        .put_resource(
            &reading::annotation_domain(&active.lease.material_id),
            &annotation_id,
            &annotation,
        )
        .map_err(|error| {
            (
                "reading_context_stale".into(),
                format!("保存标注失败：{error}"),
            )
        })?;
    let result = match server
        .state
        .reading_mcp
        .dispatch_action(
            &active.lease,
            json!({
                "action": "annotate",
                "material_id": active.lease.material_id,
                "material_revision": active.lease.material_revision,
                "locator": locator,
                "quote": verified_quote,
                "annotation": annotation
            }),
        )
        .await
    {
        Ok(result) => result,
        Err(code) => {
            let _ = active.state.database.delete_resource(
                &reading::annotation_domain(&active.lease.material_id),
                &annotation_id,
            );
            return Err((code, "阅读器未连接或未及时确认标注。".into()));
        }
    };
    Ok((
        format!("已在定位 {locator} 创建外部 MCP 标注。"),
        json!({
            "kind": "reading_reader_action",
            "action": "annotate",
            "material_id": active.lease.material_id,
            "material_revision": active.lease.material_revision,
            "locator": locator,
            "quote": verified_quote,
            "annotation": annotation,
            "ack": result
        }),
    ))
}

fn list_ocr_corrections(server: &ReadingMcpServer) -> ToolResult {
    let active = active(server)?;
    let connection = active.state.database.connect().map_err(|error| {
        (
            "reading_context_stale".into(),
            format!("无法读取 OCR 校正建议：{error}"),
        )
    })?;
    let mut statement = connection
        .prepare(
            "SELECT payload_json FROM reading_ocr_corrections
             WHERE material_id=?1 ORDER BY created_at DESC",
        )
        .map_err(|error| {
            (
                "reading_context_stale".into(),
                format!("无法准备 OCR 校正查询：{error}"),
            )
        })?;
    let rows = statement
        .query_map([active.lease.material_id.as_str()], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|error| {
            (
                "reading_context_stale".into(),
                format!("无法查询 OCR 校正建议：{error}"),
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            (
                "reading_context_stale".into(),
                format!("无法读取 OCR 校正建议：{error}"),
            )
        })?;
    let items = rows
        .into_iter()
        .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
        .collect::<Vec<_>>();
    let pending = items
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("pending"))
        .count();
    Ok((
        format!(
            "当前材料共有 {} 条 OCR 校正建议，其中 {pending} 条待审核。",
            items.len()
        ),
        json!({
            "kind": "reading_ocr_corrections",
            "material_id": active.lease.material_id,
            "material_revision": active.lease.material_revision,
            "pending_count": pending,
            "items": items
        }),
    ))
}

fn propose_ocr_correction(server: &ReadingMcpServer, arguments: &Value) -> ToolResult {
    let active = active(server)?;
    let evidence_id = arguments
        .get("evidence_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let text = arguments.get("text").and_then(Value::as_str).unwrap_or("");
    let summary = arguments
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("");
    let confidence = arguments
        .get("confidence")
        .and_then(Value::as_f64)
        .ok_or_else(|| {
            (
                "ocr_evidence_invalid".into(),
                "confidence 必须是 0 到 1 之间的数值。".into(),
            )
        })?;
    let model_label = arguments.get("model_label").and_then(Value::as_str);
    let correction = reading::revisions::propose_external(
        &active.state,
        &reading::TurnMaterial {
            material_id: active.lease.material_id.clone(),
            workspace_id: active.lease.workspace_id.clone(),
            record: active.material.clone(),
            data: active.data.clone(),
        },
        reading::revisions::ExternalCorrection {
            evidence_id,
            text,
            confidence,
            summary,
            model_label,
            mcp_session_id: &server.mcp_session_id,
            lease_id: &active.lease.lease_id,
            state_scope: &active.lease.state_scope,
            user_id: &active.lease.user_id,
        },
    )
    .map_err(|error| {
        interface_error_owned(&error, "ocr_evidence_invalid", "无法提交 OCR 校正建议。")
    })?;
    server.state.reading_mcp.broadcast_ocr_changed(
        &active.lease.lease_id,
        &active.lease.state_scope,
        &active.lease.user_id,
        &active.lease.workspace_id,
        &active.lease.material_id,
        active.lease.material_revision,
    );
    Ok((
        format!(
            "已保存第 {} 页的 OCR 校正建议，等待用户在 DeepTutor 中确认。当前检索文本尚未改变。",
            correction
                .get("locator")
                .and_then(Value::as_u64)
                .unwrap_or(0)
        ),
        json!({
            "kind": "reading_ocr_correction_proposed",
            "material_id": active.lease.material_id,
            "material_revision": active.lease.material_revision,
            "correction": correction
        }),
    ))
}
