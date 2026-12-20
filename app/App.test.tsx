// Headless UI tests for the main workspace flows. No engine, ffmpeg or real
// dialog runs: every Re4x export is a test fake (see tests/fake.ts).
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { makeFakes, openOptions, result, snapshot, type Fakes } from "./tests/fake";

const BS = "\\";
const pic = (name: string) => "C:" + BS + "pics" + BS + name;
const vid = (name: string) => "C:" + BS + "videos" + BS + name;

async function boot(overrides?: Parameters<typeof makeFakes>[0]): Promise<{ app: App; fake: Fakes }> {
  const fake = makeFakes(overrides);
  const app = await open("./App.tsx", openOptions(fake));
  return { app, fake };
}

function showsText(app: App, text: string): boolean {
  return app.texts().indexOf(text) >= 0;
}

// For a multi-line message (an InfoBar may join several sentences with newlines).
function containsText(app: App, text: string): boolean {
  return app.texts().some((t) => t.indexOf(text) >= 0);
}

function value(app: App, testID: string): string {
  return app.value("id:" + testID) ?? "";
}

function countText(app: App, text: string): number {
  return app.texts().filter((t) => t === text).length;
}

// On a page the title text appears twice: once in the nav, once as the page
// heading. Off that page, only the nav entry remains.
function onPage(app: App, title: string): boolean {
  return countText(app, title) === 2;
}

test("boots with the app shell, model, format and ready status", async () => {
  const { app, fake } = await boot();
  expect(app.shows("id:app-root")).toBe(true);
  expect(app.shows("id:nav-panel")).toBe(true);
  expect(app.shows("id:page-title")).toBe(true);
  expect(onPage(app, "单张图片")).toBe(true);
  expect(onPage(app, "批量处理")).toBe(false);
  for (const label of ["单张图片", "批量处理", "目录批量", "视频处理", "清理缓存", "关于", "深色模式"]) {
    expect(showsText(app, label)).toBe(true);
  }
  expect(showsText(app, "v3.0.0 · 桌面版")).toBe(true);
  expect(showsText(app, "放大设置")).toBe(true);
  expect(showsText(app, "开始")).toBe(true);
  expect(showsText(app, "开始处理")).toBe(true);
  expect(showsText(app, "就绪")).toBe(true);
  // AppInfo, models and the startup check were each fetched once.
  expect(fake.callCount("appInfo")).toBe(1);
  expect(fake.callCount("models")).toBe(1);
  expect(fake.callCount("startupCheck")).toBe(1);
  // The default model is pre-selected by the backend's `default`.
  expect(value(app, "model-input")).toBe("R-ESRGAN 4x+ Anime（动漫图片）");
  expect(value(app, "format-input")).toBe("PNG（无损）");
  // Scale mode is the default: 4.0x, 1–8 slider; no dimension fields.
  expect(showsText(app, "4.0x")).toBe(true);
  expect(app.shows("id:scale-slider")).toBe(true);
  expect(app.shows("id:dim-width")).toBe(false);
  expect(app.shows("id:crop-switch")).toBe(false);
  // Without a second model the mix slider is hidden.
  expect(value(app, "second-model-input")).toBe("");
  expect(app.shows("id:mix-slider")).toBe(false);
  // Nothing wrong at startup: no InfoBar.
  expect(app.shows("id:infobar")).toBe(false);
  expect(app.enabled("id:submit-btn")).toBe(true);
});

test("the four pages switch, and the output format follows the page kind", async () => {
  const { app, fake } = await boot();
  expect(app.shows("id:single-pick")).toBe(true);

  await app.press("id:nav-batch");
  expect(onPage(app, "批量处理")).toBe(true);
  expect(onPage(app, "单张图片")).toBe(false);
  expect(app.shows("id:batch-pick")).toBe(true);
  expect(app.shows("id:single-pick")).toBe(false);
  expect(value(app, "format-input")).toBe("PNG（无损）");

  await app.press("id:nav-dir");
  expect(onPage(app, "目录批量")).toBe(true);
  expect(onPage(app, "视频处理")).toBe(false);
  expect(app.shows("id:dir-input")).toBe(true);
  expect(value(app, "format-input")).toBe("PNG（无损）");

  await app.press("id:nav-clip");
  expect(onPage(app, "视频处理")).toBe(true);
  expect(onPage(app, "目录批量")).toBe(false);
  expect(app.shows("id:video-pick")).toBe(true);
  // Switching to the video page selects MP4 automatically and swaps the list.
  expect(value(app, "format-input")).toBe("MP4（H.264 + 原音频）");
  expect(showsText(app, "H.264 编码，保留原音频")).toBe(true);
  expect(showsText(app, "PNG 无损，JPG 体积更小")).toBe(false);

  // The video format list holds exactly the video formats from AppInfo.
  await app.press("id:format-input");
  expect(showsText(app, "MOV（H.264 + 原音频）")).toBe(true);
  expect(showsText(app, "GIF")).toBe(true);
  expect(showsText(app, "JPG（更小）")).toBe(false);
  await app.press("text:GIF");
  expect(value(app, "format-input")).toBe("GIF");

  // Back to an image page: PNG again, and the image list.
  await app.press("id:nav-single");
  expect(onPage(app, "单张图片")).toBe(true);
  expect(onPage(app, "视频处理")).toBe(false);
  expect(value(app, "format-input")).toBe("PNG（无损）");
  expect(showsText(app, "PNG 无损，JPG 体积更小")).toBe(true);
  await app.press("id:format-input");
  expect(showsText(app, "JPG（更小）")).toBe(true);
  expect(showsText(app, "MP4（H.264 + 原音频）")).toBe(false);
  await app.press("text:JPG（更小）");
  expect(value(app, "format-input")).toBe("JPG（更小）");
  // Switching between image pages still resets to PNG.
  await app.press("id:nav-batch");
  expect(value(app, "format-input")).toBe("PNG（无损）");
  // And switching to video from an image page resets to MP4.
  await app.press("id:nav-clip");
  expect(value(app, "format-input")).toBe("MP4（H.264 + 原音频）");
  // No submit happened during any of this.
  expect(fake.callCount("submitSingle") + fake.callCount("submitFiles") + fake.callCount("submitDirectory") + fake.callCount("submitVideo")).toBe(0);
});

test("shared settings survive page switches; the model is picked from the combobox", async () => {
  const { app } = await boot();
  // Model: open the combobox and choose SPANV2 by its title.
  await app.press("id:model-input");
  await app.press("text:/SPANV2/");
  expect(value(app, "model-input")).toBe("SPANV2（高效细节增强）");

  // Dimension mode: width/height fields + crop switch appear, scale slider goes.
  await app.press("id:mode-dim");
  expect(app.shows("id:dim-width")).toBe(true);
  expect(app.shows("id:dim-height")).toBe(true);
  expect(app.shows("id:crop-switch")).toBe(true);
  expect(app.shows("id:scale-slider")).toBe(false);
  await app.clear("id:dim-width");
  await app.type("id:dim-width", "800");
  await app.clear("id:dim-height");
  await app.type("id:dim-height", "600");
  await app.press("id:crop-switch");
  expect(value(app, "dim-width")).toBe("800");
  expect(value(app, "dim-height")).toBe("600");

  // Second model: 「不使用」 is the first item; choosing a model shows the mix slider.
  expect(app.shows("id:mix-slider")).toBe(false);
  await app.press("id:second-model-input");
  // The open list starts with 「不使用」 and lists the other models by display name.
  expect(showsText(app, "不使用")).toBe(true);
  expect(showsText(app, "R-ESRGAN 4x+（通用图片）")).toBe(false);
  await app.press("text:R-ESRGAN 4x+");
  expect(app.shows("id:mix-slider")).toBe(true);
  expect(showsText(app, "0.50")).toBe(true);

  // Everything holds across the pages.
  await app.press("id:nav-batch");
  expect(value(app, "model-input")).toBe("SPANV2（高效细节增强）");
  expect(value(app, "dim-width")).toBe("800");
  expect(app.shows("id:crop-switch")).toBe(true);
  expect(app.shows("id:setting-second")).toBe(true);
  expect(value(app, "second-model-input")).toBe("R-ESRGAN 4x+");
  expect(app.shows("id:mix-slider")).toBe(true);
  expect(showsText(app, "0.50")).toBe(true);
  await app.press("id:nav-clip");
  expect(value(app, "model-input")).toBe("SPANV2（高效细节增强）");
  expect(value(app, "dim-height")).toBe("600");
  // Video only uses the primary model: the second-model and mix controls are
  // hidden (not cleared) and a hint explains why.
  expect(app.shows("id:setting-second")).toBe(false);
  expect(app.shows("id:second-model-input")).toBe(false);
  expect(app.shows("id:setting-mix")).toBe(false);
  expect(app.shows("id:mix-slider")).toBe(false);
  expect(showsText(app, "0.50")).toBe(false);
  expect(app.shows("id:setting-video-single-model")).toBe(true);
  expect(showsText(app, "视频仅使用第一模型")).toBe(true);
  expect(showsText(app, "视频放大不支持第二模型与混合比例；切回图片页可继续使用原有的混合设置。")).toBe(true);
  await app.press("id:nav-single");
  // Returning to an image page restores the shared second model and mix ratio.
  expect(app.shows("id:setting-video-single-model")).toBe(false);
  expect(app.shows("id:setting-second")).toBe(true);
  expect(value(app, "second-model-input")).toBe("R-ESRGAN 4x+");
  expect(app.shows("id:mix-slider")).toBe(true);
  expect(showsText(app, "0.50")).toBe(true);
  // Going back to scale mode shows the slider with its retained 4.0x value.
  await app.press("id:mode-scale");
  expect(app.shows("id:scale-slider")).toBe(true);
  expect(showsText(app, "4.0x")).toBe(true);
  expect(app.shows("id:crop-switch")).toBe(false);
});

test("selecting a second model can be undone with 「不使用」", async () => {
  const { app } = await boot();
  await app.press("id:second-model-input");
  await app.press("text:SPANV2");
  expect(value(app, "second-model-input")).toBe("SPANV2");
  expect(app.shows("id:mix-slider")).toBe(true);
  await app.press("id:second-model-input");
  await app.press("text:不使用");
  expect(value(app, "second-model-input")).toBe("");
  expect(app.shows("id:mix-slider")).toBe(false);
});

test("validation warnings: nothing selected on each page shows a closable InfoBar", async () => {
  const { app, fake } = await boot();

  await app.press("id:submit-btn");
  expect(app.shows("id:infobar")).toBe(true);
  expect(showsText(app, "请先选择图片")).toBe(true);
  expect(fake.callCount("submitSingle")).toBe(0);
  expect(app.enabled("id:submit-btn")).toBe(true);

  // The InfoBar closes with its ✕.
  await app.press("id:infobar-close");
  expect(app.shows("id:infobar")).toBe(false);

  await app.press("id:nav-batch");
  await app.press("id:submit-btn");
  expect(showsText(app, "请先选择图片")).toBe(true);
  expect(fake.callCount("submitFiles")).toBe(0);

  await app.press("id:nav-dir");
  await app.press("id:submit-btn");
  expect(showsText(app, "请输入输入目录")).toBe(true);
  expect(fake.callCount("submitDirectory")).toBe(0);

  await app.press("id:nav-clip");
  await app.press("id:submit-btn");
  expect(showsText(app, "请先选择视频")).toBe(true);
  expect(fake.callCount("submitVideo")).toBe(0);
});

test("single image: pick, submit, progress, success with result cards", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  expect(fake.callCount("pickImages")).toBe(1);
  expect(fake.lastCall("pickImages")).toEqual([false]);
  expect(showsText(app, "cat.png")).toBe(true);
  expect(showsText(app, "点击更换图片")).toBe(true);
  // An NSH Image view is mounted inside the pick card for the preview.
  const tree = JSON.stringify(app.layoutTree());
  expect(tree.indexOf('"image"') >= 0).toBe(true);

  const id = "a1b2c3d4";
  fake.opts.taskQueue = [
    snapshot(id, { status: "running", stage: "upscaling", progress: 35 }),
    snapshot(id, { status: "succeeded", stage: "done", progress: 100, results: [result("cat_4x.png")] }),
  ];
  await app.press("id:submit-btn");

  // Submit called once with the selected path and the default params.
  expect(fake.callCount("submitSingle")).toBe(1);
  const args = fake.calls.submitSingle[0];
  expect(args[0]).toBe(pic("cat.png"));
  expect(args[1]).toEqual({
    model: "realesrgan-x4plus-anime",
    secondModel: null,
    mixRatio: 0.5,
    outputFormat: "png",
    scale: 4,
    width: null,
    height: null,
    crop: false,
  });

  // Immediately queued: progress shows 排队中, submit is disabled, no poll yet.
  expect(app.shows("id:progress-wrap")).toBe(true);
  expect(showsText(app, "排队中")).toBe(true);
  expect(showsText(app, "0%")).toBe(true);
  expect(showsText(app, "任务进行中…")).toBe(true);
  expect(app.enabled("id:submit-btn")).toBe(false);
  expect(fake.callCount("task")).toBe(0);
  expect(app.shows("id:result-card-0")).toBe(false);

  // One 500 ms tick → first task snapshot.
  await app.clock!.runFor(500);
  expect(fake.callCount("task")).toBe(1);
  expect(fake.lastCall("task")).toEqual([id]);
  expect(showsText(app, "模型放大中")).toBe(true);
  expect(showsText(app, "35%")).toBe(true);
  expect(app.enabled("id:submit-btn")).toBe(false);

  // Second tick → success, results and the submit button enabled again.
  await app.clock!.runFor(500);
  expect(fake.callCount("task")).toBe(2);
  expect(showsText(app, "完成")).toBe(true);
  expect(showsText(app, "100%")).toBe(true);
  expect(showsText(app, "已就绪")).toBe(false);
  expect(showsText(app, "就绪")).toBe(false);
  expect(app.shows("id:result-card-0")).toBe(true);
  expect(showsText(app, "cat_4x.png")).toBe(true);
  expect(showsText(app, result("cat_4x.png").path)).toBe(true);
  expect(app.shows("id:result-path-0")).toBe(true);
  expect(app.shows("id:result-open-0")).toBe(true);
  expect(app.shows("id:result-folder-0")).toBe(true);
  expect(app.shows("id:result-save-0")).toBe(true);
  expect(showsText(app, "任务进行中…")).toBe(false);
  expect(showsText(app, "完成")).toBe(true);
  expect(app.enabled("id:submit-btn")).toBe(true);

  // Polling stopped: no more task calls after success.
  await app.clock!.runFor(2000);
  expect(fake.callCount("task")).toBe(2);
});

test("every Stage maps to its Chinese label (and stage counts are shown)", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  const id = "stage001";
  const stages: [string, string][] = [
    ["preparing", "准备中"],
    ["upscaling", "模型放大中"],
    ["resizing", "缩放中"],
    ["blending", "混合中"],
    ["extractingFrames", "抽帧中"],
    ["upscalingFrames", "逐帧放大中"],
    ["resizingFrames", "缩放帧中"],
    ["merging", "合成中"],
    ["upscalingVideo", "视频放大中"],
    ["finalizing", "收尾中"],
  ];
  fake.opts.taskQueue = stages.map(([stage], i) =>
    snapshot(id, {
      status: "running",
      stage: stage as never,
      progress: (i + 1) * 9,
      stageDone: stage === "upscalingFrames" ? 3 : null,
      stageTotal: stage === "upscalingFrames" ? 10 : null,
    }),
  );
  fake.opts.taskQueue.push(
    snapshot(id, { status: "succeeded", stage: "done", progress: 100, results: [result("cat_4x.png")] }),
  );

  await app.press("id:submit-btn");
  expect(showsText(app, "排队中")).toBe(true);
  for (const [stage, label] of stages) {
    await app.clock!.runFor(500);
    expect(showsText(app, label)).toBe(true);
    if (stage === "upscalingFrames") {
      expect(showsText(app, "3/10")).toBe(true);
    }
  }
  await app.clock!.runFor(500);
  // success snapshot: stage done → 完成
  expect(showsText(app, "完成")).toBe(true);
  expect(showsText(app, "逐帧放大中")).toBe(false);
  expect(fake.callCount("task")).toBe(stages.length + 1);
});

test("a running task disables submit; extra presses cannot start a second task", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  fake.opts.taskQueue = [
    snapshot("a1b2c3d4", { status: "running", stage: "upscaling", progress: 30 }),
    snapshot("a1b2c3d4", { status: "succeeded", stage: "done", progress: 100, results: [result("cat_4x.png")] }),
  ];

  await app.press("id:submit-btn");
  expect(fake.callCount("submitSingle")).toBe(1);
  expect(app.enabled("id:submit-btn")).toBe(false);
  expect(showsText(app, "任务进行中…")).toBe(true);
  expect(showsText(app, "排队中")).toBe(true);

  // A second press while the task runs is refused by the disabled button (and
  // the startTask guard): the backend is not called again.
  let rejected = false;
  try {
    await app.press("id:submit-btn");
  } catch {
    rejected = true;
  }
  expect(rejected).toBe(true);
  expect(fake.callCount("submitSingle")).toBe(1);
  expect(app.shows("id:progress-wrap")).toBe(true);

  await app.clock!.runFor(500);
  expect(fake.callCount("task")).toBe(1);
  expect(fake.lastCall("task")).toEqual(["a1b2c3d4"]);
  expect(fake.callCount("submitSingle")).toBe(1);
  expect(showsText(app, "模型放大中")).toBe(true);

  await app.clock!.runFor(500);
  expect(showsText(app, "完成")).toBe(true);
  expect(app.enabled("id:submit-btn")).toBe(true);
  expect(fake.callCount("submitSingle")).toBe(1);

  // With the task finished, a new press starts a second task.
  fake.opts.taskQueue = [
    snapshot("a1b2c3d4", { status: "succeeded", stage: "done", progress: 100, results: [result("cat_4x_again.png")] }),
  ];
  await app.press("id:submit-btn");
  expect(fake.callCount("submitSingle")).toBe(2);
  expect(fake.callCount("task")).toBe(2);
});

test("polls about every 500 ms, one request after another, and stops on success", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  fake.opts.taskQueue = [
    snapshot("slow0001", { status: "running", stage: "upscalingFrames", progress: 20, stageDone: 1, stageTotal: 4 }),
    snapshot("slow0001", { status: "running", stage: "upscalingFrames", progress: 45, stageDone: 2, stageTotal: 4 }),
    snapshot("slow0001", { status: "succeeded", stage: "done", progress: 100, results: [result("cat_4x.png")] }),
  ];
  await app.press("id:submit-btn");
  // Nothing is polled until the 500 ms timer is due.
  await app.clock!.runFor(499);
  expect(fake.callCount("task")).toBe(0);
  await app.clock!.runFor(1);
  expect(fake.callCount("task")).toBe(1);
  expect(showsText(app, "20%")).toBe(true);
  expect(showsText(app, "1/4")).toBe(true);
  // The next request is scheduled only after the first one answered: 499 ms
  // later there is still exactly one call, so polls never overlap.
  await app.clock!.runFor(499);
  expect(fake.callCount("task")).toBe(1);
  await app.clock!.runFor(1);
  expect(fake.callCount("task")).toBe(2);
  expect(showsText(app, "45%")).toBe(true);
  expect(showsText(app, "2/4")).toBe(true);
  await app.clock!.runFor(500);
  expect(fake.callCount("task")).toBe(3);
  expect(showsText(app, "完成")).toBe(true);
  expect(app.shows("id:result-card-0")).toBe(true);
  // Once succeeded, no further polling.
  await app.clock!.runFor(3000);
  expect(fake.callCount("task")).toBe(3);
});

test("a failed task shows the error InfoBar and re-enables submit", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  fake.opts.taskQueue = [
    snapshot("fail0001", { status: "running", stage: "upscaling", progress: 30 }),
    snapshot("fail0001", { status: "failed", stage: "upscaling", progress: 30, error: "模型加载失败：找不到 spanv2.param" }),
  ];
  await app.press("id:submit-btn");
  await app.clock!.runFor(500);
  expect(showsText(app, "模型放大中")).toBe(true);
  expect(app.shows("id:infobar")).toBe(false);

  await app.clock!.runFor(500);
  expect(showsText(app, "出错了")).toBe(true);
  expect(showsText(app, "模型加载失败：找不到 spanv2.param")).toBe(true);
  expect(showsText(app, "失败")).toBe(true);
  expect(app.shows("id:result-card-0")).toBe(false);
  expect(app.enabled("id:submit-btn")).toBe(true);

  // Polling stopped; the InfoBar can be dismissed.
  await app.clock!.runFor(2000);
  expect(fake.callCount("task")).toBe(2);
  await app.press("id:infobar-close");
  expect(app.shows("id:infobar")).toBe(false);
});

test("a submission the backend rejects shows its message directly and keeps submit enabled", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  fake.override("Re4x.submitSingle", () => {
    throw "输入文件不存在：C:" + BS + "pics" + BS + "cat.png";
  });
  await app.press("id:submit-btn");
  expect(showsText(app, "输入文件不存在：C:" + BS + "pics" + BS + "cat.png")).toBe(true);
  expect(showsText(app, "出错了")).toBe(true);
  expect(app.enabled("id:submit-btn")).toBe(true);
  expect(app.shows("id:progress-wrap")).toBe(false);
  expect(fake.callCount("task")).toBe(0);
});

test("success without any result files shows an error instead of an empty gallery", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  fake.opts.taskQueue = [
    snapshot("empty001", { status: "succeeded", stage: "done", progress: 100, results: [] }),
  ];
  await app.press("id:submit-btn");
  await app.clock!.runFor(500);
  expect(showsText(app, "没有生成结果（请查看上方错误信息）")).toBe(true);
  expect(app.shows("id:infobar")).toBe(true);
  expect(app.shows("id:result-card-0")).toBe(false);
  expect(app.enabled("id:submit-btn")).toBe(true);
});

test("dimension mode validates and sends width/height/crop; second model + mix ratio are sent", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  await app.press("id:mode-dim");

  // Invalid dimensions never reach the backend.
  await app.clear("id:dim-width");
  await app.press("id:submit-btn");
  expect(showsText(app, "请输入有效的目标尺寸（宽、高均为正整数）。")).toBe(true);
  expect(fake.callCount("submitSingle")).toBe(0);
  await app.type("id:dim-width", "800");
  await app.clear("id:dim-height");
  await app.type("id:dim-height", "0");
  await app.press("id:submit-btn");
  expect(fake.callCount("submitSingle")).toBe(0);
  await app.clear("id:dim-height");
  await app.type("id:dim-height", "600");

  // Crop on, second model chosen through its combobox.
  await app.press("id:crop-switch");
  await app.press("id:second-model-input");
  await app.press("text:R-ESRGAN 4x+");
  expect(app.shows("id:mix-slider")).toBe(true);

  fake.opts.taskQueue = [snapshot("dim00001", { status: "succeeded", stage: "done", progress: 100, results: [result("cat_800x600.png")] })];
  await app.press("id:submit-btn");
  expect(fake.callCount("submitSingle")).toBe(1);
  const params = fake.calls.submitSingle[0][1];
  expect(params).toEqual({
    model: "realesrgan-x4plus-anime",
    secondModel: "realesrgan-x4plus",
    mixRatio: 0.5,
    outputFormat: "png",
    scale: null,
    width: 800,
    height: 600,
    crop: true,
  });
  await app.clock!.runFor(500);
  expect(app.shows("id:result-card-0")).toBe(true);
});

test("batch: picker dedupes, rows can be removed, submit sends the remaining files", async () => {
  const { app, fake } = await boot();
  await app.press("id:nav-batch");
  fake.opts.pickImagesQueue = [[pic("a.png"), pic("b.png"), pic("a.png")]];
  await app.press("id:batch-pick");
  expect(fake.lastCall("pickImages")).toEqual([true]);
  expect(showsText(app, "已选择 2 张图片")).toBe(true);
  expect(app.shows("id:batch-row-0")).toBe(true);
  expect(app.shows("id:batch-row-1")).toBe(true);
  expect(showsText(app, pic("a.png"))).toBe(true);
  expect(showsText(app, pic("b.png"))).toBe(true);

  // Remove the first file.
  await app.press("id:batch-remove-0");
  expect(showsText(app, "已选择 1 张图片")).toBe(true);
  expect(app.shows("id:batch-row-1")).toBe(false);
  expect(showsText(app, pic("a.png"))).toBe(false);
  expect(showsText(app, pic("b.png"))).toBe(true);

  fake.opts.taskQueue = [snapshot("batch001", { status: "succeeded", stage: "done", progress: 100, results: [result("b_4x.png"), result("c_4x.png")] })];
  await app.press("id:submit-btn");
  expect(fake.callCount("submitFiles")).toBe(1);
  expect(fake.calls.submitFiles[0][0]).toEqual([pic("b.png")]);
  expect(fake.calls.submitFiles[0][1].outputFormat).toBe("png");
  await app.clock!.runFor(500);
  expect(app.shows("id:result-card-0")).toBe(true);
  expect(app.shows("id:result-card-1")).toBe(true);
  expect(showsText(app, "b_4x.png")).toBe(true);
  expect(showsText(app, "c_4x.png")).toBe(true);
});

test("directory mode: text fields, browse buttons, submit with and without output dir", async () => {
  const { app, fake } = await boot();
  await app.press("id:nav-dir");
  fake.opts.pickDirectoryQueue = [pic("in"), pic("out")];
  await app.press("id:dir-browse-input");
  await app.press("id:dir-browse-output");
  expect(fake.callCount("pickDirectory")).toBe(2);
  expect(value(app, "dir-input")).toBe(pic("in"));
  expect(value(app, "dir-output")).toBe(pic("out"));

  // Typing replaces the browsed path.
  await app.clear("id:dir-input");
  await app.type("id:dir-input", pic("typed-in"));
  expect(value(app, "dir-input")).toBe(pic("typed-in"));
  expect(fake.callCount("submitDirectory")).toBe(0);

  fake.opts.taskQueue = [snapshot("dir00001", { status: "succeeded", stage: "done", progress: 100, results: [result("out_a.png")] })];
  await app.press("id:submit-btn");
  expect(fake.callCount("submitDirectory")).toBe(1);
  expect(fake.calls.submitDirectory[0][0]).toBe(pic("typed-in"));
  expect(fake.calls.submitDirectory[0][1]).toBe(pic("out"));
  expect(fake.calls.submitDirectory[0][2].outputFormat).toBe("png");
  await app.clock!.runFor(500);
  expect(app.shows("id:result-card-0")).toBe(true);

  // With the output field cleared the backend gets null (default location).
  await app.clear("id:dir-output");
  fake.opts.taskQueue = [snapshot("dir00002", { status: "succeeded", stage: "done", progress: 100, results: [result("out_b.png")] })];
  await app.press("id:submit-btn");
  expect(fake.callCount("submitDirectory")).toBe(2);
  expect(fake.calls.submitDirectory[1][1]).toBeNull();
  await app.clock!.runFor(500);
  expect(showsText(app, "out_b.png")).toBe(true);
});

test("video uses its own slot (never the single-image slot) and submits MP4", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  expect(showsText(app, "cat.png")).toBe(true);

  await app.press("id:nav-clip");
  // The video slot is still empty even though a single image was chosen.
  expect(showsText(app, "点击选择，或将视频拖拽到此处…")).toBe(true);
  expect(showsText(app, "cat.png")).toBe(false);
  expect(app.shows("id:video-name")).toBe(false);

  fake.opts.pickVideoQueue = [vid("clip.mp4")];
  await app.press("id:video-pick");
  expect(fake.callCount("pickVideo")).toBe(1);
  expect(showsText(app, "clip.mp4")).toBe(true);
  expect(app.shows("id:video-name")).toBe(true);

  // Submitting the video does not touch the single-image slot.
  fake.opts.taskQueue = [snapshot("vid00001", { status: "succeeded", stage: "done", progress: 100, results: [result("output.mp4", "C:" + BS + "TMP" + BS + "results" + BS + "vid00001" + BS + "output.mp4")] })];
  await app.press("id:submit-btn");
  expect(fake.callCount("submitVideo")).toBe(1);
  expect(fake.calls.submitVideo[0][0]).toBe(vid("clip.mp4"));
  // A video request is single-model: it never carries the image blend settings.
  expect(fake.calls.submitVideo[0][1]).toEqual({
    model: "realesrgan-x4plus-anime",
    secondModel: null,
    mixRatio: 0,
    outputFormat: "mp4",
    scale: 4,
    width: null,
    height: null,
    crop: false,
  });
  await app.clock!.runFor(500);
  expect(app.shows("id:result-card-0")).toBe(true);

  // The single page still has its own image, and the video page cleared no slot.
  await app.press("id:nav-single");
  expect(showsText(app, "cat.png")).toBe(true);
  expect(showsText(app, "clip.mp4")).toBe(false);
  await app.press("id:nav-clip");
  expect(showsText(app, "clip.mp4")).toBe(true);
  await app.press("id:nav-single");
  fake.opts.taskQueue = [snapshot("single02", { status: "succeeded", stage: "done", progress: 100, results: [result("cat_4x.png")] })];
  await app.press("id:submit-btn");
  expect(fake.callCount("submitSingle")).toBe(1);
  expect(fake.calls.submitSingle[0][0]).toBe(pic("cat.png"));
  await app.clock!.runFor(500);
});

test("video never sends the image page's second model or blend ratio, and returning restores both", async () => {
  const { app, fake } = await boot();
  // On an image page: choose a second model; the shared mix ratio is its 0.50 default.
  await app.press("id:second-model-input");
  await app.press("text:R-ESRGAN 4x+");
  expect(value(app, "second-model-input")).toBe("R-ESRGAN 4x+");
  expect(app.shows("id:mix-slider")).toBe(true);
  expect(showsText(app, "0.50")).toBe(true);

  // Video page: both blend controls disappear behind the single-model hint.
  await app.press("id:nav-clip");
  expect(app.shows("id:setting-second")).toBe(false);
  expect(app.shows("id:second-model-input")).toBe(false);
  expect(app.shows("id:setting-mix")).toBe(false);
  expect(app.shows("id:mix-slider")).toBe(false);
  expect(showsText(app, "0.50")).toBe(false);
  expect(app.shows("id:setting-video-single-model")).toBe(true);
  expect(showsText(app, "视频仅使用第一模型")).toBe(true);

  // Submit a video while the image page still holds R-ESRGAN 4x+ (and mix 0.50):
  // the request must be pure model 1, with no second model or blend ratio.
  fake.opts.pickVideoQueue = [vid("clip.mp4")];
  await app.press("id:video-pick");
  fake.opts.taskQueue = [
    snapshot("vid00002", { status: "succeeded", stage: "done", progress: 100, results: [result("output.mp4", "C:" + BS + "TMP" + BS + "results" + BS + "vid00002" + BS + "output.mp4")] }),
  ];
  await app.press("id:submit-btn");
  const videoParams = fake.calls.submitVideo[0][1];
  expect(videoParams.model).toBe("realesrgan-x4plus-anime");
  expect(videoParams.secondModel).toBeNull();
  expect(videoParams.mixRatio).toBe(0);
  expect(videoParams.outputFormat).toBe("mp4");
  await app.clock!.runFor(500);
  expect(app.shows("id:result-card-0")).toBe(true);

  // Back on an image page the shared second model and 0.50 mix ratio are intact,
  // and an image submission still sends them so image blending is unchanged.
  await app.press("id:nav-single");
  expect(app.shows("id:setting-video-single-model")).toBe(false);
  expect(app.shows("id:setting-second")).toBe(true);
  expect(app.shows("id:setting-mix")).toBe(true);
  expect(value(app, "second-model-input")).toBe("R-ESRGAN 4x+");
  expect(app.shows("id:mix-slider")).toBe(true);
  expect(showsText(app, "0.50")).toBe(true);
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  fake.opts.taskQueue = [snapshot("single03", { status: "succeeded", stage: "done", progress: 100, results: [result("cat_4x.png")] })];
  await app.press("id:submit-btn");
  const imageParams = fake.calls.submitSingle[0][1];
  expect(imageParams.model).toBe("realesrgan-x4plus-anime");
  expect(imageParams.secondModel).toBe("realesrgan-x4plus");
  expect(imageParams.mixRatio).toBe(0.5);
  expect(imageParams.outputFormat).toBe("png");
  await app.clock!.runFor(500);
});

test("result actions: 打开, 所在文件夹, 另存为… (save, cancel, errors)", async () => {
  const { app, fake } = await boot();
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  const outPath = "C:" + BS + "TMP" + BS + "single" + BS + "out_cat.png";
  fake.opts.taskQueue = [snapshot("act00001", { status: "succeeded", stage: "done", progress: 100, results: [result("out_cat.png", outPath)] })];
  await app.press("id:submit-btn");
  await app.clock!.runFor(500);
  expect(showsText(app, "out_cat.png")).toBe(true);
  expect(showsText(app, outPath)).toBe(true);
  expect(app.shows("id:result-path-0")).toBe(true);

  // 打开 → Re4x.openResult(path)
  await app.press("id:result-open-0");
  expect(fake.lastCall("openResult")).toEqual([outPath]);

  // 所在文件夹 → Re4x.revealResult(path)
  await app.press("id:result-folder-0");
  expect(fake.lastCall("revealResult")).toEqual([outPath]);

  // 另存为… → pickSavePath(filename) then saveResult(source, destination)
  fake.opts.pickSaveQueue = ["D:" + BS + "Saved" + BS + "renamed.png"];
  await app.press("id:result-save-0");
  expect(fake.lastCall("pickSavePath")).toEqual(["out_cat.png"]);
  expect(fake.lastCall("saveResult")).toEqual([outPath, "D:" + BS + "Saved" + BS + "renamed.png"]);
  expect(showsText(app, "已保存")).toBe(true);
  expect(showsText(app, "已保存到 D:" + BS + "Saved" + BS + "renamed.png")).toBe(true);

  // Cancelling the save dialog changes nothing and clears the previous message.
  fake.opts.pickSaveQueue = [null];
  await app.press("id:result-save-0");
  expect(fake.callCount("pickSavePath")).toBe(2);
  expect(fake.callCount("saveResult")).toBe(1);
  expect(app.shows("id:infobar")).toBe(false);

  // Save error → error InfoBar with the backend's message.
  fake.override("Re4x.saveResult", () => {
    throw "目标文件夹不存在：D:" + BS + "Missing";
  });
  fake.opts.pickSaveQueue = ["D:" + BS + "Missing" + BS + "x.png"];
  await app.press("id:result-save-0");
  expect(showsText(app, "目标文件夹不存在：D:" + BS + "Missing")).toBe(true);
  expect(showsText(app, "保存失败")).toBe(true);

  // Open error → error InfoBar titled 打开失败.
  fake.override("Re4x.openResult", () => {
    throw "无法打开文件：没有关联的应用";
  });
  await app.press("id:result-open-0");
  expect(showsText(app, "无法打开文件：没有关联的应用")).toBe(true);
  expect(showsText(app, "打开失败")).toBe(true);

  // Reveal error → error InfoBar.
  fake.override("Re4x.revealResult", () => {
    throw "资源管理器不可用";
  });
  await app.press("id:result-folder-0");
  expect(showsText(app, "资源管理器不可用")).toBe(true);
  expect(showsText(app, "无法打开所在文件夹")).toBe(true);
});

test("a missing model blocks submission with a warning", async () => {
  const { app, fake } = await boot({ models: [], defaultModel: null });
  // startupCheck in this fake still says ok; the UI adds its own warning.
  expect(showsText(app, "未找到可用模型，请检查 tools/models/ 目录。")).toBe(true);
  fake.opts.pickImagesQueue = [[pic("cat.png")]];
  await app.press("id:single-pick");
  await app.press("id:submit-btn");
  expect(showsText(app, "未找到可用模型，请检查 tools/models/ 目录是否已放置模型文件。")).toBe(true);
  expect(fake.callCount("submitSingle")).toBe(0);
});

test("startup issues are shown as an error InfoBar and warnings as a warning", async () => {
  const bad = await boot({
    startup: { ok: false, issues: ["未找到可用的 realesrgan 滤镜（请检查 ffmpeg 是否启用该滤镜）", "未找到任何模型文件"], warnings: ["存在未配对的模型文件"] },
  });
  expect(bad.app.shows("id:infobar")).toBe(true);
  expect(showsText(bad.app, "启动检查未通过")).toBe(true);
  expect(containsText(bad.app, "未找到可用的 realesrgan 滤镜（请检查 ffmpeg 是否启用该滤镜）")).toBe(true);
  expect(containsText(bad.app, "未找到任何模型文件")).toBe(true);
  expect(containsText(bad.app, "存在未配对的模型文件")).toBe(true);
  // The app is still usable (no crash): the shell rendered.
  expect(bad.app.shows("id:submit-btn")).toBe(true);

  const warned = await boot({
    startup: { ok: true, issues: [], warnings: ["存在未配对的模型文件（只有 .param 或只有 .bin）"] },
  });
  expect(warned.app.shows("id:infobar")).toBe(true);
  expect(showsText(warned.app, "启动检查")).toBe(true);
  expect(showsText(warned.app, "存在未配对的模型文件（只有 .param 或只有 .bin）")).toBe(true);
});

test("layout: the window opens at 1120×780, the nav is 236 wide and the content fills the rest", async () => {
  const { app } = await boot();
  const state = app.window("main").state();
  expect(state).not.toBeNull();
  expect(state!.bounds.size).toEqual({ width: 1120, height: 780 });
  expect(state!.visible).toBe(true);

  const nav = app.layout("id:nav-panel");
  expect(nav).not.toBeNull();
  expect(nav!.x).toBe(0);
  expect(nav!.width).toBe(236);
  expect(nav!.height).toBe(780);
  const scroll = app.layout("id:content-scroll");
  expect(scroll).not.toBeNull();
  expect(scroll!.x).toBe(236);
  expect(scroll!.width).toBe(884);
  expect(scroll!.height).toBe(780);

  // The primary action sits inside the window and is not clipped at 1120×780.
  const submit = app.layout("id:submit-btn");
  expect(submit!.hidden).toBe(false);
  expect(submit!.width).toBeGreaterThan(40);

  // At the minimum size the content column still fits beside the nav.
  await app.setViewport(960, 640);
  expect(app.layout("id:nav-panel")!.height).toBe(640);
  expect(app.layout("id:content-scroll")!.width).toBe(724);
  expect(app.shows("id:submit-btn")).toBe(true);
});
