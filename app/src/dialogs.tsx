// The two modal dialogs: 「关于」 and the clear-cache confirmation. Both use
// nsh/base's Dialog (native modal layer; Escape and backdrop press cancel).
import { Text, View } from "nsh";
import type { TextStyle, ViewStyle } from "nsh";
import { Dialog } from "nsh/base";
import {
  aboutOpen,
  aboutTitle,
  closeClearConfirm,
  confirmOpen,
  copyRepositoryLink,
  logRelativePath,
  openLogFolder,
  openRepository,
  repoDisplayUrl,
  runClearCache,
} from "./store";
import { palette } from "./theme";
import { AccentButton, InfoBarView, LinkButton, SecondaryButton } from "./ui";

function dialogPopupStyle(width: number): ViewStyle {
  const p = palette();
  return {
    margin: "auto",
    width,
    borderRadius: 10,
    borderWidth: 1,
    borderColor: p.cardBorderStrong,
    backgroundColor: p.menuBg,
    padding: 24,
    gap: 14,
    boxShadow: p.shadow,
  };
}

function bodyTextStyle(): TextStyle {
  return { color: palette().textSecondary, fontSize: 13, lineHeight: 21 };
}

function strongTextStyle(): TextStyle {
  return { color: palette().text, fontSize: 13, lineHeight: 21, fontWeight: 600 };
}

function codeStyle(): TextStyle {
  const p = palette();
  return {
    color: p.text,
    fontSize: 12,
    // Windows keeps Consolas first; Linux/macOS fall back to the system
    // monospace family instead of a missing Windows-only face.
    fontFamily: "Consolas, ui-monospace, monospace",
    backgroundColor: p.codeBg,
    paddingHorizontal: 6,
    paddingVertical: 2,
    borderRadius: 4,
  };
}

function Bullet(props: { text: string }) {
  return (
    <View style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
      <Text style={{ color: palette().accentText, fontSize: 13, lineHeight: 21 }}>•</Text>
      <Text style={{ flex: 1, color: palette().textSecondary, fontSize: 13, lineHeight: 21 }}>
        {props.text}
      </Text>
    </View>
  );
}

function AboutBody() {
  return (
    <View style={{ gap: 12 }}>
      <Text
        testID="about-title"
        style={{ color: palette().text, fontSize: 20, fontWeight: 700, lineHeight: 28 }}
      >
        {aboutTitle()}
      </Text>
      <Text style={bodyTextStyle()}>
        独立的 Stable Diffusion 图片后期处理工具。图片与视频统一走 ffmpeg 内嵌的 realesrgan
        滤镜（Real-ESRGAN · ncnn-Vulkan）：模型固定 4x 放大，再由 ffmpeg 缩放到目标倍率。
      </Text>
      <View style={{ gap: 4 }}>
        <Bullet text="单张图片、批量、目录批量、视频统一由内嵌 realesrgan 滤镜放大" />
        <Bullet text="支持 1–8x 比例放大或精确目标尺寸" />
        <Bullet text="支持双模型混合（ffmpeg blend）" />
        <Bullet text="本地处理，无需上传，无需联网" />
      </View>
      <Text style={bodyTextStyle()}>
        推理：ffmpeg 内嵌 realesrgan 滤镜（Real-ESRGAN · ncnn-Vulkan）· 模型自动探测 tools/models/
      </Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 4 }}>
        <Text style={strongTextStyle()}>GitHub 仓库：</Text>
        <LinkButton
          label={repoDisplayUrl()}
          testID="about-repo-open"
          onPress={() => {
            void openRepository();
          }}
        />
        <LinkButton
          label="复制链接"
          testID="about-copy-repo"
          muted
          underline={false}
          onPress={() => {
            void copyRepositoryLink();
          }}
        />
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 4 }}>
        <Text style={strongTextStyle()}>日志：</Text>
        <Text testID="about-log-path" style={codeStyle()}>
          {logRelativePath()}
        </Text>
        <LinkButton
          label="打开日志文件夹"
          testID="about-open-log"
          onPress={() => {
            void openLogFolder();
          }}
        />
      </View>
      <InfoBarView prefix="about-infobar" />
    </View>
  );
}

export function AboutDialog() {
  return (
    <Dialog
      testID="about-dialog"
      open={aboutOpen()}
      animation="fade"
      role="dialog"
      accessibilityLabel="关于 SD Enhance"
      onOpenChange={({ open }) => {
        if (!open) aboutOpen.set(false);
      }}
      backdropStyle={{ backgroundColor: palette().overlay }}
      style={dialogPopupStyle(600)}
    >
      <AboutBody />
      <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
        <AccentButton
          label="关闭"
          testID="about-close"
          onPress={() => aboutOpen.set(false)}
        />
      </View>
    </Dialog>
  );
}

export function ClearCacheDialog() {
  return (
    <Dialog
      testID="confirm-dialog"
      open={confirmOpen()}
      animation="fade"
      role="alertdialog"
      accessibilityLabel="清理缓存"
      onOpenChange={({ open }) => {
        if (!open) closeClearConfirm();
      }}
      backdropStyle={{ backgroundColor: palette().overlay }}
      style={dialogPopupStyle(460)}
    >
      <Text
        testID="confirm-title"
        style={{ color: palette().text, fontSize: 18, fontWeight: 700, lineHeight: 26 }}
      >
        清理缓存
      </Text>
      <Text testID="confirm-message" style={{ color: palette().text, fontSize: 13, lineHeight: 21 }}>
        将删除 TMP 文件夹中的全部临时文件与历史结果缓存，此操作不可恢复。确定继续吗？
      </Text>
      <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
        <SecondaryButton
          label="取消"
          testID="confirm-cancel"
          onPress={() => closeClearConfirm()}
        />
        <AccentButton
          label="清理"
          testID="confirm-ok"
          onPress={() => {
            void runClearCache();
          }}
        />
      </View>
    </Dialog>
  );
}
