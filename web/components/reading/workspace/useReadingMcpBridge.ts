"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import { READER_ACTION_EVENT } from "@/lib/reading-reader-action";
import {
  acknowledgeReadingMcpAction,
  heartbeatReadingMcpLease,
  READING_OCR_CORRECTIONS_EVENT,
  readingMcpEventsUrl,
  registerReadingMcpLease,
  releaseReadingMcpLease,
  type OcrCorrectionsChangedEvent,
  type ReaderMcpActionEvent,
  type ReadingMcpLease,
  type ReadingMcpLeaseInput,
} from "@/lib/reading-mcp-api";

const HEARTBEAT_INTERVAL_MS = 10_000;
const LOCATOR_DEBOUNCE_MS = 350;

interface ReadingMcpBridgeInput {
  workspaceId: string;
  materialId: string | null;
  materialRevision: number | null;
  locator: number;
  enabled: boolean;
}

function leaseInput(input: ReadingMcpBridgeInput): ReadingMcpLeaseInput | null {
  if (
    !input.enabled ||
    !input.materialId ||
    !Number.isInteger(input.materialRevision) ||
    Number(input.materialRevision) < 1
  ) {
    return null;
  }
  return {
    workspaceId: input.workspaceId,
    materialId: input.materialId,
    materialRevision: Number(input.materialRevision),
    locator: Math.max(1, Math.trunc(input.locator || 1)),
  };
}

function signature(input: ReadingMcpLeaseInput): string {
  return [
    input.workspaceId,
    input.materialId,
    input.materialRevision,
    input.locator,
  ].join(":");
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function leaseIsInactive(message: string): boolean {
  return (
    message.includes("租约已失效") ||
    message.includes("reading_context_inactive") ||
    message.includes("重新进入")
  );
}

function leaseWasReplaced(message: string): boolean {
  return (
    message.includes("已被其他阅读页面接管") ||
    message.includes("reading_context_replaced")
  );
}

/**
 * Bridges the active on-screen reader to the local reading MCP service.
 *
 * The lease is the authority for who may call MCP tools and which material is
 * active. It is renewed only while a real reader surface is mounted; route
 * cleanup deletes it immediately. Reader UI commands arrive over SSE and are
 * forwarded through the existing DOM seam so the reader and workspace remain
 * decoupled.
 */
export function useReadingMcpBridge(input: ReadingMcpBridgeInput) {
  const inputRef = useRef(input);
  const leaseRef = useRef<ReadingMcpLease | null>(null);
  const lastSentRef = useRef("");
  const mountedRef = useRef(false);
  const suspendedRef = useRef(false);
  const queueRef = useRef<Promise<void>>(Promise.resolve());
  const [lease, setLeaseState] = useState<ReadingMcpLease | null>(null);
  const [connected, setConnected] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    inputRef.current = input;
  }, [input]);

  const applyLease = useCallback((next: ReadingMcpLease | null) => {
    leaseRef.current = next;
    if (!mountedRef.current) return;
    setLeaseState(next);
  }, []);

  const syncNow = useCallback((force = false) => {
    const task = queueRef.current.then(async () => {
      const current = inputRef.current;
      if (!mountedRef.current || suspendedRef.current) return;
      const body = leaseInput(current);
      if (!body) {
        const active = leaseRef.current;
        if (!active) return;
        leaseRef.current = null;
        lastSentRef.current = "";
        if (mountedRef.current) setLeaseState(null);
        try {
          await releaseReadingMcpLease(active.leaseId, true);
        } catch {
          // The server expires an unreleased lease as a fallback.
        }
        return;
      }
      const nextSignature = signature(body);
      const existing = leaseRef.current;
      if (
        !force &&
        existing &&
        existing.workspaceId === body.workspaceId &&
        lastSentRef.current === nextSignature
      ) {
        return;
      }

      try {
        const updated =
          existing && existing.workspaceId === body.workspaceId
            ? await heartbeatReadingMcpLease(existing.leaseId, body)
            : await registerReadingMcpLease(body);
        const releaseDetachedLease = () => {
          void releaseReadingMcpLease(updated.leaseId, true).catch(() => {
            // A late lease still expires on the server if release cannot be delivered.
          });
        };
        if (!mountedRef.current) {
          releaseDetachedLease();
          return;
        }
        if (inputRef.current.workspaceId !== body.workspaceId) {
          releaseDetachedLease();
          return;
        }
        applyLease(updated);
        lastSentRef.current = signature(body);
        setError("");
      } catch (caught) {
        if (!mountedRef.current) return;
        const message = errorText(caught);
        if (leaseWasReplaced(message)) {
          suspendedRef.current = true;
          applyLease(null);
          lastSentRef.current = "";
        } else if (leaseIsInactive(message)) {
          applyLease(null);
          lastSentRef.current = "";
        }
        setError(message);
      }
    });
    queueRef.current = task.catch(() => {});
    return task;
  }, [applyLease]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      const active = leaseRef.current;
      leaseRef.current = null;
      lastSentRef.current = "";
      if (active) {
        void releaseReadingMcpLease(active.leaseId, true).catch(() => {
          // The server also expires leases, so navigation cleanup is best effort.
        });
      }
    };
  }, []);

  useEffect(() => {
    void syncNow();
  }, [
    input.enabled,
    input.materialId,
    input.materialRevision,
    input.workspaceId,
    lease?.leaseId,
    syncNow,
  ]);

  useEffect(() => {
    if (!input.enabled || !lease?.leaseId || input.locator < 1) return;
    const timer = window.setTimeout(() => {
      void syncNow();
    }, LOCATOR_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [
    input.enabled,
    input.locator,
    input.materialId,
    input.materialRevision,
    input.workspaceId,
    lease?.leaseId,
    syncNow,
  ]);

  useEffect(() => {
    if (!lease?.leaseId) return;
    const timer = window.setInterval(() => {
      void syncNow(true);
    }, HEARTBEAT_INTERVAL_MS);
    const onVisibility = () => {
      if (document.visibilityState === "visible") void syncNow(true);
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [lease?.leaseId, syncNow]);

  useEffect(() => {
    const leaseId = lease?.leaseId;
    if (!leaseId || typeof EventSource === "undefined") {
      return;
    }
    const source = new EventSource(readingMcpEventsUrl(leaseId), {
      withCredentials: true,
    });
    source.onopen = () => setConnected(true);
    source.onerror = () => setConnected(false);

    const acknowledge = (eventId: string, success: boolean) => {
      void acknowledgeReadingMcpAction(eventId, success).catch(() => {
        // The backend timeout is the final arbiter for an unacknowledged action.
      });
    };

    const onReaderAction = (raw: Event) => {
      let event: ReaderMcpActionEvent;
      try {
        event = JSON.parse((raw as MessageEvent<string>).data) as ReaderMcpActionEvent;
      } catch {
        return;
      }
      if (
        event.type !== "reader_action" ||
        event.lease_id !== leaseId ||
        event.workspace_id !== inputRef.current.workspaceId
      ) {
        if (event?.event_id) acknowledge(event.event_id, false);
        return;
      }
      if (
        event.action !== "goto" &&
        event.action !== "annotate" &&
        event.action !== "switch_material"
      ) {
        acknowledge(event.event_id, false);
        return;
      }
      if (event.action !== "switch_material") {
        const current = inputRef.current;
        if (
          !current.enabled ||
          event.material_id !== current.materialId ||
          event.material_revision !== current.materialRevision
        ) {
          acknowledge(event.event_id, false);
          return;
        }
      }
      window.dispatchEvent(
        new CustomEvent(READER_ACTION_EVENT, {
          detail: {
            reader_action: event.action,
            material_id: event.material_id,
            material_revision: event.material_revision,
            locator: event.locator,
            quote: event.quote,
            annotation: event.annotation,
            event_id: event.event_id,
            lease_id: event.lease_id,
            workspace_id: event.workspace_id,
          },
        }),
      );
    };

    const onOcrChanged = (raw: Event) => {
      let event: OcrCorrectionsChangedEvent;
      try {
        event = JSON.parse(
          (raw as MessageEvent<string>).data,
        ) as OcrCorrectionsChangedEvent;
      } catch {
        return;
      }
      if (
        event.type !== "ocr_corrections_changed" ||
        event.lease_id !== leaseId ||
        event.workspace_id !== inputRef.current.workspaceId
      ) {
        return;
      }
      window.dispatchEvent(
        new CustomEvent(READING_OCR_CORRECTIONS_EVENT, { detail: event }),
      );
    };

    source.addEventListener("reader_action", onReaderAction);
    source.addEventListener("ocr_corrections_changed", onOcrChanged);
    return () => {
      source.removeEventListener("reader_action", onReaderAction);
      source.removeEventListener("ocr_corrections_changed", onOcrChanged);
      source.close();
      setConnected(false);
    };
  }, [lease?.leaseId]);

  return { lease, connected, error };
}
