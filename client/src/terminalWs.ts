export interface ExtraKeyDef {
  herdrKey: string;
  label: string;
  ariaLabel: string;
  controlText: string;
  danger?: boolean;
}

/** Minimal mobile Extra Keys bar for raw terminal mode. */
export const EXTRA_KEYS: readonly ExtraKeyDef[] = [
  { herdrKey: "enter", label: "Enter", ariaLabel: "Enter", controlText: "\r" },
  { herdrKey: "esc", label: "Esc", ariaLabel: "Escape", controlText: "\x1b" },
  {
    herdrKey: "ctrl+c",
    label: "Ctrl+C",
    ariaLabel: "Ctrl+C（中断）",
    controlText: "\x03",
    danger: true,
  },
  { herdrKey: "up", label: "↑", ariaLabel: "上矢印", controlText: "\x1b[A" },
  { herdrKey: "down", label: "↓", ariaLabel: "下矢印", controlText: "\x1b[B" },
  { herdrKey: "tab", label: "Tab", ariaLabel: "Tab", controlText: "\t" },
];

export function buildTerminalWsUrl(
  loc: Pick<Location, "protocol" | "host">,
  paneId: string,
  sessionId: string | null,
  cols?: number,
  rows?: number,
): string {
  const scheme = loc.protocol === "https:" ? "wss:" : "ws:";
  const query = new URLSearchParams();
  if (sessionId) query.set("session", sessionId);
  if (cols && cols > 0) query.set("cols", String(Math.round(cols)));
  if (rows && rows > 0) query.set("rows", String(Math.round(rows)));
  const qs = query.toString();
  return `${scheme}//${loc.host}/api/agents/${encodeURIComponent(paneId)}/terminal/ws${qs ? `?${qs}` : ""}`;
}

/** Map a browser KeyboardEvent to raw terminal input text, or null if non-transmissible. */
export function keyEventToTerminalText(event: {
  key: string;
  ctrlKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
}): string | null {
  if (event.metaKey) return null;
  if (event.ctrlKey && !event.altKey) {
    if (event.key.length === 1) {
      const code = event.key.toLowerCase().charCodeAt(0);
      if (code >= 97 && code <= 122) return String.fromCharCode(code - 96);
      if (event.key === "[") return "\x1b";
    }
    return null;
  }
  switch (event.key) {
    case "Enter":
      return "\r";
    case "Escape":
      return "\x1b";
    case "Tab":
      return event.shiftKey ? "\x1b[Z" : "\t";
    case "Backspace":
      return "\x7f";
    case "Delete":
      return "\x1b[3~";
    case "ArrowUp":
      return "\x1b[A";
    case "ArrowDown":
      return "\x1b[B";
    case "ArrowRight":
      return "\x1b[C";
    case "ArrowLeft":
      return "\x1b[D";
    case "Home":
      return "\x1b[H";
    case "End":
      return "\x1b[F";
    case "PageUp":
      return "\x1b[5~";
    case "PageDown":
      return "\x1b[6~";
    default:
      if (event.key.length === 1) {
        return event.altKey ? `\x1b${event.key}` : event.key;
      }
      return null;
  }
}
