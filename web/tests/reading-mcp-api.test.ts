import assert from "node:assert/strict";
import test from "node:test";

import {
  acknowledgeReadingMcpAction,
  getReadingMcpStatus,
  heartbeatReadingMcpLease,
  readingMcpEventsUrl,
  registerReadingMcpLease,
  releaseReadingMcpLease,
} from "../lib/reading-mcp-api";

const lease = {
  leaseId: "lease-a",
  stateScope: "user",
  userId: "learner-a",
  workspaceId: "workspace-a",
  materialId: "material-a",
  materialRevision: 2,
  locator: 3,
  issuedAt: 1,
  updatedAt: 2,
  expiresAt: 3,
};

function requestUrl(input: RequestInfo | URL): string {
  if (typeof input === "string") return input;
  if (input instanceof URL) return input.toString();
  return input.url;
}

test("reading MCP client uses the documented lease, status and action endpoints", async () => {
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  const responses = [
    Response.json({ lease }),
    Response.json({ lease: { ...lease, updatedAt: 4 } }),
    Response.json({ online: true }),
    new Response(null, { status: 204 }),
    new Response(null, { status: 204 }),
  ];
  const original = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    calls.push({ url: requestUrl(input), init });
    const response = responses.shift();
    assert.ok(response, `unexpected request: ${requestUrl(input)}`);
    return response;
  };
  try {
    assert.equal(
      (await registerReadingMcpLease({
        workspaceId: "workspace-a",
        materialId: "material-a",
        materialRevision: 2,
        locator: 3,
      })).leaseId,
      "lease-a",
    );
    assert.equal(
      (await heartbeatReadingMcpLease("lease-a", {
        workspaceId: "workspace-a",
        materialId: "material-a",
        materialRevision: 2,
        locator: 4,
      })).updatedAt,
      4,
    );
    assert.equal((await getReadingMcpStatus()).online, true);
    await releaseReadingMcpLease("lease-a", true);
    await acknowledgeReadingMcpAction("event/unsafe", true);
  } finally {
    globalThis.fetch = original;
  }

  assert.match(calls[0].url, /^\/api\/reading\/mcp\/lease\?/);
  assert.equal(calls[0].init?.method, "POST");
  assert.deepEqual(JSON.parse(String(calls[0].init?.body)), {
    workspaceId: "workspace-a",
    materialId: "material-a",
    materialRevision: 2,
    locator: 3,
  });

  assert.match(calls[1].url, /^\/api\/reading\/mcp\/lease\?/);
  assert.equal(calls[1].init?.method, "PATCH");
  assert.deepEqual(JSON.parse(String(calls[1].init?.body)), {
    lease_id: "lease-a",
    workspaceId: "workspace-a",
    materialId: "material-a",
    materialRevision: 2,
    locator: 4,
  });

  assert.match(calls[2].url, /^\/api\/reading\/mcp\/status\?/);
  assert.equal(calls[2].init?.method, undefined);

  assert.match(calls[3].url, /^\/api\/reading\/mcp\/lease\?/);
  assert.match(calls[3].url, /lease_id=lease-a/);
  assert.equal(calls[3].init?.method, "DELETE");
  assert.equal(calls[3].init?.keepalive, true);

  assert.match(
    calls[4].url,
    /^\/api\/reading\/mcp\/actions\/event%2Funsafe\/ack\?/,
  );
  assert.equal(calls[4].init?.method, "POST");
  assert.deepEqual(JSON.parse(String(calls[4].init?.body)), {
    success: true,
  });

  assert.match(
    readingMcpEventsUrl("lease-a"),
    /^\/api\/reading\/mcp\/events\?lease_id=lease-a/,
  );
});
