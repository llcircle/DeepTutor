import { apiFetch, apiUrl } from "@/lib/api";

const BASE = "/api/reading/mcp";

export const READING_OCR_CORRECTIONS_EVENT =
  "dt:reading-ocr-corrections-changed";

export interface ReadingMcpLease {
  leaseId: string;
  stateScope: string;
  userId: string;
  workspaceId: string;
  materialId: string;
  materialRevision: number;
  locator: number;
  issuedAt: number;
  updatedAt: number;
  expiresAt: number;
}

export interface ReadingMcpStatus {
  online: boolean;
  url: string | null;
  bridgePath: string;
  activeSessions: number;
  eventSubscribers: number;
  lease: ReadingMcpLease | null;
  leaseRemainingSeconds: number;
  lastError: string | null;
}

export interface ReadingMcpLeaseInput {
  workspaceId: string;
  materialId: string;
  materialRevision: number;
  locator: number;
}

export interface ReaderMcpActionEvent {
  type: "reader_action";
  event_id: string;
  lease_id: string;
  state_scope: string;
  user_id: string;
  workspace_id: string;
  action: "goto" | "annotate" | "switch_material";
  material_id: string;
  material_revision: number;
  locator?: number;
  quote?: string;
  annotation?: Record<string, unknown>;
}

export interface OcrCorrectionsChangedEvent {
  type: "ocr_corrections_changed";
  lease_id: string;
  state_scope: string;
  user_id: string;
  workspace_id: string;
  material_id: string;
  material_revision: number;
}

async function messageFrom(response: Response): Promise<string> {
  try {
    const body = (await response.json()) as {
      detail?: unknown;
      message?: unknown;
    };
    if (typeof body.detail === "string" && body.detail) return body.detail;
    if (typeof body.message === "string" && body.message) return body.message;
    if (body.detail && typeof body.detail === "object") {
      const detail = body.detail as { message?: unknown };
      if (typeof detail.message === "string" && detail.message) {
        return detail.message;
      }
    }
  } catch {
    // Non-JSON errors keep the status line below.
  }
  return `请求失败：HTTP ${response.status}`;
}

async function unwrap<T>(response: Response): Promise<T> {
  if (!response.ok) throw new Error(await messageFrom(response));
  return (await response.json()) as T;
}

function requestBody(input: ReadingMcpLeaseInput) {
  return JSON.stringify(input);
}

const JSON_HEADERS = { "Content-Type": "application/json" };

export async function registerReadingMcpLease(
  input: ReadingMcpLeaseInput,
): Promise<ReadingMcpLease> {
  const payload = await unwrap<{ lease: ReadingMcpLease }>(
    await apiFetch(apiUrl(`${BASE}/lease`), {
      method: "POST",
      headers: JSON_HEADERS,
      body: requestBody(input),
      cache: "no-store",
    }),
  );
  return payload.lease;
}

export async function heartbeatReadingMcpLease(
  leaseId: string,
  input: ReadingMcpLeaseInput,
): Promise<ReadingMcpLease> {
  const payload = await unwrap<{ lease: ReadingMcpLease }>(
    await apiFetch(apiUrl(`${BASE}/lease`), {
      method: "PATCH",
      headers: JSON_HEADERS,
      body: JSON.stringify({ lease_id: leaseId, ...input }),
      cache: "no-store",
    }),
  );
  return payload.lease;
}

export async function releaseReadingMcpLease(
  leaseId: string,
  keepalive = false,
): Promise<void> {
  const query = new URLSearchParams({ lease_id: leaseId });
  const response = await apiFetch(apiUrl(`${BASE}/lease?${query}`), {
    method: "DELETE",
    keepalive,
    cache: "no-store",
    skipAuthRedirect: true,
  });
  if (!response.ok) throw new Error(await messageFrom(response));
}

export async function getReadingMcpStatus(
  signal?: AbortSignal,
): Promise<ReadingMcpStatus> {
  return unwrap(
    await apiFetch(apiUrl(`${BASE}/status`), {
      cache: "no-store",
      signal,
    }),
  );
}

export async function acknowledgeReadingMcpAction(
  eventId: string,
  success: boolean,
): Promise<void> {
  const response = await apiFetch(
    apiUrl(`${BASE}/actions/${encodeURIComponent(eventId)}/ack`),
    {
      method: "POST",
      headers: JSON_HEADERS,
      body: JSON.stringify({ success }),
      cache: "no-store",
      skipAuthRedirect: true,
    },
  );
  if (!response.ok) throw new Error(await messageFrom(response));
}

export function readingMcpEventsUrl(leaseId: string): string {
  const query = new URLSearchParams({ lease_id: leaseId });
  return apiUrl(`${BASE}/events?${query}`);
}
