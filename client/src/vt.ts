import type { Segment } from "./ansi";

type Style = Omit<Segment, "text">;

interface Cell {
  ch: string;
  style: Style;
  /** Continuation placeholder for the trailing column of a wide character. */
  wideTail?: boolean;
}

export interface TerminalFrame {
  full?: boolean;
  width?: number;
  height?: number;
  bytes?: string;
}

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

function indexedColor(n: number): string | undefined {
  if (n < 0) return undefined;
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

function applySgr(style: Style, params: number[]): Style {
  const next: Style = { ...style };
  for (let i = 0; i < params.length; i++) {
    const p = params[i] ?? 0;
    if (p === 0) {
      for (const key of Object.keys(next)) delete next[key as keyof Style];
    } else if (p === 1) next.bold = true;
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
        color = indexedColor(params[i + 2] ?? -1);
        i += 2;
      } else if (params[i + 1] === 2) {
        const r = params[i + 2];
        const g = params[i + 3];
        const b = params[i + 4];
        if (r !== undefined && g !== undefined && b !== undefined) {
          color = `rgb(${r},${g},${b})`;
        }
        i += 4;
      }
      if (color) next[key] = color;
    }
  }
  return next;
}

function sameStyle(a: Style, b: Style): boolean {
  return (
    a.fg === b.fg &&
    a.bg === b.bg &&
    a.bold === b.bold &&
    a.dim === b.dim &&
    a.italic === b.italic &&
    a.underline === b.underline &&
    a.inverse === b.inverse
  );
}

/** Approximate East Asian wide character width (1 or 2 terminal cells). */
function charWidth(cp: number): number {
  if (
    (cp >= 0x1100 && cp <= 0x115f) ||
    (cp >= 0x2e80 && cp <= 0x303e) ||
    (cp >= 0x3041 && cp <= 0x33ff) ||
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0xa4cf) ||
    (cp >= 0xac00 && cp <= 0xd7a3) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe10 && cp <= 0xfe6f) ||
    (cp >= 0xff01 && cp <= 0xff60) ||
    (cp >= 0xffe0 && cp <= 0xffe6) ||
    (cp >= 0x1f300 && cp <= 0x1faff)
  ) {
    return 2;
  }
  return 1;
}

export function decodeBase64Utf8(base64: string): string {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
}

/** Lightweight VT100/ANSI screen grid for rendering Herdr `terminal.frame` updates. */
export class VtScreen {
  width: number;
  height: number;
  cursorRow = 0;
  cursorCol = 0;
  cursorVisible = true;
  private style: Style = {};
  private grid: Cell[][] = [];

  constructor(width = 80, height = 24) {
    this.width = Math.max(1, Math.min(500, width));
    this.height = Math.max(1, Math.min(500, height));
    this.clearAll();
  }

  private blankCell(): Cell {
    return { ch: " ", style: {} };
  }

  private makeRow(): Cell[] {
    return Array.from({ length: this.width }, () => this.blankCell());
  }

  clearAll(): void {
    this.grid = Array.from({ length: this.height }, () => this.makeRow());
    this.cursorRow = 0;
    this.cursorCol = 0;
  }

  resize(width: number, height: number): void {
    const nextW = Math.max(1, Math.min(500, width));
    const nextH = Math.max(1, Math.min(500, height));
    if (nextW === this.width && nextH === this.height) return;
    this.width = nextW;
    this.height = nextH;
    this.clearAll();
  }

  applyFrame(frame: TerminalFrame): void {
    if (frame.width && frame.height) {
      this.resize(frame.width, frame.height);
    }
    if (frame.full) {
      this.clearAll();
      this.style = {};
    }
    if (!frame.bytes) return;
    this.feed(decodeBase64Utf8(frame.bytes));
  }

  feed(input: string): void {
    for (let i = 0; i < input.length;) {
      const code = input.charCodeAt(i);
      if (code === 0x1b) {
        const next = input[i + 1];
        if (next === "[") {
          let end = i + 2;
          while (end < input.length) {
            const chCode = input.charCodeAt(end);
            if (chCode >= 0x40 && chCode <= 0x7e) break;
            end++;
          }
          if (end < input.length) {
            this.handleCsi(input.slice(i + 2, end), input[end]!);
            i = end + 1;
            continue;
          }
          break;
        }
        if (next === "]") {
          let end = i + 2;
          while (end < input.length) {
            if (input[end] === "\x07") {
              end += 1;
              break;
            }
            if (input[end] === "\x1b" && input[end + 1] === "\\") {
              end += 2;
              break;
            }
            end++;
          }
          i = end;
          continue;
        }
        i += 2;
        continue;
      }
      if (code === 0x0d) {
        this.cursorCol = 0;
        i++;
        continue;
      }
      if (code === 0x0a) {
        this.cursorCol = 0;
        if (this.cursorRow + 1 < this.height) this.cursorRow++;
        else {
          this.grid.shift();
          this.grid.push(this.makeRow());
        }
        i++;
        continue;
      }
      if (code === 0x08) {
        this.cursorCol = Math.max(0, this.cursorCol - 1);
        i++;
        continue;
      }
      if (code === 0x09) {
        this.cursorCol = Math.min(
          this.width - 1,
          (Math.floor(this.cursorCol / 8) + 1) * 8,
        );
        i++;
        continue;
      }
      if (code < 0x20) {
        i++;
        continue;
      }
      const cp = input.codePointAt(i)!;
      const ch = String.fromCodePoint(cp);
      i += ch.length;
      const w = charWidth(cp);
      if (this.cursorCol >= this.width) {
        this.cursorCol = 0;
        if (this.cursorRow + 1 < this.height) this.cursorRow++;
      }
      const row = this.grid[this.cursorRow];
      if (!row) continue;
      if (w === 2 && this.cursorCol + 1 >= this.width) {
        row[this.cursorCol] = this.blankCell();
        this.cursorCol = 0;
        if (this.cursorRow + 1 < this.height) this.cursorRow++;
      }
      const activeRow = this.grid[this.cursorRow];
      if (!activeRow) continue;
      activeRow[this.cursorCol] = { ch, style: { ...this.style } };
      if (w === 2 && this.cursorCol + 1 < this.width) {
        activeRow[this.cursorCol + 1] = {
          ch: "",
          style: { ...this.style },
          wideTail: true,
        };
      }
      this.cursorCol += w;
    }
  }

  private handleCsi(rawParams: string, final: string): void {
    if (rawParams.startsWith("?")) {
      const code = Number(rawParams.slice(1));
      if (code === 25) {
        if (final === "h") this.cursorVisible = true;
        else if (final === "l") this.cursorVisible = false;
      }
      return;
    }
    const parts =
      rawParams === ""
        ? []
        : rawParams.split(/[;:]/).map((n) => (n === "" ? 0 : Number(n) || 0));
    const p0 = parts[0] ?? 0;
    const p1 = parts[1] ?? 0;

    switch (final) {
      case "m":
        this.style = applySgr(this.style, parts.length ? parts : [0]);
        break;
      case "H":
      case "f":
        this.cursorRow = Math.max(0, Math.min(this.height - 1, (p0 || 1) - 1));
        this.cursorCol = Math.max(0, Math.min(this.width - 1, (p1 || 1) - 1));
        break;
      case "A":
        this.cursorRow = Math.max(0, this.cursorRow - (p0 || 1));
        break;
      case "B":
        this.cursorRow = Math.min(this.height - 1, this.cursorRow + (p0 || 1));
        break;
      case "C":
        this.cursorCol = Math.min(this.width - 1, this.cursorCol + (p0 || 1));
        break;
      case "D":
        this.cursorCol = Math.max(0, this.cursorCol - (p0 || 1));
        break;
      case "G":
        this.cursorCol = Math.max(0, Math.min(this.width - 1, (p0 || 1) - 1));
        break;
      case "d":
        this.cursorRow = Math.max(0, Math.min(this.height - 1, (p0 || 1) - 1));
        break;
      case "J":
        if (p0 === 2 || p0 === 3) {
          this.grid = Array.from({ length: this.height }, () => this.makeRow());
        } else if (p0 === 0) {
          this.eraseLine(this.cursorRow, this.cursorCol, this.width);
          for (let r = this.cursorRow + 1; r < this.height; r++) {
            this.grid[r] = this.makeRow();
          }
        } else if (p0 === 1) {
          for (let r = 0; r < this.cursorRow; r++) {
            this.grid[r] = this.makeRow();
          }
          this.eraseLine(this.cursorRow, 0, this.cursorCol + 1);
        }
        break;
      case "K":
        if (p0 === 2) {
          this.eraseLine(this.cursorRow, 0, this.width);
        } else if (p0 === 1) {
          this.eraseLine(this.cursorRow, 0, this.cursorCol + 1);
        } else {
          this.eraseLine(this.cursorRow, this.cursorCol, this.width);
        }
        break;
      default:
        break;
    }
  }

  private eraseLine(rowIdx: number, from: number, to: number): void {
    const row = this.grid[rowIdx];
    if (!row) return;
    const start = Math.max(0, from);
    const end = Math.min(this.width, to);
    for (let c = start; c < end; c++) {
      row[c] = this.blankCell();
    }
  }

  toLines(): Segment[][] {
    return this.grid.map((row) => {
      const segments: Segment[] = [];
      let currentStyle: Style = {};
      let buffer = "";
      const flush = () => {
        if (!buffer) return;
        segments.push({ text: buffer, ...currentStyle });
        buffer = "";
      };
      for (const cell of row) {
        if (cell.wideTail) continue;
        if (!sameStyle(currentStyle, cell.style)) {
          flush();
          currentStyle = cell.style;
        }
        buffer += cell.ch;
      }
      flush();
      return segments;
    });
  }
}
