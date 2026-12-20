// Shared fakes for the headless UI tests. Every native export the UI touches is
// replaced by a stand-in (see nsh docs "Faking native modules"); no engine,
// ffmpeg, real dialog or Rust code runs.
import type {
  AppInfo,
  ClearCacheResult,
  ModelInfo,
  StartupReport,
  TaskResult,
  TaskState,
  UpscaleParams,
} from "../src/backend";

export const APP_INFO: AppInfo = {
  version: "3.0.0",
  repoUrl: "https://github.com/hu568/RE4x",
  logRelativePath: "logs\\sd-enhance.log",
  imageExtensions: [".jpg", ".jpeg", ".png", ".webp", ".bmp", ".tiff"],
  videoExtensions: [".mp4", ".webm", ".avi", ".mov", ".mkv"],
  imageFormats: ["png", "jpg"],
  videoFormats: ["mp4", "mov", "gif"],
};

/** The same metadata as a Unix backend reports it: the log path is relative to
 *  the app root and written with `/` separators. */
export const APP_INFO_LINUX: AppInfo = {
  ...APP_INFO,
  logRelativePath: "logs/sd-enhance.log",
};

export const MODELS: ModelInfo[] = [
  { name: "realesrgan-x4plus-anime", displayName: "R-ESRGAN 4x+ Anime", maxScale: 4, description: "动漫图片" },
  { name: "realesrgan-x4plus", displayName: "R-ESRGAN 4x+", maxScale: 4, description: "通用图片" },
  { name: "spanv2", displayName: "SPANV2", maxScale: 4, description: "高效细节增强" },
];

export const OK_STARTUP: StartupReport = { ok: true, issues: [], warnings: [] };

export type FakeFn = (...args: any[]) => unknown;

export interface Fakes {
  modules: Record<string, Record<string, FakeFn>>;
  calls: Record<string, any[][]>;
  opts: {
    info: AppInfo;
    models: ModelInfo[];
    defaultModel: string | null;
    startup: StartupReport;
    submitId: string;
    pickImagesQueue: string[][];
    pickVideoQueue: (string | null)[];
    pickDirectoryQueue: (string | null)[];
    pickSaveQueue: (string | null)[];
    clearCacheQueue: ClearCacheResult[];
    taskQueue: TaskState[];
    taskCalls: number;
    // set by tests that want to hold a call open
    taskDeferred: Deferred<TaskState | null> | null;
  };
  /** Calls recorded for one export, e.g. calls["submitSingle"]. */
  callCount(name: string): number;
  lastCall(name: string): any[] | undefined;
  /** Replaces one export of the fake module (stand-in: function returning a promise). */
  override(exportName: string, fn: FakeFn): void;
  /** Builds the modules object for open(). */
  use(): Record<string, Record<string, FakeFn>>;
}

export interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
}

export function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** A TaskState snapshot with test-friendly defaults. */
export function snapshot(id: string, patch: Partial<TaskState>): TaskState {
  return {
    id,
    status: "running",
    stage: "preparing",
    progress: 0,
    stageDone: null,
    stageTotal: null,
    results: [],
    error: null,
    ...patch,
  };
}

export function makeFakes(overrides?: {
  info?: Partial<AppInfo>;
  models?: ModelInfo[];
  defaultModel?: string | null;
  startup?: StartupReport;
  submitId?: string;
}): Fakes {
  const calls: Record<string, any[][]> = {};
  const record = (name: string, args: any[]): void => {
    if (!calls[name]) calls[name] = [];
    calls[name].push(args);
  };

  const opts: Fakes["opts"] = {
    info: { ...APP_INFO, ...(overrides?.info ?? {}) },
    models: overrides?.models ? overrides.models.slice() : MODELS.slice(),
    defaultModel: overrides?.defaultModel !== undefined ? overrides.defaultModel : "realesrgan-x4plus-anime",
    startup: overrides?.startup ?? OK_STARTUP,
    submitId: overrides?.submitId ?? "a1b2c3d4",
    pickImagesQueue: [],
    pickVideoQueue: [],
    pickDirectoryQueue: [],
    pickSaveQueue: [],
    clearCacheQueue: [{ success: true, freedBytes: 1536, error: null }],
    taskQueue: [],
    taskCalls: 0,
    taskDeferred: null,
  };

  // A stable stand-in per export that dispatches to a replaceable implementation,
  // so tests can override an export AFTER open() (the app already captured the stand-in).
  const impls: Record<string, FakeFn> = {};
  const modules: Record<string, Record<string, FakeFn>> = { "re4x-native": {} };
  const defaults: Record<string, FakeFn> = {
    "Re4x.appInfo": (...args: any[]) => { record("appInfo", args); return opts.info; },
    "Re4x.startupCheck": (...args: any[]) => { record("startupCheck", args); return opts.startup; },
    "Re4x.models": (...args: any[]) => { record("models", args); return { models: opts.models, default: opts.defaultModel }; },
    "Re4x.pickImages": (...args: any[]) => { record("pickImages", args); const next = opts.pickImagesQueue.shift(); return next ?? []; },
    "Re4x.pickVideo": (...args: any[]) => { record("pickVideo", args); const next = opts.pickVideoQueue.shift(); return next === undefined ? null : next; },
    "Re4x.pickDirectory": (...args: any[]) => { record("pickDirectory", args); const next = opts.pickDirectoryQueue.shift(); return next === undefined ? null : next; },
    "Re4x.pickSavePath": (...args: any[]) => { record("pickSavePath", args); const next = opts.pickSaveQueue.shift(); return next === undefined ? null : next; },
    "Re4x.submitSingle": (...args: any[]) => { record("submitSingle", args); return opts.submitId; },
    "Re4x.submitFiles": (...args: any[]) => { record("submitFiles", args); return opts.submitId; },
    "Re4x.submitDirectory": (...args: any[]) => { record("submitDirectory", args); return opts.submitId; },
    "Re4x.submitVideo": (...args: any[]) => { record("submitVideo", args); return opts.submitId; },
    "Re4x.task": (...args: any[]) => {
          record("task", args);
          opts.taskCalls++;
          if (opts.taskDeferred) return opts.taskDeferred.promise;
          const queue = opts.taskQueue;
          if (queue.length === 0) return null;
          const idx = Math.min(opts.taskCalls - 1, queue.length - 1);
          return queue[idx];
        },
    "Re4x.clearCache": (...args: any[]) => { record("clearCache", args); return opts.clearCacheQueue.shift() ?? { success: true, freedBytes: 0, error: null }; },
    "Re4x.openResult": (...args: any[]) => { record("openResult", args); return undefined; },
    "Re4x.revealResult": (...args: any[]) => { record("revealResult", args); return undefined; },
    "Re4x.saveResult": (...args: any[]) => { record("saveResult", args); return undefined; },
    "Re4x.openLogFolder": (...args: any[]) => { record("openLogFolder", args); return undefined; },
    "Re4x.shutdown": (...args: any[]) => { record("shutdown", args); return undefined; },
  };
  for (const name of Object.keys(defaults)) {
    impls[name] = defaults[name];
    modules["re4x-native"][name] = (...args: any[]) => impls[name](...args);
  }
  const fake: Fakes = {
    modules,
    calls,
    opts,
    callCount(name: string) {
      return (calls[name] ?? []).length;
    },
    lastCall(name: string) {
      const list = calls[name];
      return list && list.length > 0 ? list[list.length - 1] : undefined;
    },
    override(exportName: string, fn: FakeFn) {
      impls[exportName] = fn;
    },
    use() {
      return modules;
    },
  };
  return fake;
}

/** A result card fixture. The default path is Windows-shaped; Linux tests
 *  pass their own POSIX path as the second argument. */
export function result(filename: string, path = "C:\\Users\\me\\AppData\\Local\\Temp\\out\\" + filename): TaskResult {
  return { path, filename };
}

/** Options for open() shared by every test: desktop window, fixed size, manual
 *  clock. The platform defaults to `"windows"` for the existing Windows-shaped
 *  fixtures; pass `{ platform: "linux" }` in `extra` to run the same app and
 *  fakes as the Linux desktop (POSIX parsing, `platform.os === "linux"`). */
export function openOptions(fake: Fakes, extra?: Record<string, unknown>): any {
  return {
    width: 1120,
    height: 780,
    platform: "windows",
    clock: {},
    modules: fake.use(),
    ...(extra ?? {}),
  };
}

export type Params = UpscaleParams;