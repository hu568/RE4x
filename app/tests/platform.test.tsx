// Linux / POSIX cross-platform UI checks (headless): drag & drop file-URI
// parsing on the GTK/AppKit path shapes, AppInfo log path, result actions, and
// closing the window after shutdown. All native calls are fakes (tests/fake.ts);
// the headless platform is `linux`, so `platform.os` and NSH behave as on Linux.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { fileUriToPath } from "../src/format";
import { APP_INFO_LINUX, makeFakes, openOptions, snapshot, type Fakes } from "./fake";

const IMG_HINT = "jpg/jpeg/png/webp/bmp/tiff";
const VID_HINT = "mp4/webm/avi/mov/mkv";

function has(app: App, text: string): boolean {
  return app.texts().indexOf(text) >= 0;
}

async function bootLinux(overrides?: Parameters<typeof makeFakes>[0]): Promise<{ app: App; fake: Fakes }> {
  const fake = makeFakes({
    ...(overrides ?? {}),
    info: { ...APP_INFO_LINUX, ...(overrides?.info ?? {}) },
  });
  const app = await open("../App.tsx", openOptions(fake, { platform: "linux" }));
  return { app, fake };
}

test("fileUriToPath parses POSIX file URIs and bare paths on POSIX, and keeps Windows parsing", () => {
  // Linux/macOS: a file dropped from a file manager is file:///home/...; spaces
  // and non-ASCII characters arrive percent-encoded and must decode to `/` paths.
  expect(fileUriToPath("file:///home/me/pictures/my%20cat.png", "posix")).toBe("/home/me/pictures/my cat.png");
  expect(fileUriToPath("file:///home/me/pictures/%E5%9B%BE%E7%89%87.png", "posix")).toBe("/home/me/pictures/图片.png");
  expect(fileUriToPath("file://localhost/home/me/pictures/other.jpg", "posix")).toBe("/home/me/pictures/other.jpg");
  expect(fileUriToPath("file:///home/me/pictures/a.png?download=1#view", "posix")).toBe("/home/me/pictures/a.png");
  expect(fileUriToPath("/home/me/pictures/plain path.png", "posix")).toBe("/home/me/pictures/plain path.png");
  // A Windows drive path stays distinct from a POSIX `/C:/...` path (and is not local on POSIX).
  expect(fileUriToPath("file:///C:/pics/a.png", "posix")).toBe("/C:/pics/a.png");
  expect(fileUriToPath("C:\\pics\\a.png", "posix")).toBeNull();
  expect(fileUriToPath("C:/pics/a.png", "posix")).toBeNull();
  // A file on another host is not a local POSIX path; web links and empty input are not files.
  expect(fileUriToPath("file://fileserver/share/cat.png", "posix")).toBeNull();
  expect(fileUriToPath("https://example.com/cat.png", "posix")).toBeNull();
  expect(fileUriToPath("", "posix")).toBeNull();
  // Malformed percent escapes keep the raw text instead of throwing.
  expect(fileUriToPath("file:///home/me/a%ZZ.png", "posix")).toBe("/home/me/a%ZZ.png");

  // Windows unchanged: upper-cased drive letter, backslashes, UNC host, localhost.
  expect(fileUriToPath("file:///C:/pics/my%20cat.png", "windows")).toBe("C:\\pics\\my cat.png");
  expect(fileUriToPath("file:///c:/pics/a.png", "windows")).toBe("C:\\pics\\a.png");
  expect(fileUriToPath("file://localhost/C:/pics/other.jpg", "windows")).toBe("C:\\pics\\other.jpg");
  expect(fileUriToPath("file://server/share/a.png", "windows")).toBe("\\\\server\\share\\a.png");
  expect(fileUriToPath("C:/pics/a.png", "windows")).toBe("C:\\pics\\a.png");
  expect(fileUriToPath("\\\\server\\share\\a.png", "windows")).toBe("\\\\server\\share\\a.png");
  expect(fileUriToPath("https://example.com/a.png", "windows")).toBeNull();
});

test("linux platform: POSIX drops reach previews, batch, video and the backend unchanged", async () => {
  const { app, fake } = await bootLinux();
  // Single: percent-encoded space / non-ASCII names decode to POSIX paths.
  await app.dropFiles("id:single-pick", ["file:///home/me/pictures/my%20cat.png"]);
  expect(has(app, "my cat.png")).toBe(true);
  await app.dropFiles("id:single-pick", ["file:///home/me/pictures/%E5%9B%BE%E7%89%87.png"]);
  expect(has(app, "图片.png")).toBe(true);
  expect(has(app, "my cat.png")).toBe(false);
  await app.dropFiles("id:single-pick", ["file://localhost/home/me/pictures/other.jpg"]);
  expect(has(app, "other.jpg")).toBe(true);
  // GIF is still not an image input, and a remote host is not a local file here.
  await app.dropFiles("id:single-pick", ["file:///home/me/pictures/anim.gif"]);
  expect(has(app, "请拖入图片文件（" + IMG_HINT + "）")).toBe(true);
  await app.dropFiles("id:single-pick", ["file://fileserver/share/cat.png"]);
  expect(has(app, "请拖入图片文件（" + IMG_HINT + "）")).toBe(true);
  expect(has(app, "other.jpg")).toBe(true);
  // A good drop clears the warning; submit sends the decoded POSIX path.
  await app.dropFiles("id:single-pick", ["file:///home/me/pictures/my%20cat.png"]);
  expect(app.shows("id:infobar")).toBe(false);
  const singleOut = "/home/me/.local/share/re4x/TMP/single/out_cat.png";
  fake.opts.taskQueue = [
    snapshot("lin00001", { status: "succeeded", stage: "done", progress: 100, results: [{ filename: "out_cat.png", path: singleOut }] }),
  ];
  await app.press("id:submit-btn");
  expect(fake.lastCall("submitSingle")![0]).toBe("/home/me/pictures/my cat.png");
  await app.clock!.runFor(500);
  expect(has(app, singleOut)).toBe(true);

  // Batch: two unique POSIX images count; .txt, GIF and the duplicate do not.
  await app.press("id:nav-batch");
  await app.dropFiles("id:batch-pick", [
    "file:///home/me/pictures/a.png",
    "file:///home/me/pictures/b%20two.webp",
    "file:///home/me/docs/notes.txt",
    "file:///home/me/pictures/anim.gif",
    "file:///home/me/pictures/a.png",
  ]);
  expect(has(app, "已选择 2 张图片")).toBe(true);
  expect(has(app, "已添加 2 张图片")).toBe(true);
  fake.opts.taskQueue = [
    snapshot("lin00002", { status: "succeeded", stage: "done", progress: 100, results: [{ filename: "a_4x.png", path: "/home/me/.local/share/re4x/TMP/results/lin00002/a_4x.png" }] }),
  ];
  await app.press("id:submit-btn");
  expect(fake.calls.submitFiles[0][0]).toEqual(["/home/me/pictures/a.png", "/home/me/pictures/b two.webp"]);
  await app.clock!.runFor(500);

  // Video: a percent-encoded POSIX filename decodes and stays in its own slot.
  await app.press("id:nav-clip");
  await app.dropFiles("id:video-pick", ["file:///home/me/videos/clip%20one.mp4"]);
  expect(has(app, "clip one.mp4")).toBe(true);
  expect(has(app, "a.png")).toBe(false);
  await app.dropFiles("id:video-pick", ["file:///home/me/pictures/cat.png"]);
  expect(has(app, "请拖入视频文件（" + VID_HINT + "）")).toBe(true);
  fake.opts.taskQueue = [
    snapshot("lin00003", { status: "succeeded", stage: "done", progress: 100, results: [{ filename: "output.mp4", path: "/home/me/.local/share/re4x/TMP/results/lin00003/output.mp4" }] }),
  ];
  await app.press("id:submit-btn");
  expect(fake.lastCall("submitVideo")![0]).toBe("/home/me/videos/clip one.mp4");
  expect(fake.calls.submitVideo[0][1].outputFormat).toBe("mp4");
  // Video is single-model on Linux too: no second model, and mixRatio 0 (pure model 1).
  expect(fake.calls.submitVideo[0][1].secondModel).toBeNull();
  expect(fake.calls.submitVideo[0][1].mixRatio).toBe(0);
  await app.clock!.runFor(500);

  // Directory: POSIX paths from the browse buttons fill the fields and reach submitDirectory.
  await app.press("id:nav-dir");
  fake.opts.pickDirectoryQueue = ["/home/me/pictures/in", "/home/me/pictures/out"];
  await app.press("id:dir-browse-input");
  await app.press("id:dir-browse-output");
  expect(app.value("id:dir-input")).toBe("/home/me/pictures/in");
  expect(app.value("id:dir-output")).toBe("/home/me/pictures/out");
  fake.opts.taskQueue = [
    snapshot("lin00005", { status: "succeeded", stage: "done", progress: 100, results: [{ filename: "a_4x.png", path: "/home/me/pictures/out/a_4x.png" }] }),
  ];
  await app.press("id:submit-btn");
  expect(fake.calls.submitDirectory[0][0]).toBe("/home/me/pictures/in");
  expect(fake.calls.submitDirectory[0][1]).toBe("/home/me/pictures/out");
  await app.clock!.runFor(500);
  expect(has(app, "/home/me/pictures/out/a_4x.png")).toBe(true);

  // The single-image slot was never overwritten by the other pages.
  await app.press("id:nav-single");
  expect(has(app, "my cat.png")).toBe(true);
  expect(has(app, "clip one.mp4")).toBe(false);
});

test("linux platform: POSIX AppInfo log path, result actions and save destination are passed through verbatim", async () => {
  const { app, fake } = await bootLinux();
  // The About dialog shows the backend's relative log path with `/` separators.
  await app.press("id:nav-about");
  expect(has(app, "logs/sd-enhance.log")).toBe(true);
  expect(has(app, "logs\\sd-enhance.log")).toBe(false);
  expect(app.texts().some((t) => /[A-Za-z]:\\/.test(t))).toBe(false);
  await app.press("id:about-close");

  // Native pickers return POSIX paths; the result card and every action use them as given.
  fake.opts.pickImagesQueue = [["/home/me/pictures/cat.png"]];
  await app.press("id:single-pick");
  expect(has(app, "cat.png")).toBe(true);
  const out = "/home/me/.local/share/re4x/TMP/single/out_cat.png";
  fake.opts.taskQueue = [
    snapshot("lin00004", { status: "succeeded", stage: "done", progress: 100, results: [{ filename: "output.png", path: out }] }),
  ];
  await app.press("id:submit-btn");
  expect(fake.lastCall("submitSingle")![0]).toBe("/home/me/pictures/cat.png");
  await app.clock!.runFor(500);
  expect(has(app, "output.png")).toBe(true);
  expect(has(app, out)).toBe(true);

  await app.press("id:result-open-0");
  expect(fake.lastCall("openResult")).toEqual([out]);
  await app.press("id:result-folder-0");
  expect(fake.lastCall("revealResult")).toEqual([out]);

  fake.opts.pickSaveQueue = ["/home/me/Desktop/renamed.png"];
  await app.press("id:result-save-0");
  expect(fake.lastCall("pickSavePath")).toEqual(["output.png"]);
  expect(fake.lastCall("saveResult")).toEqual([out, "/home/me/Desktop/renamed.png"]);
  expect(has(app, "已保存到 /home/me/Desktop/renamed.png")).toBe(true);
});

test("linux platform: closing the window awaits an asynchronous shutdown, then quits; a rejection still quits", async () => {
  const { app, fake } = await bootLinux();
  let shutdowns = 0;
  let settled = false;
  fake.override("Re4x.shutdown", async () => {
    shutdowns++;
    await Promise.resolve();
    settled = true;
  });
  await app.window("main").pressClose();
  expect(shutdowns).toBe(1);
  expect(settled).toBe(true);
  expect(app.quit()).toBe(true);

  // A rejected shutdown must not keep the Linux window open either.
  const second = await bootLinux();
  let failedShutdowns = 0;
  second.fake.override("Re4x.shutdown", async () => {
    failedShutdowns++;
    throw "清理超时";
  });
  await second.app.window("main").pressClose();
  expect(failedShutdowns).toBe(1);
  expect(second.app.quit()).toBe(true);
});
