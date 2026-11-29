/** One run of terminal text with the SGR attributes Herdr's `ansi` read reported. */
export interface Segment {
  text: string;
  fg?: string;
  bg?: string;
  bold?: boolean;
  dim?: boolean;
  italic?: boolean;
  underline?: boolean;
  inverse?: boolean;
}
type Style = Omit<Segment, "text">;

// Readable on the fixed dark terminal background (DESIGN.md §4.3).
const PALETTE = [
  "#3f4451",
  "#e06c75",
  "#98c379",
  "#e5c07b",
  "#61afef",
  "#c678dd",
  "#56b6c2",
  "#d7dae0",
  "#808080",
  "#ff7b86",
  "#b5e890",
  "#ffd68a",
  "#5c8fff",
  "#e299ff",
  "#6fe0ec",
  "#ffffff",
];

function indexed(n: number): string | undefined {
  if (n < 16) return PALETTE[n];
  if (n < 232) {
    const level = (v: number) => (v === 0 ? 0 : 55 + v * 40);
    const i = n - 16;
    return `rgb(${level(Math.floor(i / 36))},${level(Math.floor(i / 6) % 6)},${level(i % 6)})`;
  }
  if (n < 256) {
    const v = 8 + (n - 232) * 10;
    return `rgb(${v},${v},${v})`;
  }
  return undefined;
}

/** Apply one SGR parameter list; returns the style that follows it. */
function apply(style: Style, params: number[]): Style {
  const next: Style = { ...style };
  for (let i = 0; i < params.length; i++) {
    const p = params[i]!;
    if (p === 0)
      for (const key of Object.keys(next)) delete next[key as keyof Style];
    else if (p === 1) next.bold = true;
    else if (p === 2) next.dim = true;
    else if (p === 3) next.italic = true;
    else if (p === 4) next.underline = true;
    else if (p === 7) next.inverse = true;
    else if (p === 22) {
      delete next.bold;
      delete next.dim;
    } else if (p === 23) delete next.italic;
    else if (p === 24) delete next.underline;
    else if (p === 27) delete next.inverse;
    else if (p === 39) delete next.fg;
    else if (p === 49) delete next.bg;
    else if (p >= 30 && p <= 37) next.fg = PALETTE[p - 30];
    else if (p >= 40 && p <= 47) next.bg = PALETTE[p - 40];
    else if (p >= 90 && p <= 97) next.fg = PALETTE[p - 82];
    else if (p >= 100 && p <= 107) next.bg = PALETTE[p - 92];
    else if (p === 38 || p === 48) {
      const key = p === 38 ? "fg" : "bg";
      let color: string | undefined;
      if (params[i + 1] === 5) {
        color = indexed(params[i + 2] ?? -1);
        i += 2;
      } else if (params[i + 1] === 2) {
        const [r, g, b] = params.slice(i + 2, i + 5);
        if (r !== undefined && g !== undefined && b !== undefined)
          color = `rgb(${r},${g},${b})`;
        i += 4;
      }
      if (color) next[key] = color;
    }
  }
  return next;
}

function same(a: Style, b: Style): boolean {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].every(
    (key) => a[key as keyof Style] === b[key as keyof Style],
  );
}

/** Split terminal text into lines of styled runs. Other escape sequences are dropped. */
export function parseAnsi(input: string): Segment[][] {
  const lines: Segment[][] = [[]];
  let style: Style = {};
  let text = "";
  const flush = () => {
    if (!text) return;
    const line = lines[lines.length - 1]!;
    const last = line[line.length - 1];
    if (last && same(last, style)) last.text += text;
    else line.push({ text, ...style });
    text = "";
  };
  for (let i = 0; i < input.length; i++) {
    const c = input[i]!;
    if (c === "\x1b") {
      const kind = input[i + 1];
      if (kind === "[") {
        let end = i + 2;
        while (end < input.length && !/[\x40-\x7e]/.test(input[end]!)) end++;
        if (input[end] === "m") {
          flush();
          const body = input.slice(i + 2, end);
          style = apply(
            style,
            body === "" ? [0] : body.split(/[;:]/).map((n) => Number(n) || 0),
          );
        }
        i = end;
      } else if (kind === "]") {
        let end = i + 2;
        while (
          end < input.length &&
          input[end] !== "\x07" &&
          !(input[end] === "\x1b" && input[end + 1] === "\\")
        )
          end++;
        i = input[end] === "\x07" ? end : end + 1;
      } else i++;
    } else if (c === "\n") {
      flush();
      lines.push([]);
    } else if (c === "\t" || c >= " ") text += c;
  }
  flush();
  if (lines.length > 1 && lines[lines.length - 1]!.length === 0) lines.pop();
  return lines;
}
