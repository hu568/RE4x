// The four source-selection panels. They read and write the shared signals in
// store.ts, so whatever is picked stays when the user switches pages.
import { Image, Text, View, signal } from "nsh";
import type { InputStyle, TextStyle, ViewStyle } from "nsh";
import { Input } from "nsh/base";
import { basename } from "./format";
import {
  batchFiles,
  browseDirInput,
  browseDirOutput,
  dirInput,
  dirOutput,
  pickBatchImages,
  pickSingleImage,
  pickVideoFile,
  removeBatchFile,
  singleFile,
  videoFile,
} from "./store";
import { palette } from "./theme";
import { SecondaryButton, SectionTitle } from "./ui";

function pickCardStyle(active: boolean): ViewStyle {
  const p = palette();
  return {
    borderRadius: 8,
    borderWidth: 1.5,
    borderStyle: active ? "solid" : "dashed",
    borderColor: active ? p.accentBorder : p.cardBorderStrong,
    backgroundColor: active ? p.accentSubtle : p.pickBg,
    paddingHorizontal: 20,
    paddingVertical: 22,
    alignItems: "center",
    justifyContent: "center",
    gap: 6,
  };
}

function hintStyle(): TextStyle {
  return { color: palette().textSecondary, fontSize: 13, lineHeight: 20, textAlign: "center" };
}

/** 单张图片: click or drop an image. Shows an NSH Image preview + file name. */
export function SingleSource() {
  const previewFailedFor = signal<string | null>(null);
  return (
    <View style={{ gap: 10 }}>
      <SectionTitle title="选择图片" />
      <View
        testID="single-pick"
        role="button"
        accessibilityLabel="选择图片"
        onPress={() => {
          void pickSingleImage();
        }}
        style={pickCardStyle(singleFile() !== null)}
        hoverStyle={{ borderColor: palette().accentBorder, backgroundColor: palette().hover }}
        activeStyle={{ opacity: 0.86 }}
      >
        <If
          when={singleFile()}
          else={<Text style={hintStyle()}>点击选择，或将图片拖拽到此处…</Text>}
        >
          {(file) => (
            <View style={{ alignItems: "center", gap: 8 }}>
              <Image
                testID="single-preview"
                src={file()}
                accessibilityLabel="图片预览"
                onLoadStart={() => previewFailedFor.set(null)}
                onError={() => previewFailedFor.set(file())}
                style={{ width: 480, height: 200, borderRadius: 4, objectFit: "contain" }}
              />
              <If when={previewFailedFor() === file()}>
                {() => (
                  <Text testID="single-preview-error" style={hintStyle()}>
                    图片预览加载失败，请确认文件仍可读取。
                  </Text>
                )}
              </If>
              <Text testID="single-name" style={{ color: palette().text, fontSize: 13, lineHeight: 20 }}>
                {basename(file())}
              </Text>
              <Text style={{ color: palette().textTertiary, fontSize: 12 }}>点击更换图片</Text>
            </View>
          )}
        </If>
      </View>
    </View>
  );
}

function batchRowStyle(): ViewStyle {
  const p = palette();
  return {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 12,
    paddingVertical: 6,
    borderRadius: 6,
    borderWidth: 1,
    borderColor: p.cardBorder,
    backgroundColor: p.card,
  };
}

/** 批量处理: multi-select images, removable list. */
export function BatchSource() {
  return (
    <View style={{ gap: 10 }}>
      <SectionTitle title="选择图片" />
      <View
        testID="batch-pick"
        role="button"
        accessibilityLabel="选择多张图片"
        onPress={() => {
          void pickBatchImages();
        }}
        style={pickCardStyle(batchFiles().length > 0)}
        hoverStyle={{ borderColor: palette().accentBorder, backgroundColor: palette().hover }}
        activeStyle={{ opacity: 0.86 }}
      >
        <Text style={hintStyle()}>点击选择多张图片（可多选），或直接拖拽图片到此处…</Text>
      </View>
      <If when={batchFiles().length > 0}>
        {() => (
          <View style={{ gap: 6 }}>
            <Text testID="batch-count" style={{ color: palette().textSecondary, fontSize: 12 }}>
              已选择 {batchFiles().length} 张图片
            </Text>
            <Each of={batchFiles()} key={(item) => item}>
              {(item, index) => (
                <View style={batchRowStyle()} testID={"batch-row-" + index()}>
                  <Text
                    style={{
                      flex: 1,
                      color: palette().text,
                      fontSize: 13,
                      lineHeight: 20,
                      numberOfLines: 1,
                      textOverflow: "ellipsis",
                    }}
                  >
                    {item()}
                  </Text>
                  <SecondaryButton
                    label="移除"
                    testID={"batch-remove-" + index()}
                    onPress={() => removeBatchFile(item())}
                  />
                </View>
              )}
            </Each>
          </View>
        )}
      </If>
    </View>
  );
}

function dirInputStyle(): InputStyle {
  const p = palette();
  return {
    width: 300,
    height: 34,
    paddingHorizontal: 10,
    paddingVertical: 6,
    fontSize: 13,
    color: p.text,
    placeholderColor: p.textTertiary,
    backgroundColor: p.inputBg,
    borderWidth: 1,
    borderColor: p.inputBorder,
    borderRadius: 6,
  };
}

function dirCardStyle(): ViewStyle {
  const p = palette();
  return {
    flexDirection: "row",
    alignItems: "center",
    gap: 16,
    paddingHorizontal: 18,
    paddingVertical: 12,
    borderRadius: 8,
    borderWidth: 1,
    borderColor: p.cardBorder,
    backgroundColor: p.card,
    minHeight: 64,
  };
}

function fieldTextStyle(): ViewStyle {
  return { flex: 1, gap: 2, minWidth: 0 };
}

function fieldTitleStyle(): TextStyle {
  return { color: palette().text, fontSize: 14, fontWeight: 600, lineHeight: 20 };
}

function fieldDescStyle(): TextStyle {
  return { color: palette().textTertiary, fontSize: 12, lineHeight: 18 };
}

/** 目录批量: input/output directory text fields with browse buttons. */
export function DirSource() {
  return (
    <View style={{ gap: 10 }}>
      <SectionTitle title="选择目录" />
      <View style={{ gap: 6 }}>
        <View style={dirCardStyle()} testID="dir-input-card">
          <View style={fieldTextStyle()}>
            <Text style={fieldTitleStyle()}>输入目录</Text>
            <Text style={fieldDescStyle()}>处理该目录下的全部图片</Text>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Input
              testID="dir-input"
              value={dirInput()}
              onChange={(e) => dirInput.set(e.value)}
              placeholder="输入目录路径…"
              style={dirInputStyle()}
            />
            <SecondaryButton
              label="浏览…"
              testID="dir-browse-input"
              onPress={() => {
                void browseDirInput();
              }}
            />
          </View>
        </View>
        <View style={dirCardStyle()} testID="dir-output-card">
          <View style={fieldTextStyle()}>
            <Text style={fieldTitleStyle()}>输出目录</Text>
            <Text style={fieldDescStyle()}>留空则自动保存到默认位置</Text>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Input
              testID="dir-output"
              value={dirOutput()}
              onChange={(e) => dirOutput.set(e.value)}
              placeholder="输出目录…"
              style={dirInputStyle()}
            />
            <SecondaryButton
              label="浏览…"
              testID="dir-browse-output"
              onPress={() => {
                void browseDirOutput();
              }}
            />
          </View>
        </View>
      </View>
    </View>
  );
}

/** 视频处理: its own slot, independent from the single-image slot. */
export function ClipSource() {
  return (
    <View style={{ gap: 10 }}>
      <SectionTitle title="选择视频" />
      <View
        testID="video-pick"
        role="button"
        accessibilityLabel="选择视频"
        onPress={() => {
          void pickVideoFile();
        }}
        style={pickCardStyle(videoFile() !== null)}
        hoverStyle={{ borderColor: palette().accentBorder, backgroundColor: palette().hover }}
        activeStyle={{ opacity: 0.86 }}
      >
        <If
          when={videoFile()}
          else={<Text style={hintStyle()}>点击选择，或将视频拖拽到此处…</Text>}
        >
          {(file) => (
            <View style={{ alignItems: "center", gap: 4 }}>
              <Text style={{ color: palette().accentText, fontSize: 22, fontWeight: 700, lineHeight: 28 }}>
                ▶
              </Text>
              <Text testID="video-name" style={{ color: palette().text, fontSize: 13, lineHeight: 20 }}>
                {basename(file())}
              </Text>
              <Text style={{ color: palette().textTertiary, fontSize: 12 }}>点击更换视频</Text>
            </View>
          )}
        </If>
      </View>
    </View>
  );
}
