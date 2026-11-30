# 沉浸式阅读 MCP 服务

[Tauri 纯 Rust 桌面版](DESKTOP_TAURI.md) · [阅读混合检索与 OCR 校正](READING_HYBRID_OCR.md)

DeepTutor 既是 MCP 客户端，也为当前沉浸式阅读上下文提供本机 MCP 服务。
外部 Agent 负责自己的语言模型、Agent 循环、视觉推理和工具编排；DeepTutor
只提供阅读资料、正文、页面图片、混合检索、向量模型和待审核 OCR 建议。

该功能不启动 Python 或 Node.js。MCP 服务是 Rust 主进程的一部分，外部 Agent
通过发行目录内的 `DeepTutorMCP.exe --stdio` 接入。

## 启动与发现

1. 启动 `DeepTutor.exe`。主进程在 `127.0.0.1` 的动态端口启动 MCP HTTP 服务。
2. 打开沉浸式阅读并停留在一个有效阅读页面。前端建立 30 秒阅读租约，每 10 秒
   心跳一次。
3. 外部 Agent 通过 `DeepTutorMCP.exe --stdio` 启动桥接程序。桥接程序读取发现文件，
   将 stdio JSON-RPC 转发到本机 HTTP 服务。
4. 离开阅读器、切换用户、应用退出或租约过期后，工具调用返回
   `reading_context_inactive`。退出应用会删除运行中的服务和令牌。

发现文件只包含 PID、端口、回环 URL、令牌相对路径和启动时间：

```text
<安装目录>/
├── DeepTutor.exe
├── DeepTutorMCP.exe
├── data/
│   ├── private/reading-mcp.token
│   └── runtime/reading-mcp.json
└── logs/mcp-bridge.log
```

发现文件固定要求 `http://127.0.0.1:<port>/mcp` 和安装目录内的相对令牌路径。
桥接程序拒绝绝对路径、目录穿越、非回环地址和非 `/mcp` 地址。HTTP 服务只绑定
回环接口，`/mcp` 与 `/health` 都要求 256 位随机 Bearer token。令牌不会进入前端、
设置接口、日志或便携 ZIP。

## 外部 Agent 配置

设置 → 功能与集成 → 阅读 MCP 会显示服务状态、桥接程序绝对路径和可复制配置。

Codex：

```toml
[mcp_servers.deeptutor-reading]
command = "D:\\path\\with spaces\\DeepTutor\\DeepTutorMCP.exe"
args = ["--stdio"]
```

Claude Code：

```powershell
claude mcp add deeptutor-reading -- "D:\path\with spaces\DeepTutor\DeepTutorMCP.exe" --stdio
```

先启动 DeepTutor 并打开沉浸式阅读，再启动或重连外部 Agent。桥接程序不会自动
启动 DeepTutor，也不会在服务不可用时无限等待。

## 工具

所有工具使用 `deeptutor_reading_` 前缀。`tools/list` 在任何时候都可以完成，
便于客户端注册；实际工具调用必须存在有效租约。

| 工具 | 类型 | 行为 |
| --- | --- | --- |
| `get_context` | 只读 | 当前资料集、活动材料、版本、定位号、索引状态和租约到期时间 |
| `list_materials` | 只读 | 仅列出当前资料集材料 |
| `outline` | 只读 | 当前或当前资料集内指定材料的目录和定位号 |
| `search_workspace` | 只读 | 页向量、段落向量、RRF 与关键词降级的资料集检索 |
| `search_material` | 只读 | 当前或当前资料集内指定材料的检索 |
| `read_material` | 只读 | 按定位号、范围或列表读取权威正文 |
| `get_page_image` | 只读 | 渲染 PDF 页面，返回图片、OCR 文本、页哈希和证据 ID |
| `switch_material` | 受限写入 | 在当前资料集内切换材料并同步阅读器 |
| `goto` | 受限写入 | 跳转当前材料定位号；引文必须能在原文中核验 |
| `annotate` | 受限写入 | 创建逐字标注并通知阅读器显示 |
| `list_ocr_corrections` | 只读 | 列出当前材料 OCR 建议和审核状态 |
| `propose_ocr_correction` | 受限写入 | 创建待人工确认的完整页 OCR 建议 |

只读工具可以指定当前资料集内的 `material_id`，但会验证材料归属。写工具只作用于
租约的当前材料。外部 Agent 不能切换资料集、访问任意文件、执行命令、写普通笔记、
修改设置、接受或拒绝 OCR 建议。

检索继续使用现有阅读索引、请求节流、429 退避和增量嵌入。向量模型读取 DeepTutor
的用户配置，不要求外部 Agent 提供密钥。向量服务不可用时返回关键词结果和警告。

## 租约与界面动作

阅读页面通过受登录态保护的接口维护租约：

| 方法与路径 | 行为 |
| --- | --- |
| `POST /api/reading/mcp/lease` | 注册当前阅读上下文，替换旧租约 |
| `PATCH /api/reading/mcp/lease` | 10 秒心跳并同步材料、版本和定位号 |
| `DELETE /api/reading/mcp/lease?lease_id=...` | 离开页面时释放租约 |
| `GET /api/reading/mcp/status` | 设置页和诊断状态 |
| `GET /api/reading/mcp/events?lease_id=...` | 阅读器 SSE 动作通道 |
| `POST /api/reading/mcp/actions/{event_id}/ack` | 阅读器确认动作已执行 |

`switch_material` 和 `goto` 会等待阅读器 ACK，最长 3 秒。没有事件订阅者时返回
`reader_ui_unavailable`，超时返回 `reader_action_timeout`。旧租约不能抢回活动
上下文；其心跳返回 `reading_context_replaced`。

`annotate` 只在阅读器确认显示后保留标注，失败会撤销已写入的标注。MCP 不创建普通
聊天会话，也不修改现有会话绑定。

## 外部 OCR 校正

1. 外部 Agent 调用 `get_page_image`。DeepTutor 渲染当前页并在
   `reading_image_evidence` 保存 `source_kind=external_mcp`、材料、版本、租约、
   MCP 会话、客户端名称/版本、页 SHA-256、提示词版本和时间。
2. 外部 Agent 对照图片与当前 OCR，调用 `propose_ocr_correction` 提交完整页文本、
   置信度、摘要和证据 ID；可附自报 `model_label`，但该字段不能覆盖 DeepTutor 模型配置。
3. 服务重新计算当前页图哈希，并核对材料 ID、版本、租约、用户状态范围、MCP 会话和
   哈希。任一不一致都拒绝。
4. 只写入 `status=pending` 的 `reading_ocr_corrections`，不修改材料。服务广播
   `ocr_corrections_changed`，阅读器审核面板立即刷新。
5. 用户必须在 `ReadingOcrReview` 中确认。确认后提升材料版本、只修改该页检索文本、
   重新校验旧引用和标注，并只重建该页向量。外部 Agent 没有接受或拒绝工具。

原始 OCR、原始页面图片、建议文本、模型/客户端信息、提示词版本、置信度和审核历史
都会保留。自报置信度不是经过校准的识别准确率。

## 自检与验证

启动 DeepTutor 后运行：

```powershell
.\DeepTutorMCP.exe --check
```

成功后输出单行 JSON，至少包含：

```json
{
  "ok": true,
  "service": "deeptutor-reading-mcp",
  "tool_count": 12,
  "context_active": false,
  "context_error": "reading_context_inactive"
}
```

没有打开阅读页面时 `context_active=false` 是预期结果，说明工具不会在无租约时执行。
打开阅读页面后再次运行，`context_active=true`，并可通过实际 MCP 会话调用上下文工具。

`scripts/verify_portable.ps1 -SmokeTest` 会启动最终发行 EXE，检查：

- 主进程和 MCP 服务均启动；
- 发现文件严格指向回环地址，令牌位于 `data/private`；
- `DeepTutorMCP.exe --check` 返回 `ok=true`、12 个工具和无租约错误码；
- 所有 MCP 运行时文件均位于隔离便携副本，不进入发行载荷。

常用诊断位置：

| 路径 | 内容 |
| --- | --- |
| `data/runtime/reading-mcp.json` | 当前进程、端口、URL 和令牌相对路径 |
| `data/private/reading-mcp.token` | 本进程随机 Bearer token |
| `logs/desktop.log` | 主进程与 MCP 服务启动、关闭和错误 |
| `logs/mcp-bridge.log` | 桥接健康检查、令牌刷新和调用错误 |

## 错误码

| 错误码 | 含义 |
| --- | --- |
| `reading_context_inactive` | 没有租约、租约过期或用户不匹配 |
| `reading_context_stale` | 材料或版本已变化，需要重新获取上下文 |
| `reading_material_not_active` | 请求材料不是当前活动材料 |
| `reading_material_forbidden` | 材料不在当前资料集 |
| `reader_ui_unavailable` | 阅读器没有订阅动作事件 |
| `reader_action_timeout` | 阅读器未在 3 秒内确认动作 |
| `ocr_evidence_invalid` | 页面证据缺失、页图无法读取或哈希不匹配 |
| `deep_tutor_unavailable` | 桥接程序找不到服务或发现文件过期 |

## 安全边界

- HTTP 只监听 `127.0.0.1`，不提供局域网或公网监听选项。
- 桥接程序 stdout 只输出合法 MCP JSON-RPC，诊断写入安装目录日志。
- 令牌只在主进程和桥接程序之间通过安装目录私有文件传递。
- 工具按当前登录用户对应的 SQLite 数据库执行，不跨用户回退。
- MCP 服务不提供文件系统、命令执行、普通聊天、笔记写入或设置修改工具。
- 外部 Agent 只能提交 OCR 建议，不能绕过用户确认修改材料。
