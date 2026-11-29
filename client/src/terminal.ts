/** Rendered terminal rows read from Herdr. `start` is the row number of `rows[0]`. */
export interface TerminalLog {
  start: number;
  rows: string[];
  /** First row of the viewport; rows above it no longer change. */
  live: number;
}

/** Keep the browser bounded however long a session runs. */
export const MAX_LOG_ROWS = 20000;

/** Re-read one settled row with the tail, so a cleared or trimmed history is noticed. */
export function pollFrom(log: TerminalLog): number {
  return Math.max(log.start, log.live - 1);
}

/** Splice a polled tail into the log, or null when the log must be reloaded. */
export function mergeTail(
  log: TerminalLog,
  tail: TerminalLog,
  limit = MAX_LOG_ROWS,
): TerminalLog | null {
  const from = pollFrom(log);
  if (tail.start !== from) return null;
  if (from < log.live && log.rows[from - log.start] !== tail.rows[0])
    return null;
  const rows = [...log.rows.slice(0, from - log.start), ...tail.rows];
  const dropped = Math.max(0, rows.length - limit);
  return {
    start: log.start + dropped,
    rows: rows.slice(dropped),
    live: tail.live,
  };
}

/** Prepend an older page that ends exactly where the log begins. */
export function prependOlder(
  log: TerminalLog,
  page: Pick<TerminalLog, "start" | "rows">,
): TerminalLog | null {
  if (page.start + page.rows.length !== log.start) return null;
  return {
    start: page.start,
    rows: [...page.rows, ...log.rows],
    live: log.live,
  };
}

/** Rows to show: the blank rows below the last output are dropped. */
export function displayRows(rows: string[]): string[] {
  let end = rows.length;
  while (end > 0 && rows[end - 1] === "") end--;
  return rows.slice(0, end);
}

/** A row that only draws a line with box-drawing characters, such as a TUI separator. */
export function isRule(row: string): boolean {
  const line = row.trim();
  return (
    /^[\u2500-\u257f ]+$/u.test(line) && line.replace(/ /g, "").length >= 3
  );
}
