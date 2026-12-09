import {
  isValidAgent,
  type Agent,
  type Heading,
  type Overview,
  type SubagentSummary,
} from "./api";

export type SseEventType =
  | "snapshot"
  | "agents_changed"
  | "subagent_updated"
  | "agent_status"
  | "agent_updated";

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function validSubagent(value: unknown): value is SubagentSummary {
  return (
    isRecord(value) &&
    typeof value.conversation_id === "string" &&
    typeof value.role === "string" &&
    typeof value.prompt === "string" &&
    typeof value.status === "string"
  );
}

function validHeadings(value: unknown): value is Heading[] {
  return (
    Array.isArray(value) &&
    value.every(
      (h) =>
        isRecord(h) &&
        typeof h.id === "string" &&
        typeof h.workspace_id === "string" &&
        typeof h.label === "string",
    )
  );
}

/** Pure state reducer applying a parsed `/api/events` SSE event to the current `Overview`. */
export function applySseMessage(
  current: Overview,
  eventType: SseEventType,
  payload: unknown,
): Overview {
  if (!isRecord(payload)) return current;
  if (eventType === "snapshot" || eventType === "agents_changed") {
    if (
      Array.isArray(payload.agents) &&
      payload.agents.every(isValidAgent) &&
      validHeadings(payload.workspaces) &&
      validHeadings(payload.tabs)
    ) {
      return {
        agents: payload.agents,
        workspaces: payload.workspaces,
        tabs: payload.tabs,
      };
    }
    return current;
  }

  const paneId = typeof payload.pane_id === "string" ? payload.pane_id : null;
  if (!paneId) return current;

  if (eventType === "subagent_updated") {
    const status =
      typeof payload.status === "string" ? payload.status : undefined;
    const herdrStatus =
      typeof payload.herdr_status === "string"
        ? payload.herdr_status
        : undefined;
    const subagents =
      Array.isArray(payload.subagents) && payload.subagents.every(validSubagent)
        ? payload.subagents
        : undefined;
    const preview =
      payload.preview === null || typeof payload.preview === "string"
        ? payload.preview
        : undefined;
    return {
      ...current,
      agents: current.agents.map((agent) =>
        agent.pane_id === paneId
          ? {
              ...agent,
              ...(status !== undefined ? { status } : {}),
              ...(herdrStatus !== undefined
                ? { herdr_status: herdrStatus }
                : {}),
              ...(subagents !== undefined ? { subagents } : {}),
              ...(preview !== undefined ? { preview } : {}),
            }
          : agent,
      ),
    };
  }

  if (eventType === "agent_status" || eventType === "agent_updated") {
    if (isValidAgent(payload.agent)) {
      const updated = payload.agent;
      const exists = current.agents.some((a) => a.pane_id === updated.pane_id);
      return {
        ...current,
        agents: exists
          ? current.agents.map((a) =>
              a.pane_id === updated.pane_id ? updated : a,
            )
          : [...current.agents, updated],
      };
    }
    const status =
      typeof payload.status === "string" ? payload.status : undefined;
    const herdrStatus =
      typeof payload.herdr_status === "string"
        ? payload.herdr_status
        : undefined;
    const preview =
      payload.preview === null || typeof payload.preview === "string"
        ? payload.preview
        : undefined;
    return {
      ...current,
      agents: current.agents.map((agent) =>
        agent.pane_id === paneId
          ? {
              ...agent,
              ...(status !== undefined ? { status } : {}),
              ...(herdrStatus !== undefined
                ? { herdr_status: herdrStatus }
                : {}),
              ...(preview !== undefined ? { preview } : {}),
            }
          : agent,
      ),
    };
  }

  return current;
}

export interface SseSubscription {
  close: () => void;
}

/** Connect to `/api/events` SSE stream if `EventSource` is available in this runtime. */
export function connectEvents(handlers: {
  onEvent: (type: SseEventType, payload: unknown) => void;
  onOpen?: () => void;
  onError?: () => void;
}): SseSubscription | null {
  if (typeof EventSource === "undefined") return null;
  const source = new EventSource("/api/events");
  const types: SseEventType[] = [
    "snapshot",
    "agents_changed",
    "subagent_updated",
    "agent_status",
    "agent_updated",
  ];
  for (const type of types) {
    source.addEventListener(type, (event) => {
      try {
        const parsed: unknown = JSON.parse((event as MessageEvent).data);
        handlers.onEvent(type, parsed);
      } catch {
        /* ignore malformed SSE payload */
      }
    });
  }
  source.addEventListener("open", () => handlers.onOpen?.());
  source.addEventListener("error", () => handlers.onError?.());
  return {
    close: () => source.close(),
  };
}

export type { Agent };
