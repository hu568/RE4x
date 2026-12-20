// Headless tests for the About dialog, the clear-cache confirmation, theme
// persistence and window closing. All native calls are fakes (tests/fake.ts).
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { makeFakes, openOptions, type Fakes } from "./fake";

const REPO_URL = "https://github.com/hu568/RE4x";
const REPO_DISPLAY = "github.com/hu568/RE4x";

async function boot(
  fakeOverrides?: Parameters<typeof makeFakes>[0],
  extraOpen?: Record<string, unknown>,
  beforeOpen?: (fake: Fakes) => void,
): Promise<{ app: App; fake: Fakes }> {
  const fake = makeFakes(fakeOverrides);
  if (beforeOpen) beforeOpen(fake);
  const app = await open("../App.tsx", openOptions(fake, extraOpen));
  return { app, fake };
}

function has(app: App, text: string): boolean {
  return app.texts().indexOf(text) >= 0;
}

function contains(app: App, text: string): boolean {
  return app.texts().some((t) => t.indexOf(text) >= 0);
}

test("About: title reads AppInfo.version, filter-only copy, relative log path and no absolute path", async () => {
  const { app } = await boot();
  expect(app.shows("id:about-title")).toBe(false);
  await app.press("id:nav-about");
  expect(app.shows("id:about-title")).toBe(true);
  expect(app.shows("id:about-dialog")).toBe(true);
  expect(has(app, "关于 SD Enhance v3.0.0")).toBe(true);
  // What the app is, what it does (ffmpeg's embedded filter), model detection.
  expect(contains(app, "Stable Diffusion")).toBe(true);
  expect(contains(app, "ffmpeg 内嵌的 realesrgan")).toBe(true);
  expect(contains(app, "Real-ESRGAN · ncnn-Vulkan")).toBe(true);
  expect(has(app, "单张图片、批量、目录批量、视频统一由内嵌 realesrgan 滤镜放大")).toBe(true);
  expect(has(app, "支持 1–8x 比例放大或精确目标尺寸")).toBe(true);
  expect(has(app, "支持双模型混合（ffmpeg blend）")).toBe(true);
  expect(has(app, "本地处理，无需上传，无需联网")).toBe(true);
  expect(contains(app, "模型自动探测 tools/models/")).toBe(true);
  expect(contains(app, "推理：ffmpeg 内嵌 realesrgan 滤镜")).toBe(true);
  // The old standalone-engine, two-step pipeline copy is gone under filter-only.
  expect(contains(app, "realesrgan-ncnn-vulkan")).toBe(false);
  expect(contains(app, "两步管线")).toBe(false);
  // Repository link from AppInfo (display form), copy button, log relative path.
  expect(has(app, REPO_DISPLAY)).toBe(true);
  expect(has(app, "复制链接")).toBe(true);
  expect(has(app, "logs" + String.fromCharCode(92) + "sd-enhance.log")).toBe(true);
  expect(has(app, "打开日志文件夹")).toBe(true);
  // The UI never shows an absolute log path.
  expect(app.texts().some((t) => /[A-Za-z]:\\/.test(t))).toBe(false);

  // Closing with 「关闭」 hides the dialog; reopening works.
  await app.press("id:about-close");
  expect(app.shows("id:about-title")).toBe(false);
  await app.press("id:nav-about");
  expect(app.shows("id:about-title")).toBe(true);
  // Escape also closes a Dialog (native cancel → onOpenChange).
  await app.keyboard.press("escape");
  expect(app.shows("id:about-title")).toBe(false);
});

test("About: the version and repository URL come from AppInfo", async () => {
  const { app } = await boot({ info: { version: "9.8.7", repoUrl: "https://example.org/acme/re4x" } });
  expect(has(app, "v9.8.7 · 桌面版")).toBe(true);
  expect(has(app, "v3.0.0 · 桌面版")).toBe(false);
  await app.press("id:nav-about");
  expect(has(app, "关于 SD Enhance v9.8.7")).toBe(true);
  expect(has(app, "example.org/acme/re4x")).toBe(true);
  await app.press("id:about-repo-open");
  expect(app.openedUrls()).toEqual(["https://example.org/acme/re4x"]);
});

test("About: GitHub link opens through openUrl, records the URL and reports failure", async () => {
  const { app } = await boot();
  await app.press("id:nav-about");
  await app.press("id:about-repo-open");
  expect(app.openedUrls()).toEqual([REPO_URL]);
  expect(app.shows("id:about-infobar")).toBe(false);

  // When no app can open it, the UI tells the user (warning InfoBar inside the dialog).
  await app.failOpenUrls(REPO_URL);
  await app.press("id:about-repo-open");
  expect(app.openedUrls()).toEqual([REPO_URL, REPO_URL]);
  expect(app.shows("id:about-infobar")).toBe(true);
  expect(has(app, "无法打开链接")).toBe(true);
  expect(contains(app, "无法打开浏览器")).toBe(true);
  // The InfoBar in the main area mirrors the message too.
  expect(app.shows("id:infobar")).toBe(true);
  await app.press("id:about-infobar-close");
  expect(app.shows("id:about-infobar")).toBe(false);
  expect(app.shows("id:infobar")).toBe(false);
});

test("About: 复制链接 writes the repository URL to the clipboard", async () => {
  // The headless clipboard reports "requested": the text is on the clipboard,
  // but the platform does not confirm it, so the UI says so.
  const { app } = await boot();
  await app.press("id:nav-about");
  await app.press("id:about-copy-repo");
  expect(app.clipboard()).toBe(REPO_URL);
  expect(app.shows("id:about-infobar")).toBe(true);
  expect(has(app, "已请求复制")).toBe(true);
  expect(contains(app, "已请求复制仓库链接，请确认剪贴板内容。")).toBe(true);

  // When the platform confirms the write, the success feedback is shown.
  const written = await boot(undefined, undefined, (fake) => {
    fake.modules["nsh"] = { "Clipboard.writeText": async () => "written" };
  });
  await written.app.press("id:nav-about");
  await written.app.press("id:about-copy-repo");
  expect(written.app.shows("id:about-infobar")).toBe(true);
  expect(has(written.app, "已复制")).toBe(true);
  expect(has(written.app, "仓库链接已复制到剪贴板")).toBe(true);
});

test("About: clipboard failures and unconfirmed writes give the right feedback", async () => {
  const failed = await boot(undefined, undefined, (fake) => {
    fake.modules["nsh"] = { "Clipboard.writeText": async () => "failed" };
  });
  await failed.app.press("id:nav-about");
  await failed.app.press("id:about-copy-repo");
  expect(has(failed.app, "无法复制")).toBe(true);
  expect(contains(failed.app, "复制失败，请手动复制：" + REPO_URL)).toBe(true);

  const requested = await boot(undefined, undefined, (fake) => {
    fake.modules["nsh"] = { "Clipboard.writeText": async () => "requested" };
  });
  await requested.app.press("id:nav-about");
  await requested.app.press("id:about-copy-repo");
  expect(has(requested.app, "已请求复制")).toBe(true);
  expect(contains(requested.app, "已请求复制仓库链接")).toBe(true);

  // A rejected clipboard call is reported the same way as refused.
  const rejected = await boot(undefined, undefined, (fake) => {
    fake.modules["nsh"] = {
      "Clipboard.writeText": async () => {
        throw "剪贴板不可用";
      },
    };
  });
  await rejected.app.press("id:nav-about");
  await rejected.app.press("id:about-copy-repo");
  expect(has(rejected.app, "无法复制")).toBe(true);
  expect(contains(rejected.app, REPO_URL)).toBe(true);
});

test("About: 打开日志文件夹 calls Re4x.openLogFolder and surfaces errors", async () => {
  const { app, fake } = await boot();
  await app.press("id:nav-about");
  await app.press("id:about-open-log");
  expect(fake.callCount("openLogFolder")).toBe(1);

  fake.override("Re4x.openLogFolder", () => {
    throw "无法打开日志目录：不存在";
  });
  await app.press("id:about-open-log");
  expect(has(app, "无法打开日志文件夹")).toBe(true);
  expect(has(app, "无法打开日志目录：不存在")).toBe(true);
});

test("Clear cache: confirm dialog, cancel does nothing, confirm shows freed bytes", async () => {
  const { app, fake } = await boot();
  fake.opts.clearCacheQueue = [{ success: true, freedBytes: 104857600, error: null }];
  expect(app.shows("id:confirm-dialog")).toBe(false);

  await app.press("id:nav-clear-cache");
  expect(app.shows("id:confirm-dialog")).toBe(true);
  expect(app.shows("id:confirm-title")).toBe(true);
  expect(app.shows("id:confirm-message")).toBe(true);
  expect(contains(app, "此操作不可恢复")).toBe(true);
  expect(fake.callCount("clearCache")).toBe(0);

  await app.press("id:confirm-cancel");
  expect(app.shows("id:confirm-dialog")).toBe(false);
  expect(fake.callCount("clearCache")).toBe(0);
  expect(app.shows("id:infobar")).toBe(false);

  await app.press("id:nav-clear-cache");
  await app.press("id:confirm-ok");
  expect(fake.callCount("clearCache")).toBe(1);
  expect(app.shows("id:confirm-dialog")).toBe(false);
  expect(app.shows("id:infobar")).toBe(true);
  expect(has(app, "缓存已清理")).toBe(true);
  expect(has(app, "已释放 100 MB")).toBe(true);

  // A smaller amount uses the old fmtBytes formatting (1.5 KB for 1536 bytes).
  fake.opts.clearCacheQueue = [{ success: true, freedBytes: 1536, error: null }];
  await app.press("id:nav-clear-cache");
  await app.press("id:confirm-ok");
  expect(has(app, "已释放 1.5 KB")).toBe(true);

  // 0 bytes → 0 B; the message is still a success.
  fake.opts.clearCacheQueue = [{ success: true, freedBytes: 0, error: null }];
  await app.press("id:nav-clear-cache");
  await app.press("id:confirm-ok");
  expect(has(app, "已释放 0 B")).toBe(true);
});

test("Clear cache: tasks-running is a warning, other failures are errors", async () => {
  const { app, fake } = await boot();
  fake.opts.clearCacheQueue = [{ success: false, freedBytes: 0, error: "tasks-running" }];
  await app.press("id:nav-clear-cache");
  await app.press("id:confirm-ok");
  expect(app.shows("id:infobar")).toBe(true);
  expect(has(app, "无法清理")).toBe(true);
  expect(has(app, "有任务正在处理,请等待完成后再清理缓存。")).toBe(true);
  expect(contains(app, "已释放")).toBe(false);

  fake.opts.clearCacheQueue = [{ success: false, freedBytes: 0, error: "TMP 目录被占用" }];
  await app.press("id:nav-clear-cache");
  await app.press("id:confirm-ok");
  expect(has(app, "出错了")).toBe(true);
  expect(has(app, "TMP 目录被占用")).toBe(true);

  // A rejected native call is also an error InfoBar.
  fake.override("Re4x.clearCache", () => {
    throw "访问被拒绝";
  });
  await app.press("id:nav-clear-cache");
  await app.press("id:confirm-ok");
  expect(has(app, "访问被拒绝")).toBe(true);
  expect(app.shows("id:confirm-dialog")).toBe(false);

  // Clearing the InfoBar works.
  await app.press("id:infobar-close");
  expect(app.shows("id:infobar")).toBe(false);
});

test("Clear cache: any time it is allowed the backend is called even while a task is active", async () => {
  const { app, fake } = await boot();
  // A task is active in the UI, yet the backend decides: it answers tasks-running.
  fake.opts.pickImagesQueue = [["C:" + "\\" + "pics\\cat.png"]];
  await app.press("id:single-pick");
  fake.opts.taskQueue = [
    { id: "a1b2c3d4", status: "running", stage: "upscaling", progress: 20, stageDone: null, stageTotal: null, results: [], error: null },
  ];
  await app.press("id:submit-btn");
  await app.clock!.runFor(500);
  expect(app.shows("id:progress-wrap")).toBe(true);
  fake.opts.clearCacheQueue = [{ success: false, freedBytes: 0, error: "tasks-running" }];
  await app.press("id:nav-clear-cache");
  await app.press("id:confirm-ok");
  expect(fake.callCount("clearCache")).toBe(1);
  expect(has(app, "有任务正在处理,请等待完成后再清理缓存。")).toBe(true);
  // The running task's progress area is unaffected by the warning.
  expect(app.shows("id:progress-wrap")).toBe(true);
  expect(has(app, "模型放大中")).toBe(true);
});

test("theme: the switch follows the system appearance by default", async () => {
  const { app, fake } = await boot();
  const rootBg = (a: App): string | undefined => (a.viewStyle("id:app-root") as { backgroundColor?: string } | null)?.backgroundColor;
  expect(rootBg(app)).toBe("#e1e6eaff");
  expect(app.accessibility("id:theme-switch")?.checked).toBe("false");
  // No stored preference → nothing written yet.
  expect(app.storage()["re4x-theme"]).toBeUndefined();
  expect(fake.callCount("appInfo")).toBe(1);

  // The dark-mode switch sets the appearance at once and persists the choice.
  await app.press("id:theme-switch");
  expect(rootBg(app)).toBe("#23272aff");
  expect(app.accessibility("id:theme-switch")?.checked).toBe("true");
  expect(app.storage()["re4x-theme"]).toBe("dark");

  // Other palette-coloured surfaces follow (the nav panel and the page title).
  const navBg = (app.viewStyle("id:nav-panel") as { backgroundColor?: string } | null)?.backgroundColor;
  expect(navBg).toBe("#1c1f21ff");
  expect(app.spanStyle("text:放大设置").color).toBe("#ffffffff");

  // Back to light.
  await app.press("id:theme-switch");
  expect(rootBg(app)).toBe("#e1e6eaff");
  expect(app.accessibility("id:theme-switch")?.checked).toBe("false");
  expect(app.storage()["re4x-theme"]).toBe("light");
  expect(app.spanStyle("text:放大设置").color).toBe("#374049ff");
});

test("theme: a stored preference is restored at startup", async () => {
  const rootBg = (a: App): string | undefined => (a.viewStyle("id:app-root") as { backgroundColor?: string } | null)?.backgroundColor;

  // System light + stored dark → dark.
  const dark = await boot(undefined, { storage: { "re4x-theme": "dark" }, colorScheme: "light" });
  expect(rootBg(dark.app)).toBe("#23272aff");
  expect(dark.app.accessibility("id:theme-switch")?.checked).toBe("true");
  // The stored value is left as it was.
  expect(dark.app.storage()["re4x-theme"]).toBe("dark");

  // System dark + no stored value → follow the system (dark), and toggling persists.
  const systemDark = await boot(undefined, { colorScheme: "dark" });
  expect(rootBg(systemDark.app)).toBe("#23272aff");
  expect(systemDark.app.accessibility("id:theme-switch")?.checked).toBe("true");
  expect(systemDark.app.storage()["re4x-theme"]).toBeUndefined();
  await systemDark.app.press("id:theme-switch");
  expect(rootBg(systemDark.app)).toBe("#e1e6eaff");
  expect(systemDark.app.storage()["re4x-theme"]).toBe("light");

  // System dark + stored light → light.
  const light = await boot(undefined, { storage: { "re4x-theme": "light" }, colorScheme: "dark" });
  expect(rootBg(light.app)).toBe("#e1e6eaff");
  expect(light.app.accessibility("id:theme-switch")?.checked).toBe("false");
  expect(light.app.storage()["re4x-theme"]).toBe("light");
});

test("closing the window awaits Re4x.shutdown() before the window goes", async () => {
  const { app, fake } = await boot();
  expect(fake.callCount("shutdown")).toBe(0);
  expect(app.window("main").state()).not.toBeNull();

  await app.window("main").pressClose();
  // closeOnPress is false: the app hears closePress, shuts the backend down and
  // only then closes the window itself.
  expect(fake.callCount("shutdown")).toBe(1);
  expect(app.quit()).toBe(true);
});

test("closing still happens when shutdown rejects", async () => {
  let shutdowns = 0;
  const { app } = await boot(undefined, undefined, (f) => {
    f.override("Re4x.shutdown", () => {
      shutdowns++;
      throw "清理超时";
    });
  });
  await app.window("main").pressClose();
  expect(shutdowns).toBe(1);
  expect(app.quit()).toBe(true);
});
