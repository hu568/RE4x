// Pure helpers: stage labels, byte formatting, file-URI parsing and extension
// checks. No NSH imports here, so the rules stay easy to reason about.
import type { Stage, TaskStatus } from "./backend";

export type PageId = "single" | "batch" | "dir" | "clip";

export const PAGE_TITLES: Record<PageId, string> = {
  single: "单张图片",
  batch: "批量处理",
  dir: "目录批量",
  clip: "视频处理",
};

export const PAGE_ORDER: PageId[] = ["single", "batch", "dir", "clip"];

/** Normalizes an enum-like value from the backend: `"extractingFrames"`,
 *  `"extracting_frames"` and `"ExtractingFrames"` all read the same. */
function key(value: unknown): string {
  return String(value ?? "")
    .replace(/[\s_\-]+/g, "")
    .toLowerCase();
}

const STAGE_LABELS: Record<string, string> = {
  queued: "排队中",
  preparing: "准备中",
  upscaling: "模型放大中",
  resizing: "缩放中",
  blending: "混合中",
  extractingframes: "抽帧中",
  upscalingframes: "逐帧放大中",
  resizingframes: "缩放帧中",
  merging: "合成中",
  upscalingvideo: "视频放大中",
  finalizing: "收尾中",
  done: "完成",
};

/** The single mapping from a backend Stage to the Chinese label shown in the UI. */
export function stageLabel(stage: Stage | string | null | undefined): string {
  return STAGE_LABELS[key(stage)] ?? "准备中";
}

export function isSucceeded(status: TaskStatus | string | null | undefined): boolean {
  return key(status) === "succeeded";
}

export function isFailed(status: TaskStatus | string | null | undefined): boolean {
  return key(status) === "failed";
}

export function isFinished(status: TaskStatus | string | null | undefined): boolean {
  const k = key(status);
  return k === "succeeded" || k === "failed";
}

/** Old UI's byte formatting: `512 B`, `1.5 KB`, `100 MB`. */
export function fmtBytes(value: number): string {
  let n = Number(value);
  if (!Number.isFinite(n) || n < 0) n = 0;
  if (n < 1024) return Math.round(n) + " B";
  const units = ["KB", "MB", "GB", "TB"];
  let i = -1;
  do {
    n /= 1024;
    i++;
  } while (n >= 1024 && i < units.length - 1);
  return n.toFixed(n >= 100 ? 0 : 1) + " " + units[i];
}

/** `4.0x` for the scale slider readout. */
export function formatScale(value: number): string {
  return value.toFixed(1) + "x";
}

/** `0.50` for the mix-ratio readout. */
export function formatMix(value: number): string {
  return value.toFixed(2);
}

/** Basename of a Windows or POSIX path. */
export function basename(path: string): string {
  const parts = String(path).split(/[\\/]/);
  for (let i = parts.length - 1; i >= 0; i--) {
    if (parts[i]) return parts[i];
  }
  return String(path);
}

/** Lower-case extension of a path without the dot ("" when it has none). */
export function extensionOf(path: string): string {
  const base = basename(path).toLowerCase();
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot === base.length - 1) return "";
  return base.slice(dot + 1);
}

/** Extensions from AppInfo may be written `.png` or `png`; compare bare names. */
export function bareExtensions(list: readonly string[]): string[] {
  return list.map((e) => String(e).trim().replace(/^\./, "").toLowerCase()).filter((e) => e.length > 0);
}

/** `png/jpg` style list for InfoBar warnings (same source as the backend). */
export function extensionHint(list: readonly string[]): string {
  return bareExtensions(list).join("/");
}

export function hasExtension(path: string, list: readonly string[]): boolean {
  const ext = extensionOf(path);
  return ext.length > 0 && bareExtensions(list).includes(ext);
}

/** The list of files (paths) that have one of the accepted extensions. */
export function filterByExtension(paths: readonly string[], list: readonly string[]): string[] {
  return paths.filter((p) => hasExtension(p, list));
}

/** How a platform writes local paths. Windows uses drive letters, UNC hosts
 *  and backslashes; every other desktop platform uses POSIX `/` paths. */
export type PathFlavor = "windows" | "posix";

/** Parses a `file:` URI (or a plain absolute path, as some drag sources send)
 *  into a local filesystem path for `flavor`. `null` for URLs that are not
 *  local files. NSH's `onFileDrop` gives absolute `file:` URLs on every desktop
 *  platform: `file:///C:/dir/a.png` on Windows, `file:///home/me/a.png` on Linux
 *  and other POSIX systems, so the path must be parsed for the platform the app
 *  runs on instead of assuming Windows separators. */
export function fileUriToPath(uri: string, flavor: PathFlavor): string | null {
  const raw = String(uri ?? "").trim();
  if (!raw) return null;
  if (!/^file:/i.test(raw)) {
    // Not a file: URI. Accept a bare absolute path as a convenience.
    if (flavor === "windows") {
      if (/^[A-Za-z]:[\\/]/.test(raw) || raw.startsWith("\\\\")) return normalizePath(raw, flavor);
      return null;
    }
    // POSIX: an absolute path starts with one slash (`//host/...` is not a local file).
    if (raw.startsWith("/") && !raw.startsWith("//")) return raw;
    return null;
  }
  let rest = raw.slice(5);
  // Drop the fragment/query part before decoding.
  const cut = rest.search(/[?#]/);
  if (cut >= 0) rest = rest.slice(0, cut);
  let host = "";
  if (rest.startsWith("//")) {
    rest = rest.slice(2);
    const slash = rest.indexOf("/");
    if (slash === 0) {
      // "file:///path": the authority is empty and `rest` already holds the
      // path's leading slash (e.g. "/C:/dir/a.png" or "/home/me/a.png").
      host = "";
    } else if (slash > 0) {
      host = rest.slice(0, slash);
      rest = rest.slice(slash + 1);
    } else {
      host = rest;
      rest = "";
    }
    // "file://localhost/C:/..." and "file://localhost/home/..." name this machine.
    if (host.toLowerCase() === "localhost") {
      host = "";
      rest = rest.length > 0 ? "/" + rest : "";
    }
  }
  try {
    rest = decodeURIComponent(rest);
  } catch {
    // Keep the raw text when the percent escapes are malformed.
  }
  if (host.length > 0) {
    // A file on another host is not a local path on POSIX. Windows maps it to a UNC path.
    if (flavor !== "windows") return null;
    return "\\\\" + host + "\\" + rest.replace(/\//g, "\\");
  }
  if (!rest) return null;
  return normalizePath(rest, flavor);
}

function normalizePath(path: string, flavor: PathFlavor): string {
  if (flavor === "posix") return path; // keep `/` and file names exactly as decoded
  let p = String(path).trim().replace(/\//g, "\\");
  // "/C:/dir/file" -> "C:\dir\file"
  if (/^\\[A-Za-z]:/.test(p)) p = p.slice(1);
  // A drive letter is conventionally upper case.
  if (/^[A-Za-z]:/.test(p)) p = p[0].toUpperCase() + p.slice(1);
  return p;
}

/** Formats mapped to the titles the output-format selector shows. */
export function formatTitle(format: string, video: boolean): string {
  const f = String(format).toLowerCase();
  if (!video) {
    if (f === "png") return "PNG（无损）";
    if (f === "jpg" || f === "jpeg") return "JPG（更小）";
    return String(format).toUpperCase();
  }
  if (f === "mp4") return "MP4（H.264 + 原音频）";
  if (f === "mov") return "MOV（H.264 + 原音频）";
  if (f === "gif") return "GIF";
  return String(format).toUpperCase();
}

export function formatDescription(video: boolean): string {
  return video ? "H.264 编码，保留原音频" : "PNG 无损，JPG 体积更小";
}

/** `Realtrain` error messages are shown as-is; this only makes non-Error
 *  rejections (strings from Rust are thrown as strings) printable. */
export function errorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  if (err && typeof err === "object" && "message" in err) {
    const m = (err as { message?: unknown }).message;
    if (typeof m === "string" && m.length > 0) return m;
  }
  try {
    return String(err);
  } catch {
    return "未知错误";
  }
}

/** The numeric fields of the dimension mode as positive integers, or null. */
export function parsePositiveInt(text: string): number | null {
  const t = String(text ?? "").trim();
  if (!/^\d+$/.test(t)) return null;
  const n = Number(t);
  if (!Number.isSafeInteger(n) || n <= 0) return null;
  return n;
}
