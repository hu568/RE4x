// App-wide state and the actions that change it. NSH components run once, so
// everything that changes lives in signals here and is read in bindings.
import { Clipboard, Storage, openUrl, platform, setColorScheme, signal } from "nsh";
import type {
  AppInfo,
  Backend,
  ClearCacheResult,
  ModelInfo,
  StartupReport,
  TaskResult,
  TaskState,
  UpscaleParams,
} from "./backend";
import { nativeBackend as backend } from "./backend";
import {
  type PageId,
  type PathFlavor,
  errorMessage,
  extensionHint,
  fileUriToPath,
  filterByExtension,
  fmtBytes,
  isFailed,
  isSucceeded,
  parsePositiveInt,
} from "./format";
import type { InfoKind } from "./theme";

/* ── UI state ─────────────────────────────────────────────────────────── */

export const page = signal<PageId>("single");
export const appInfo = signal<AppInfo | null>(null);
export const catalog = signal<ModelInfo[]>([]);
export const modelsLoaded = signal(false);
export const startupReport = signal<StartupReport | null>(null);

export type ScaleMode = "scale" | "dim";
export const mode = signal<ScaleMode>("scale");
export const model = signal<string>("");
/** "" means "不使用" (no second model). */
export const secondModel = signal<string>("");
export const mixRatio = signal<number>(0.5);
export const scale = signal<number>(4);
export const dimWidth = signal<string>("1024");
export const dimHeight = signal<string>("1024");
export const crop = signal<boolean>(false);
export const outputFormat = signal<string>("png");

/* ── Source slots. Single image, batch images and video never share a slot. ── */
export const singleFile = signal<string | null>(null);
export const batchFiles = signal<string[]>([]);
export const videoFile = signal<string | null>(null);
export const dirInput = signal<string>("");
export const dirOutput = signal<string>("");

/* ── Task state ────────────────────────────────────────────────────────── */
export const taskState = signal<TaskState | null>(null);
export const activeTaskId = signal<string | null>(null);
export const submitting = signal(false);
export const results = signal<TaskResult[]>([]);

export const POLL_INTERVAL_MS = 500;

/* ── InfoBar & dialogs ─────────────────────────────────────────────────── */
export interface InfoBarModel {
  kind: InfoKind;
  title: string;
  message: string;
}

export const info = signal<InfoBarModel | null>(null);
export const aboutOpen = signal(false);
export const confirmOpen = signal(false);
export const clearing = signal(false);

const DEFAULT_TITLE: Record<InfoKind, string> = {
  error: "出错了",
  warning: "提示",
  success: "成功",
  info: "提示",
};

export function showInfo(kind: InfoKind, message: string, title?: string): void {
  info.set({ kind, title: title ?? DEFAULT_TITLE[kind], message });
}

export function showError(message: string, title?: string): void {
  showInfo("error", message, title);
}

export function dismissInfo(): void {
  info.set(null);
}

/* ── Extension / format lists: AppInfo is the single source of truth. ─── */
// Fallbacks only cover the first frames before AppInfo arrives.
const FALLBACK_IMAGE_EXTENSIONS = [".jpg", ".jpeg", ".png", ".webp", ".bmp", ".tiff"];
const FALLBACK_VIDEO_EXTENSIONS = [".mp4", ".webm", ".avi", ".mov", ".mkv"];

export function imageExtensions(): string[] {
  const info = appInfo();
  return info && info.imageExtensions.length > 0 ? info.imageExtensions : FALLBACK_IMAGE_EXTENSIONS;
}

export function videoExtensions(): string[] {
  const info = appInfo();
  return info && info.videoExtensions.length > 0 ? info.videoExtensions : FALLBACK_VIDEO_EXTENSIONS;
}

export function imageFormats(): string[] {
  const info = appInfo();
  return info && info.imageFormats.length > 0 ? info.imageFormats : ["png", "jpg"];
}

export function videoFormats(): string[] {
  const info = appInfo();
  return info && info.videoFormats.length > 0 ? info.videoFormats : ["mp4", "mov", "gif"];
}

export function repoUrl(): string {
  const info = appInfo();
  return info && info.repoUrl ? info.repoUrl : "https://github.com/hu568/RE4x";
}

/** `github.com/hu568/RE4x` from the full repository URL. */
export function repoDisplayUrl(): string {
  return repoUrl().replace(/^https?:\/\//i, "").replace(/\/+$/, "");
}

export function logRelativePath(): string {
  const info = appInfo();
  return info ? info.logRelativePath : "";
}

export function versionLabel(): string {
  const info = appInfo();
  return info ? "v" + info.version + " · 桌面版" : "桌面版";
}

export function aboutTitle(): string {
  const info = appInfo();
  return info ? "关于 SD Enhance v" + info.version : "关于 SD Enhance";
}

/* ── Theme ─────────────────────────────────────────────────────────────── */
export const THEME_KEY = "re4x-theme";

export function applyThemeChoice(dark: boolean): void {
  const next: "dark" | "light" = dark ? "dark" : "light";
  setColorScheme(next);
  // Persist; a rejected write must not break the theme switch.
  Storage.setItem(THEME_KEY, next).catch(() => {});
}

async function restoreTheme(): Promise<void> {
  try {
    const saved = await Storage.getItem(THEME_KEY);
    if (saved === "dark" || saved === "light") setColorScheme(saved);
  } catch {
    // No stored preference: keep following the system appearance.
  }
}

/* ── Page switching ────────────────────────────────────────────────────── */
export function goPage(next: PageId): void {
  if (page() === next) return;
  page.set(next);
  // Output format follows the task kind: video starts at MP4, images at PNG.
  outputFormat.set(next === "clip" ? "mp4" : "png");
  dismissInfo();
}

export function setMode(next: ScaleMode): void {
  mode.set(next);
}

/* ── Bootstrap: AppInfo, models, startup check, theme ──────────────────── */
let booted = false;

export function bootstrap(): void {
  if (booted) return;
  booted = true;
  void runBootstrap();
}

async function runBootstrap(): Promise<void> {
  await restoreTheme();
  try {
    const info = await backend.appInfo();
    appInfo.set(info);
  } catch (e) {
    showError(errorMessage(e), "初始化失败");
  }
  try {
    const cat = await backend.models();
    const list = Array.isArray(cat.models) ? cat.models.slice() : [];
    catalog.set(list);
    const names = list.map((m) => m.name);
    let chosen = cat.default ?? "";
    if (!names.includes(chosen)) chosen = names.length > 0 ? names[0] : "";
    model.set(chosen);
    if (chosen === "") {
      showInfo("warning", "未找到可用模型，请检查 tools/models/ 目录。", "未找到模型");
    }
  } catch (e) {
    showError(errorMessage(e), "加载模型失败");
  } finally {
    modelsLoaded.set(true);
  }
  try {
    const report = await backend.startupCheck();
    if (report && typeof report === "object") {
      startupReport.set(report);
      const issues = Array.isArray(report.issues) ? report.issues : [];
      const warnings = Array.isArray(report.warnings) ? report.warnings : [];
      if (!report.ok || issues.length > 0) {
        showInfo("error", issues.concat(warnings).join("\n") || "启动检查未通过，请检查 tools/ 与 tools/models/ 目录。", "启动检查未通过");
      } else if (warnings.length > 0) {
        showInfo("warning", warnings.join("\n"), "启动检查");
      }
    }
  } catch (e) {
    showInfo("warning", errorMessage(e), "启动检查失败");
  }
}

/* ── Pickers ───────────────────────────────────────────────────────────── */
export async function pickSingleImage(): Promise<void> {
  try {
    const files = await backend.pickImages(false);
    if (Array.isArray(files) && files.length > 0) singleFile.set(files[0]);
  } catch (e) {
    showError(errorMessage(e), "选择图片失败");
  }
}

export async function pickBatchImages(): Promise<void> {
  try {
    const files = await backend.pickImages(true);
    if (!Array.isArray(files) || files.length === 0) return;
    const merged: string[] = [];
    for (const f of files) if (!merged.includes(f)) merged.push(f);
    batchFiles.set(merged);
  } catch (e) {
    showError(errorMessage(e), "选择图片失败");
  }
}

export function removeBatchFile(path: string): void {
  batchFiles.update((list) => list.filter((p) => p !== path));
}

export async function pickVideoFile(): Promise<void> {
  try {
    const picked = await backend.pickVideo();
    if (typeof picked === "string" && picked.length > 0) videoFile.set(picked);
  } catch (e) {
    showError(errorMessage(e), "选择视频失败");
  }
}

export async function browseDirInput(): Promise<void> {
  try {
    const dir = await backend.pickDirectory();
    if (typeof dir === "string" && dir.length > 0) dirInput.set(dir);
  } catch (e) {
    showError(errorMessage(e), "选择目录失败");
  }
}

export async function browseDirOutput(): Promise<void> {
  try {
    const dir = await backend.pickDirectory();
    if (typeof dir === "string" && dir.length > 0) dirOutput.set(dir);
  } catch (e) {
    showError(errorMessage(e), "选择目录失败");
  }
}

/* ── Drag & drop ───────────────────────────────────────────────────────── */
export interface FileDropEvent {
  uris: string[];
  links?: string[];
}

/** Routes dropped local files to the active page. Accepts exactly the
 *  extensions AppInfo lists, so warnings and the backend agree. */
export function handleFileDrop(event: FileDropEvent): void {
  dismissInfo();
  const current = page();
  if (current === "dir") {
    showInfo("warning", "目录批量页请输入文件夹路径；单张图片可拖到「单张图片」页");
    return;
  }
  const uris = Array.isArray(event.uris) ? event.uris : [];
  // NSH hands absolute `file:` URLs on every desktop: drive / UNC paths on
  // Windows, POSIX `/` paths on Linux and macOS. Parse for the running platform.
  const flavor: PathFlavor = platform.os === "windows" ? "windows" : "posix";
  const paths: string[] = [];
  for (const uri of uris) {
    const path = fileUriToPath(String(uri), flavor);
    if (path) paths.push(path);
  }
  if (current === "single") {
    const exts = imageExtensions();
    const imgs = filterByExtension(paths, exts);
    if (imgs.length === 0) {
      showInfo("warning", "请拖入图片文件（" + extensionHint(exts) + "）");
      return;
    }
    singleFile.set(imgs[0]);
    return;
  }
  if (current === "batch") {
    const exts = imageExtensions();
    const imgs = filterByExtension(paths, exts);
    if (imgs.length === 0) {
      showInfo("warning", "拖入的文件中没有图片（支持 " + extensionHint(exts) + "）");
      return;
    }
    const existing = batchFiles();
    const next = existing.slice();
    let added = 0;
    for (const p of imgs) {
      if (!next.includes(p)) {
        next.push(p);
        added++;
      }
    }
    if (added > 0) {
      batchFiles.set(next);
      showInfo("info", "已添加 " + added + " 张图片");
    } else {
      showInfo("info", "所选图片已在列表中");
    }
    return;
  }
  // video
  const exts = videoExtensions();
  const vids = filterByExtension(paths, exts);
  if (vids.length === 0) {
    showInfo("warning", "请拖入视频文件（" + extensionHint(exts) + "）");
    return;
  }
  videoFile.set(vids[0]);
}

/* ── Submit + polling ──────────────────────────────────────────────────── */
function sleep(ms: number): Promise<void> {
  return new Promise<void>((resolve) => {
    setTimeout(() => resolve(), ms);
  });
}

function buildParams(): { params?: UpscaleParams; error?: string } {
  const chosen = model();
  if (!chosen) {
    return { error: "未找到可用模型，请检查 tools/models/ 目录是否已放置模型文件。" };
  }
  const dim = mode() === "dim";
  let width: number | null = null;
  let height: number | null = null;
  if (dim) {
    width = parsePositiveInt(dimWidth());
    height = parsePositiveInt(dimHeight());
    if (width === null || height === null) {
      return { error: "请输入有效的目标尺寸（宽、高均为正整数）。" };
    }
  }
  // Video tasks only use the primary model. Do not send the image page's
  // second model / blend ratio with submitVideo: a video request is always
  // single-model (secondModel null, mixRatio 0 = pure model 1). The image-page
  // shared signals stay untouched so they are restored when switching back.
  const isVideo = page() === "clip";
  const second = isVideo ? "" : secondModel();
  return {
    params: {
      model: chosen,
      secondModel: second === "" ? null : second,
      mixRatio: isVideo ? 0 : mixRatio(),
      outputFormat: outputFormat(),
      scale: dim ? null : scale(),
      width,
      height,
      crop: dim ? crop() : false,
    },
  };
}

export async function startTask(): Promise<void> {
  // One task at a time: a press while a submission is in flight or a task is
  // active is ignored, in addition to the button being disabled.
  if (submitting() || activeTaskId() !== null) return;
  const current = page();
  let run: ((params: UpscaleParams) => Promise<string>) | null = null;
  if (current === "single") {
    const file = singleFile();
    if (!file) {
      showInfo("warning", "请先选择图片");
      return;
    }
    run = (params) => backend.submitSingle(file, params);
  } else if (current === "batch") {
    const files = batchFiles();
    if (files.length === 0) {
      showInfo("warning", "请先选择图片");
      return;
    }
    const copy = files.slice();
    run = (params) => backend.submitFiles(copy, params);
  } else if (current === "dir") {
    const input = dirInput().trim();
    if (!input) {
      showInfo("warning", "请输入输入目录");
      return;
    }
    const output = dirOutput().trim();
    run = (params) => backend.submitDirectory(input, output.length > 0 ? output : null, params);
  } else {
    const video = videoFile();
    if (!video) {
      showInfo("warning", "请先选择视频");
      return;
    }
    run = (params) => backend.submitVideo(video, params);
  }
  const built = buildParams();
  if (!built.params) {
    showInfo("warning", built.error ?? "参数无效");
    return;
  }
  const params = built.params;
  const submit = run;

  submitting.set(true);
  // A new run clears the previous results, progress and message.
  results.set([]);
  taskState.set(null);
  dismissInfo();
  let id = "";
  try {
    id = await submit(params);
  } catch (e) {
    showError(errorMessage(e));
    submitting.set(false);
    return;
  }
  submitting.set(false);
  if (typeof id !== "string" || id.length === 0) {
    showError("后端没有返回任务编号。");
    return;
  }
  activeTaskId.set(id);
  taskState.set({
    id,
    status: "queued",
    stage: "queued",
    progress: 0,
    stageDone: null,
    stageTotal: null,
    results: [],
    error: null,
  });
  void pollTask(id);
}

/** Polls `task(id)` every ~500 ms, one request at a time: the next sleep is
 *  scheduled only after the previous await settled. Stops on a terminal
 *  status or when the active task changed. */
async function pollTask(id: string): Promise<void> {
  while (activeTaskId() === id) {
    await sleep(POLL_INTERVAL_MS);
    if (activeTaskId() !== id) return;
    let snapshot: TaskState | null;
    try {
      snapshot = await backend.task(id);
    } catch (e) {
      if (activeTaskId() !== id) return;
      finishActiveTask();
      showError(errorMessage(e));
      return;
    }
    if (activeTaskId() !== id) return;
    if (snapshot === null || snapshot === undefined) {
      finishActiveTask();
      showError("任务状态不可用：后端没有找到该任务。");
      return;
    }
    taskState.set(snapshot);
    if (isSucceeded(snapshot.status)) {
      const list: TaskResult[] = Array.isArray(snapshot.results) ? snapshot.results.slice() : [];
      results.set(list);
      finishActiveTask();
      if (list.length === 0) showError("没有生成结果（请查看上方错误信息）");
      return;
    }
    if (isFailed(snapshot.status)) {
      finishActiveTask();
      const message = snapshot.error && snapshot.error.length > 0 ? snapshot.error : "任务失败（后端未提供错误信息）。";
      showError(message);
      return;
    }
  }
}

function finishActiveTask(): void {
  activeTaskId.set(null);
}

/** The status text next to the submit button. */
export function statusText(): string {
  if (submitting() || activeTaskId() !== null) return "任务进行中…";
  const t = taskState();
  if (t) {
    if (isSucceeded(t.status)) return "完成";
    if (isFailed(t.status)) return "失败";
  }
  return "就绪";
}

export function busy(): boolean {
  return submitting() || activeTaskId() !== null;
}

/* ── Result actions ────────────────────────────────────────────────────── */
export async function openResultFile(path: string): Promise<void> {
  try {
    await backend.openResult(path);
  } catch (e) {
    showError(errorMessage(e), "打开失败");
  }
}

export async function revealResultFile(path: string): Promise<void> {
  try {
    await backend.revealResult(path);
  } catch (e) {
    showError(errorMessage(e), "无法打开所在文件夹");
  }
}

export async function saveResultAs(source: string, suggestedName: string): Promise<void> {
  dismissInfo();
  let dest: string | null;
  try {
    dest = await backend.pickSavePath(suggestedName);
  } catch (e) {
    showError(errorMessage(e), "保存失败");
    return;
  }
  if (dest === null || dest === undefined || dest === "") return; // cancelled: nothing to say
  try {
    await backend.saveResult(source, dest);
  } catch (e) {
    showError(errorMessage(e), "保存失败");
    return;
  }
  showInfo("success", "已保存到 " + dest, "已保存");
}

/* ── Clear cache ───────────────────────────────────────────────────────── */
export function openClearConfirm(): void {
  confirmOpen.set(true);
}

export function closeClearConfirm(): void {
  confirmOpen.set(false);
}

export async function runClearCache(): Promise<void> {
  confirmOpen.set(false);
  if (clearing()) return;
  clearing.set(true);
  dismissInfo();
  let result: ClearCacheResult | null = null;
  try {
    result = await backend.clearCache();
  } catch (e) {
    clearing.set(false);
    showError(errorMessage(e));
    return;
  }
  clearing.set(false);
  if (result && result.success) {
    showInfo("success", "已释放 " + fmtBytes(Number(result.freedBytes) || 0), "缓存已清理");
  } else if (result && result.error === "tasks-running") {
    showInfo("warning", "有任务正在处理,请等待完成后再清理缓存。", "无法清理");
  } else {
    showError((result && result.error) || "清理缓存失败");
  }
}

/* ── About actions ─────────────────────────────────────────────────────── */
export async function openRepository(): Promise<void> {
  const url = repoUrl();
  try {
    const result = await openUrl(url);
    if (result && result.opened === false) {
      showInfo("warning", "无法打开浏览器，请复制仓库链接后手动访问：" + url, "无法打开链接");
    }
  } catch (e) {
    showInfo("warning", errorMessage(e), "无法打开链接");
  }
}

export async function copyRepositoryLink(): Promise<void> {
  const url = repoUrl();
  try {
    const wrote = await Clipboard.writeText(url);
    if (wrote === "written") {
      showInfo("success", "仓库链接已复制到剪贴板", "已复制");
    } else if (wrote === "requested") {
      showInfo("info", "已请求复制仓库链接，请确认剪贴板内容。", "已请求复制");
    } else {
      showInfo("warning", "复制失败，请手动复制：" + url, "无法复制");
    }
  } catch (e) {
    showInfo("warning", "复制失败，请手动复制：" + url, "无法复制");
  }
}

export async function openLogFolder(): Promise<void> {
  try {
    await backend.openLogFolder();
  } catch (e) {
    showError(errorMessage(e), "无法打开日志文件夹");
  }
}
