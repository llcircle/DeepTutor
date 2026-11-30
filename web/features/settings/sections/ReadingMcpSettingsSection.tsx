"use client";

import { useCallback, useEffect, useState } from "react";
import { Check, Copy, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  SettingRow,
  SettingSection,
  SettingsPageHeader,
} from "@/components/settings/shared";
import { copyText } from "@/lib/clipboard";
import {
  getReadingMcpStatus,
  type ReadingMcpStatus,
} from "@/lib/reading-mcp-api";

function formatSeconds(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0";
  return Math.ceil(value).toLocaleString();
}

function bridgeConfig(status: ReadingMcpStatus | null): {
  codex: string;
  claude: string;
} {
  const bridge = status?.bridgePath?.trim() ?? "";
  if (!bridge) return { codex: "", claude: "" };
  return {
    codex: [
      "[mcp_servers.deeptutor-reading]",
      `command = ${JSON.stringify(bridge)}`,
      'args = ["--stdio"]',
      "",
    ].join("\n"),
    claude: `claude mcp add deeptutor-reading -- "${bridge}" --stdio`,
  };
}

export default function ReadingMcpSettingsSection() {
  const { t, i18n } = useTranslation();
  const zh = i18n.language?.toLowerCase().startsWith("zh");
  const [status, setStatus] = useState<ReadingMcpStatus | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [revision, setRevision] = useState(0);
  const [copied, setCopied] = useState<"codex" | "claude" | "">("");

  useEffect(() => {
    const controller = new AbortController();
    getReadingMcpStatus(controller.signal)
      .then((next) => {
        if (controller.signal.aborted) return;
        setStatus(next);
        setError("");
      })
      .catch((caught) => {
        if (controller.signal.aborted) return;
        setError(
          caught instanceof Error
            ? caught.message
            : zh
              ? "无法读取阅读 MCP 状态。"
              : "Unable to load Reading MCP status.",
        );
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [revision, zh]);

  useEffect(() => {
    const timer = window.setInterval(() => {
      setRevision((value) => value + 1);
    }, 5_000);
    return () => window.clearInterval(timer);
  }, []);

  const config = bridgeConfig(status);
  const copy = useCallback(
    async (kind: "codex" | "claude") => {
      const value = config[kind];
      if (!value) return;
      try {
        await copyText(value);
        setCopied(kind);
        window.setTimeout(() => setCopied(""), 1_500);
      } catch (caught) {
        setError(
          caught instanceof Error
            ? caught.message
            : zh
              ? "复制失败。"
              : "Copy failed.",
        );
      }
    },
    [config, zh],
  );

  const lease = status?.lease;
  const online = status?.online === true;
  const stateText = !online
    ? zh
      ? "服务未启动"
      : "Service is not running"
    : lease
      ? zh
        ? "沉浸式阅读上下文已激活"
        : "Immersive reading context is active"
      : zh
        ? "服务在线，等待沉浸式阅读上下文"
        : "Online, waiting for an immersive reading context";

  return (
    <div data-settings-page="reading-mcp">
      <SettingsPageHeader
        title={t("Reading MCP")}
        description={
          zh
            ? "让 Codex、Claude Code 等外部 Agent 只读当前沉浸式阅读的文档，并可提交待人工确认的 OCR 校正建议。"
            : "Let external agents such as Codex and Claude Code read the document open in immersive reading and submit OCR corrections for manual review."
        }
        actions={
          <button
            type="button"
            onClick={() => setRevision((value) => value + 1)}
            disabled={loading}
            className="inline-flex items-center gap-2 rounded-lg border border-[var(--border)] px-3 py-2 text-[12px] font-medium hover:bg-[var(--accent)] disabled:opacity-50"
          >
            <RefreshCw size={14} className={loading ? "animate-spin" : ""} />
            {zh ? "刷新" : "Refresh"}
          </button>
        }
      />

      {error && (
        <div
          role="alert"
          className="mb-6 rounded-lg border border-[var(--destructive)]/30 bg-[var(--destructive)]/5 px-3 py-2 text-xs text-[var(--destructive)]"
        >
          {error}
        </div>
      )}

      <SettingSection
        title={zh ? "服务状态" : "Service status"}
        description={zh ? stateText : stateText}
      >
        <div className="grid gap-4 py-5 sm:grid-cols-2 lg:grid-cols-4">
          {[
            {
              label: zh ? "运行状态" : "Status",
              value: online ? (zh ? "在线" : "Online") : zh ? "离线" : "Offline",
              tone: online ? "text-emerald-600" : "text-red-600",
            },
            {
              label: zh ? "活动 MCP 会话" : "Active MCP sessions",
              value: String(status?.activeSessions ?? 0),
              tone: "",
            },
            {
              label: zh ? "事件订阅" : "Event subscribers",
              value: String(status?.eventSubscribers ?? 0),
              tone: "",
            },
            {
              label: zh ? "租约剩余" : "Lease remaining",
              value: `${formatSeconds(status?.leaseRemainingSeconds ?? 0)} s`,
              tone: "",
            },
          ].map((item) => (
            <div
              key={item.label}
              className="rounded-xl border border-[var(--border)]/60 px-4 py-3"
            >
              <div className="text-[11px] font-medium text-[var(--muted-foreground)]">
                {item.label}
              </div>
              <div className={`mt-1.5 text-[15px] font-semibold ${item.tone}`}>
                {item.value}
              </div>
            </div>
          ))}
        </div>
        <SettingRow
          title={zh ? "本地 HTTP 地址" : "Local HTTP address"}
          description={
            zh
              ? "服务仅绑定 127.0.0.1，并同时要求 MCP Bearer token。外部客户端应使用下方的 stdio 桥接程序，不要直接访问该地址。"
              : "The service binds only to 127.0.0.1 and also requires the MCP bearer token. External clients should use the stdio bridge below instead of calling this address directly."
          }
          control={
            <code className="max-w-[420px] break-all rounded-md bg-[var(--muted)] px-2.5 py-1.5 text-[12px]">
              {status?.url || "-"}
            </code>
          }
        />
        <SettingRow
          title={zh ? "当前资料集" : "Active collection"}
          description={
            lease
              ? `${lease.workspaceId} · ${lease.materialId} · revision ${lease.materialRevision} · locator ${lease.locator}`
              : zh
                ? "打开沉浸式阅读后才会建立上下文；离开阅读页面会立即删除租约。"
                : "A context exists only while immersive reading is open; leaving the reader deletes the lease."
          }
          control={
            <span className="rounded-full border border-[var(--border)] px-2.5 py-1 text-[11px] text-[var(--muted-foreground)]">
              {lease ? (zh ? "已激活" : "Active") : zh ? "等待阅读" : "Waiting for reader"}
            </span>
          }
        />
        <SettingRow
          title={zh ? "桥接程序" : "Bridge executable"}
          description={
            zh
              ? "外部 Agent 通过此程序以 stdio MCP 方式接入。桥接程序只转发到本机服务，不会自动启动 DeepTutor。"
              : "External agents connect over stdio through this executable. It only forwards to the local service and never starts DeepTutor itself."
          }
          control={
            <code className="max-w-[420px] break-all rounded-md bg-[var(--muted)] px-2.5 py-1.5 text-[12px]">
              {status?.bridgePath || "-"}
            </code>
          }
        />
        {status?.lastError && (
          <SettingRow
            title={zh ? "最近错误" : "Last error"}
            description={status.lastError}
            control={null}
          />
        )}
      </SettingSection>

      <SettingSection
        title={zh ? "接入外部 Agent" : "Connect an external agent"}
        description={
          zh
            ? "先打开沉浸式阅读，再把以下配置加入外部 Agent。令牌不会显示或复制到页面中。"
            : "Open immersive reading first, then add one of these configurations to the external agent. The token is never shown or copied here."
        }
      >
        {[
          {
            key: "codex" as const,
            title: "Codex",
            value: config.codex,
          },
          {
            key: "claude" as const,
            title: "Claude Code",
            value: config.claude,
          },
        ].map((item) => (
          <div
            key={item.key}
            className="border-t border-[color-mix(in_srgb,var(--border)_50%,transparent)] py-5 first:border-t-0"
          >
            <div className="mb-2 flex items-center justify-between gap-3">
              <div className="text-[14px] font-medium">{item.title}</div>
              <button
                type="button"
                disabled={!item.value}
                onClick={() => void copy(item.key)}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] px-2.5 py-1.5 text-[11px] hover:bg-[var(--accent)] disabled:opacity-40"
              >
                {copied === item.key ? <Check size={13} /> : <Copy size={13} />}
                {copied === item.key
                  ? zh
                    ? "已复制"
                    : "Copied"
                  : zh
                    ? "复制配置"
                    : "Copy config"}
              </button>
            </div>
            <pre className="overflow-x-auto rounded-xl bg-[var(--muted)] p-3 text-[12px] leading-relaxed">
              <code>{item.value || (zh ? "正在读取桥接程序路径…" : "Loading bridge path…")}</code>
            </pre>
          </div>
        ))}
      </SettingSection>

      <SettingSection
        title={zh ? "边界与数据位置" : "Boundaries and storage"}
        description={
          zh
            ? "外部 Agent 不能切换资料集、读取任意文件、执行命令、写普通笔记或接受 OCR 校正。所有运行时文件都在安装目录内。"
            : "External agents cannot switch collections, access arbitrary files, execute commands, write ordinary notes, or accept OCR corrections. All runtime files stay inside the installation directory."
        }
      >
        <dl className="space-y-3 py-5 text-[12px]">
          <div className="flex flex-col gap-1 sm:flex-row sm:justify-between">
            <dt className="text-[var(--muted-foreground)]">
              {zh ? "MCP 发现文件" : "MCP discovery file"}
            </dt>
            <dd><code>data/runtime/reading-mcp.json</code></dd>
          </div>
          <div className="flex flex-col gap-1 sm:flex-row sm:justify-between">
            <dt className="text-[var(--muted-foreground)]">
              {zh ? "私有令牌" : "Private token"}
            </dt>
            <dd><code>data/private/reading-mcp.token</code></dd>
          </div>
          <div className="flex flex-col gap-1 sm:flex-row sm:justify-between">
            <dt className="text-[var(--muted-foreground)]">
              {zh ? "桥接日志" : "Bridge log"}
            </dt>
            <dd><code>logs/mcp-bridge.log</code></dd>
          </div>
        </dl>
      </SettingSection>
    </div>
  );
}
