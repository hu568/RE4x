// Headless tests for drag & drop, file URI parsing, extension gating (the same
// lists AppInfo gives the backend) and the dedicated source slots.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { makeFakes, openOptions, type Fakes } from "./fake";

const IMG_HINT = "jpg/jpeg/png/webp/bmp/tiff";
const VID_HINT = "mp4/webm/avi/mov/mkv";

async function boot(overrides?: Parameters<typeof makeFakes>[0]): Promise<{ app: App; fake: Fakes }> {
  const fake = makeFakes(overrides);
  const app = await open("../App.tsx", openOptions(fake));
  return { app, fake };
}

function has(app: App, text: string): boolean {
  return app.texts().indexOf(text) >= 0;
}

function contains(app: App, text: string): boolean {
  return app.texts().some((t) => t.indexOf(text) >= 0);
}

test("single page: dropping an image file URI shows it (with %20 decoded)", async () => {
  const { app, fake } = await boot();
  await app.dropFiles("id:single-pick", ["file:///C:/pics/my%20cat.png"]);
  expect(has(app, "my cat.png")).toBe(true);
  expect(app.shows("id:single-name")).toBe(true);
  // The parent is shrink-to-fit and centered: a height-only Image stayed zero
  // wide after loading on Windows. Keep an explicit, visible preview box.
  expect(app.layout("id:single-preview")?.width).toBe(480);
  expect(app.layout("id:single-preview")?.height).toBe(200);
  // Exercise NSH's actual mounted image source, not just the presence of an
  // image node. failImages matches the source exactly and emits its onError.
  expect(app.shows("id:single-preview-error")).toBe(false);
  await app.failImages("C:\\pics\\my cat.png");
  expect(app.shows("id:single-preview-error")).toBe(true);
  expect(app.shows("id:infobar")).toBe(false);
  // Dropping does not go through the native picker.
  expect(fake.callCount("pickImages")).toBe(0);

  // Unicode escapes are decoded too.
  await app.dropFiles("id:single-pick", ["file:///C:/pics/%E5%9B%BE%E7%89%87.png"]);
  expect(has(app, "图片.png")).toBe(true);
  expect(has(app, "my cat.png")).toBe(false);
  // A new source starts a fresh preview attempt and clears the old failure.
  expect(app.shows("id:single-preview-error")).toBe(false);

  // file://localhost/... names the local machine.
  await app.dropFiles("id:single-pick", ["file://localhost/C:/pics/other.jpg"]);
  expect(has(app, "other.jpg")).toBe(true);

  // Several images: the first is used for the single slot.
  await app.dropFiles("id:single-pick", ["file:///C:/pics/first.webp", "file:///C:/pics/second.png"]);
  expect(has(app, "first.webp")).toBe(true);
});

test("single page: non-images (including GIF and video) are rejected with a warning naming AppInfo's list", async () => {
  const { app } = await boot();
  await app.dropFiles("id:single-pick", ["file:///C:/pics/cat.png"]);
  expect(has(app, "cat.png")).toBe(true);

  // A text file.
  await app.dropFiles("id:single-pick", ["file:///C:/docs/notes.txt"]);
  expect(app.shows("id:infobar")).toBe(true);
  expect(has(app, "请拖入图片文件（" + IMG_HINT + "）")).toBe(true);
  // The previously chosen image stays; nothing was replaced.
  expect(has(app, "cat.png")).toBe(true);
  // GIF is not an image input (same list as the backend).
  await app.dropFiles("id:single-pick", ["file:///C:/pics/anim.gif"]);
  expect(has(app, "请拖入图片文件（" + IMG_HINT + "）")).toBe(true);
  expect(has(app, "anim.gif")).toBe(false);
  // A video on the image page is refused as well.
  await app.dropFiles("id:single-pick", ["file:///C:/videos/clip.mp4"]);
  expect(has(app, "请拖入图片文件（" + IMG_HINT + "）")).toBe(true);
  expect(has(app, "clip.mp4")).toBe(false);
  // The warning can be dismissed, then a good drop clears it and sets the image.
  await app.press("id:infobar-close");
  expect(app.shows("id:infobar")).toBe(false);
  await app.dropFiles("id:single-pick", ["file:///C:/pics/dog.jpg"]);
  expect(has(app, "dog.jpg")).toBe(true);
  expect(app.shows("id:infobar")).toBe(false);
  // A web link is not a local file: no file: URL, so the image warning appears.
  await app.dropFiles("id:single-pick", ["https://example.com/remote.png"]);
  expect(has(app, "请拖入图片文件（" + IMG_HINT + "）")).toBe(true);
});

test("batch page: dropped images are added, deduplicated (against the list and the drop), and only images count", async () => {
  const { app, fake } = await boot();
  await app.press("id:nav-batch");
  await app.dropFiles("id:batch-pick", [
    "file:///C:/pics/a.png",
    "file:///C:/pics/b.png",
    "file:///C:/docs/notes.txt",
    "file:///C:/pics/a.png",
  ]);
  expect(fake.callCount("pickImages")).toBe(0);
  expect(has(app, "已选择 2 张图片")).toBe(true);
  expect(has(app, "已添加 2 张图片")).toBe(true);
  expect(app.shows("id:batch-row-0")).toBe(true);
  expect(app.shows("id:batch-row-1")).toBe(true);
  expect(app.shows("id:batch-row-2")).toBe(false);

  // A second drop: b.png is already there, c.png is new, clip.mp4 is not an image.
  await app.dropFiles("id:batch-pick", [
    "file:///C:/pics/b.png",
    "file:///C:/pics/c.png",
    "file:///C:/videos/clip.mp4",
  ]);
  expect(has(app, "已选择 3 张图片")).toBe(true);
  expect(has(app, "已添加 1 张图片")).toBe(true);
  expect(app.shows("id:batch-row-2")).toBe(true);
  expect(app.shows("id:batch-row-3")).toBe(false);

  // Dropping only files already listed adds nothing and says so.
  await app.dropFiles("id:batch-pick", ["file:///C:/pics/a.png", "file:///C:/pics/b.png"]);
  expect(has(app, "所选图片已在列表中")).toBe(true);
  expect(has(app, "已选择 3 张图片")).toBe(true);

  // Dropping no images at all is a warning and leaves the list alone.
  await app.dropFiles("id:batch-pick", ["file:///C:/videos/clip.mp4", "file:///C:/docs/notes.txt"]);
  expect(app.shows("id:infobar")).toBe(true);
  expect(has(app, "拖入的文件中没有图片（支持 " + IMG_HINT + "）")).toBe(true);
  expect(has(app, "已选择 3 张图片")).toBe(true);

  // Remove a dropped file again through its row's 移除 button.
  await app.press("id:batch-remove-1");
  expect(has(app, "已选择 2 张图片")).toBe(true);
  expect(has(app, "C:" + String.fromCharCode(92) + "pics" + String.fromCharCode(92) + "b.png")).toBe(false);
});

test("video page: only videos are accepted; the single-image slot is untouched", async () => {
  const { app } = await boot();
  await app.dropFiles("id:single-pick", ["file:///C:/pics/cat.png"]);
  expect(has(app, "cat.png")).toBe(true);

  await app.press("id:nav-clip");
  // Image files dropped on the video page are refused, with the video list in the text.
  await app.dropFiles("id:video-pick", ["file:///C:/pics/cat.png"]);
  expect(app.shows("id:infobar")).toBe(true);
  expect(has(app, "请拖入视频文件（" + VID_HINT + "）")).toBe(true);
  expect(app.shows("id:video-name")).toBe(false);

  await app.dropFiles("id:video-pick", ["file:///C:/videos/clip%20one.mp4", "file:///C:/videos/other.mkv"]);
  expect(has(app, "clip one.mp4")).toBe(true);
  expect(app.shows("id:video-name")).toBe(true);
  expect(app.shows("id:infobar")).toBe(false);

  // Back on the single page the original image is still there; the video never leaked.
  await app.press("id:nav-single");
  expect(has(app, "cat.png")).toBe(true);
  expect(app.shows("id:single-name")).toBe(true);
  expect(has(app, "clip one.mp4")).toBe(false);
  await app.press("id:nav-clip");
  expect(has(app, "clip one.mp4")).toBe(true);
});

test("directory page: a drop is answered with the hint to drag images on the single page", async () => {
  const { app, fake } = await boot();
  await app.press("id:nav-dir");
  await app.dropFiles("id:dir-input-card", ["file:///C:/pics/cat.png"]);
  expect(app.shows("id:infobar")).toBe(true);
  expect(has(app, "目录批量页请输入文件夹路径；单张图片可拖到「单张图片」页")).toBe(true);
  // The drop does not fill the directory fields.
  expect(app.value("id:dir-input")).toBe("");
  expect(app.value("id:dir-output")).toBe("");
  // Nor did it touch any source slot.
  await app.press("id:nav-single");
  expect(app.shows("id:single-name")).toBe(false);
  expect(fake.callCount("pickImages")).toBe(0);
});

test("the drag & drop extension lists and warning texts come from AppInfo (not hardcoded)", async () => {
  const { app } = await boot({
    info: {
      imageExtensions: [".png", ".webp"],
      videoExtensions: [".mkv"],
    },
  });
  // .jpg is not in this backend's list → refused, and the text names only its list.
  await app.dropFiles("id:single-pick", ["file:///C:/pics/cat.jpg"]);
  expect(has(app, "请拖入图片文件（png/webp）")).toBe(true);
  expect(has(app, "cat.jpg")).toBe(false);
  // .png is accepted.
  await app.dropFiles("id:single-pick", ["file:///C:/pics/cat.png"]);
  expect(has(app, "cat.png")).toBe(true);

  // An .mp4 is not the backend's video extension: refused with the .mkv-only hint.
  await app.press("id:nav-clip");
  await app.dropFiles("id:video-pick", ["file:///C:/videos/clip.mp4"]);
  expect(has(app, "请拖入视频文件（mkv）")).toBe(true);
  expect(has(app, "clip.mp4")).toBe(false);
  await app.dropFiles("id:video-pick", ["file:///C:/videos/clip.mkv"]);
  expect(has(app, "clip.mkv")).toBe(true);
  expect(app.shows("id:video-name")).toBe(true);

  // And the batch page's “no image” text uses the same AppInfo list.
  await app.press("id:nav-batch");
  await app.dropFiles("id:batch-pick", ["file:///C:/videos/clip.mkv"]);
  expect(has(app, "拖入的文件中没有图片（支持 png/webp）")).toBe(true);
});

test("pickers: a cancelled dialog changes nothing; pick errors surface in an InfoBar", async () => {
  const { app, fake } = await boot();
  // Cancelled pickers: [] / null → no slot changes, no message.
  fake.opts.pickImagesQueue = [[]];
  await app.press("id:single-pick");
  expect(app.shows("id:single-name")).toBe(false);
  expect(app.shows("id:infobar")).toBe(false);

  // A rejected image picker call shows the backend's message.
  fake.override("Re4x.pickImages", () => {
    throw "文件对话框不可用";
  });
  await app.press("id:single-pick");
  expect(has(app, "选择图片失败")).toBe(true);
  expect(has(app, "文件对话框不可用")).toBe(true);

  // Cancelled video picker (null) leaves the video slot empty and reports nothing.
  await app.press("id:nav-clip");
  fake.opts.pickVideoQueue = [null];
  await app.press("id:video-pick");
  expect(app.shows("id:video-name")).toBe(false);
  // Cancelled directory browse leaves the text fields alone.
  await app.press("id:nav-dir");
  fake.opts.pickDirectoryQueue = [null, null];
  await app.press("id:dir-browse-input");
  await app.press("id:dir-browse-output");
  expect(app.value("id:dir-input")).toBe("");
  expect(app.value("id:dir-output")).toBe("");
});
