// The one and only place that imports the Rust module `re4x-native`.
// Everything else in the UI goes through the narrow `Backend` interface so
// headless tests can stand in for the native side with `open(..., { modules })`.
import { Re4x } from "re4x-native";

/** App metadata and the extension / format lists shared with the backend. */
export interface AppInfo {
  version: string;
  repoUrl: string;
  logRelativePath: string;
  imageExtensions: string[];
  videoExtensions: string[];
  imageFormats: string[];
  videoFormats: string[];
}

/** Result of the startup self-check. */
export interface StartupReport {
  ok: boolean;
  issues: string[];
  warnings: string[];
}

/** One installed model. */
export interface ModelInfo {
  name: string;
  displayName: string;
  maxScale: number;
  description: string;
}

/** Installed models plus the model the UI should pre-select. */
export interface ModelCatalog {
  models: ModelInfo[];
  // Rust Option fields come across as optional (possibly undefined) or null.
  default?: string | null;
}

/** Raw upscale parameters sent to the backend. */
export interface UpscaleParams {
  model: string;
  secondModel?: string | null;
  mixRatio: number;
  outputFormat: string;
  scale?: number | null;
  width?: number | null;
  height?: number | null;
  crop: boolean;
}

export type TaskStatus = "queued" | "running" | "succeeded" | "failed";

export type Stage =
  | "queued"
  | "preparing"
  | "upscaling"
  | "resizing"
  | "blending"
  | "extractingFrames"
  | "upscalingFrames"
  | "resizingFrames"
  | "merging"
  | "upscalingVideo"
  | "finalizing"
  | "done";

export interface TaskResult {
  path: string;
  filename: string;
}

export interface TaskState {
  id: string;
  status: TaskStatus;
  stage: Stage;
  progress: number;
  stageDone?: number | null;
  stageTotal?: number | null;
  results: TaskResult[];
  error?: string | null;
}

export interface ClearCacheResult {
  success: boolean;
  freedBytes: number;
  error?: string | null;
}

/** The operations the UI needs from the native core. */
export interface Backend {
  appInfo(): Promise<AppInfo>;
  startupCheck(): Promise<StartupReport>;
  models(): Promise<ModelCatalog>;
  pickImages(multiple: boolean): Promise<string[]>;
  pickVideo(): Promise<string | null>;
  pickDirectory(): Promise<string | null>;
  pickSavePath(suggestedName: string): Promise<string | null>;
  submitSingle(path: string, params: UpscaleParams): Promise<string>;
  submitFiles(paths: string[], params: UpscaleParams): Promise<string>;
  submitDirectory(inputDir: string, outputDir: string | null, params: UpscaleParams): Promise<string>;
  submitVideo(path: string, params: UpscaleParams): Promise<string>;
  task(taskId: string): Promise<TaskState | null>;
  clearCache(): Promise<ClearCacheResult>;
  openResult(path: string): Promise<void>;
  revealResult(path: string): Promise<void>;
  saveResult(source: string, destination: string): Promise<void>;
  openLogFolder(): Promise<void>;
  shutdown(): Promise<void>;
}

/** The real backend: thin calls into the `Re4x` module (snake_case in Rust
 *  becomes camelCase in TS). It is built lazily so the stand-ins in a headless
 * run are read at call time. */
export const nativeBackend: Backend = {
  appInfo: () => Re4x.appInfo(),
  startupCheck: () => Re4x.startupCheck(),
  models: () => Re4x.models(),
  pickImages: (multiple) => Re4x.pickImages(multiple),
  pickVideo: () => Re4x.pickVideo(),
  pickDirectory: () => Re4x.pickDirectory(),
  pickSavePath: (suggestedName) => Re4x.pickSavePath(suggestedName),
  submitSingle: (path, params) => Re4x.submitSingle(path, params),
  submitFiles: (paths, params) => Re4x.submitFiles(paths, params),
  submitDirectory: (inputDir, outputDir, params) => Re4x.submitDirectory(inputDir, outputDir, params),
  submitVideo: (path, params) => Re4x.submitVideo(path, params),
  task: (taskId) => Re4x.task(taskId),
  clearCache: () => Re4x.clearCache(),
  openResult: (path) => Re4x.openResult(path),
  revealResult: (path) => Re4x.revealResult(path),
  saveResult: (source, destination) => Re4x.saveResult(source, destination),
  openLogFolder: () => Re4x.openLogFolder(),
  shutdown: () => Re4x.shutdown(),
};
