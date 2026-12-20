// The shared 「放大设置」 panel. All four pages render the same component; the
// signals in store.ts keep their values across page switches, except the
// output format which follows the page kind (PNG for images, MP4 for video).
import { Text, View } from "nsh";
import type { JSX, TextStyle, ViewStyle } from "nsh";
import { Combobox, Input, Slider, Switch } from "nsh/base";
import type { SelectItem } from "nsh/base";
import { formatDescription, formatTitle } from "./format";
import {
  catalog,
  crop,
  dimHeight,
  dimWidth,
  imageFormats,
  mixRatio,
  mode,
  model,
  modelsLoaded,
  outputFormat,
  page,
  scale,
  secondModel,
  setMode,
  videoFormats,
  type ScaleMode,
} from "./store";
import { palette } from "./theme";
import { SectionTitle } from "./ui";

/* ── shared card layout ────────────────────────────────────────────────── */

function settingsCardStyle(): ViewStyle {
  const p = palette();
  return {
    flexDirection: "row",
    alignItems: "center",
    gap: 16,
    paddingHorizontal: 18,
    paddingVertical: 10,
    borderRadius: 8,
    borderWidth: 1,
    borderColor: p.cardBorder,
    backgroundColor: p.card,
    minHeight: 60,
  };
}

function settingTextStyle(): ViewStyle {
  return { flex: 1, gap: 2, minWidth: 0 };
}

function settingTitleStyle(): TextStyle {
  return { color: palette().text, fontSize: 14, fontWeight: 600, lineHeight: 20 };
}

function settingDescStyle(): TextStyle {
  return { color: palette().textTertiary, fontSize: 12, lineHeight: 18 };
}

/** One settings row: title + description left, control right. */
function SettingCard(props: {
  title: string;
  desc?: string;
  testID?: string;
  children?: JSX.Element;
}) {
  return (
    <View style={settingsCardStyle()} testID={props.testID}>
      <View style={settingTextStyle()}>
        <Text style={settingTitleStyle()}>{props.title}</Text>
        {props.desc !== undefined ? <Text style={settingDescStyle()}>{props.desc}</Text> : null}
      </View>
      {props.children}
    </View>
  );
}

/* ── combobox styling ──────────────────────────────────────────────────── */

function comboStyle(): ViewStyle {
  const p = palette();
  return {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    width: 340,
    height: 34,
    paddingHorizontal: 10,
    borderRadius: 6,
    borderWidth: 1,
    borderColor: p.inputBorder,
    backgroundColor: p.inputBg,
    flexShrink: 0,
  };
}

function comboInputStyle() {
  const p = palette();
  return { flex: 1, minWidth: 0, fontSize: 13, color: p.text, placeholderColor: p.textTertiary };
}

function comboPopupStyle(): ViewStyle {
  const p = palette();
  return {
    borderRadius: 8,
    borderWidth: 1,
    borderColor: p.cardBorderStrong,
    backgroundColor: p.menuBg,
    padding: 4,
    boxShadow: p.shadow,
  };
}

// nsh/base's Combobox rows take colours only through classes (their focus:/selected:
// states), so mirror the palette's exact hex colours in Tailwind arbitrary values.
// palette() is read on every render, so a theme switch recolours those rows too.
function comboItemClass(): string {
  const p = palette();
  return "rounded-md px-2 py-1.5 text-[13px] focus:bg-[" + p.hover + "] selected:bg-[" + p.accentSubtle + "]";
}

function comboItemStyle(): TextStyle {
  return { color: palette().text };
}

function chevron() {
  return <Text style={{ color: palette().textTertiary, fontSize: 11, paddingLeft: 2 }}>▾</Text>;
}

function modelItems(): SelectItem[] {
  return catalog().map((m) => ({
    value: m.name,
    title: m.description ? m.displayName + "（" + m.description + "）" : m.displayName,
  }));
}

function ModelCombobox() {
  return (
    <Combobox
      testID="model-combo"
      inputTestID="model-input"
      items={modelItems()}
      value={model() ? [model()] : []}
      onChange={({ value }) => model.set(value.length > 0 ? value[0] : "")}
      placeholder={modelsLoaded() ? "未找到可用模型" : "加载中…"}
      accessibilityLabel="放大模型"
      filterable={false}
      style={comboStyle()}
      inputStyle={comboInputStyle()}
      popupStyle={comboPopupStyle()}
      itemClass={comboItemClass()}
      itemStyle={comboItemStyle()}
      triggerButton={chevron()}
      empty={<Text style={{ color: palette().textTertiary, fontSize: 13, padding: 8 }}>没有可用模型</Text>}
    />
  );
}

function secondModelItems(): SelectItem[] {
  const items: SelectItem[] = [{ value: "", title: "不使用" }];
  for (const m of catalog()) items.push({ value: m.name, title: m.displayName });
  return items;
}

function SecondModelCombobox() {
  return (
    <Combobox
      testID="second-model-combo"
      inputTestID="second-model-input"
      items={secondModelItems()}
      value={secondModel() ? [secondModel()] : []}
      onChange={({ value }) => secondModel.set(value.length > 0 ? value[0] : "")}
      placeholder="不使用"
      accessibilityLabel="混合第二模型"
      filterable={false}
      style={comboStyle()}
      inputStyle={comboInputStyle()}
      popupStyle={comboPopupStyle()}
      itemClass={comboItemClass()}
      itemStyle={comboItemStyle()}
      triggerButton={chevron()}
    />
  );
}

function formatItems(): SelectItem[] {
  const video = page() === "clip";
  const list = video ? videoFormats() : imageFormats();
  return list.map((f) => ({ value: f, title: formatTitle(f, video) }));
}

function FormatCombobox() {
  return (
    <Combobox
      testID="format-combo"
      inputTestID="format-input"
      items={formatItems()}
      value={outputFormat() ? [outputFormat()] : []}
      onChange={({ value }) => outputFormat.set(value.length > 0 ? value[0] : "")}
      placeholder="选择输出格式"
      accessibilityLabel="输出格式"
      filterable={false}
      style={comboStyle()}
      inputStyle={comboInputStyle()}
      popupStyle={comboPopupStyle()}
      itemClass={comboItemClass()}
      itemStyle={comboItemStyle()}
      triggerButton={chevron()}
    />
  );
}

/* ── mode selector ─────────────────────────────────────────────────────── */

function ModeOption(props: { id: ScaleMode; label: string }) {
  return (
    <View
      testID={"mode-" + props.id}
      role="tab"
      accessibilityState={{ selected: mode() === props.id }}
      onPress={() => setMode(props.id)}
      style={{
        flex: 1,
        paddingVertical: 6,
        alignItems: "center",
        justifyContent: "center",
        borderRadius: 5,
        backgroundColor: mode() === props.id ? palette().accent : "transparent",
      }}
      hoverStyle={{
        backgroundColor: mode() === props.id ? palette().accentHover : palette().hover,
      }}
      activeStyle={{ opacity: 0.8 }}
    >
      <Text
        style={{
          color: mode() === props.id ? palette().accentForeground : palette().textSecondary,
          fontSize: 13,
          fontWeight: mode() === props.id ? 600 : 400,
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

function ModeSelector() {
  return (
    <View
      testID="mode-switch"
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 2,
        padding: 2,
        width: 184,
        borderRadius: 7,
        borderWidth: 1,
        borderColor: palette().inputBorder,
        backgroundColor: palette().segmentBg,
        flexShrink: 0,
      }}
    >
      <ModeOption id="scale" label="按比例" />
      <ModeOption id="dim" label="按尺寸" />
    </View>
  );
}

/* ── sliders ───────────────────────────────────────────────────────────── */

const SLIDER_TRACK_CLASS = "h-5 flex-1 justify-center";
const SLIDER_INDICATOR_CLASS = "h-1 rounded-full";
const SLIDER_RANGE_CLASS = "h-1 rounded-full";
const SLIDER_THUMB_CLASS = "size-4 rounded-full shadow-sm";

// The rail and fill keep Skynight's range look (--line-2 rail, --btn-text / --text
// thumb); colours come from palette() instead of hard-coded Tailwind palette classes.
function sliderIndicatorStyle(): ViewStyle {
  return { backgroundColor: palette().trackBg };
}

function sliderRangeStyle(): ViewStyle {
  return { backgroundColor: palette().progressFill };
}

function sliderThumbStyle(): ViewStyle {
  const p = palette();
  return {
    backgroundColor: p.sliderThumb,
    borderWidth: 1,
    borderColor: p.sliderThumbBorder,
  };
}

function ScaleSlider() {
  return (
    <Slider
      testID="scale-slider"
      value={scale()}
      min={1}
      max={8}
      step={0.5}
      onChange={({ value }) => scale.set(Array.isArray(value) ? value[0] : value)}
      accessibilityLabel="放大倍数"
      style={{ width: 300, flexShrink: 0 }}
      class="flex-row items-center gap-3"
      trackClass={SLIDER_TRACK_CLASS}
      indicatorClass={SLIDER_INDICATOR_CLASS}
      indicatorStyle={sliderIndicatorStyle()}
      rangeClass={SLIDER_RANGE_CLASS}
      rangeStyle={sliderRangeStyle()}
      thumbClass={SLIDER_THUMB_CLASS}
      thumbStyle={sliderThumbStyle()}
    >
      <Text
        testID="scale-value"
        style={{ width: 46, textAlign: "right", color: palette().text, fontSize: 13, fontWeight: 600 }}
      >
        {scale().toFixed(1) + "x"}
      </Text>
    </Slider>
  );
}

function MixSlider() {
  return (
    <Slider
      testID="mix-slider"
      value={mixRatio()}
      min={0}
      max={1}
      step={0.05}
      onChange={({ value }) => mixRatio.set(Array.isArray(value) ? value[0] : value)}
      accessibilityLabel="混合比例"
      style={{ width: 300, flexShrink: 0 }}
      class="flex-row items-center gap-3"
      trackClass={SLIDER_TRACK_CLASS}
      indicatorClass={SLIDER_INDICATOR_CLASS}
      indicatorStyle={sliderIndicatorStyle()}
      rangeClass={SLIDER_RANGE_CLASS}
      rangeStyle={sliderRangeStyle()}
      thumbClass={SLIDER_THUMB_CLASS}
      thumbStyle={sliderThumbStyle()}
    >
      <Text
        testID="mix-value"
        style={{ width: 46, textAlign: "right", color: palette().text, fontSize: 13, fontWeight: 600 }}
      >
        {mixRatio().toFixed(2)}
      </Text>
    </Slider>
  );
}

/* ── switches and numeric inputs ───────────────────────────────────────── */

// Only reads inside a binding are tracked: NSH runs a component once and
// re-evaluates the expressions in its JSX, so `crop()`/`palette()` stay inline
// here instead of being captured in a local (the same reason ThemeSwitch does).
function CropSwitch() {
  return (
    <Switch
      testID="crop-switch"
      checked={crop()}
      onChange={({ checked }) => crop.set(checked)}
      accessibilityLabel="裁剪到目标尺寸"
      trackClass="w-10 rounded-full p-0.5 transition-colors"
      trackStyle={{
        backgroundColor: crop() ? palette().accent : palette().switchTrack,
        boxShadow: "inset 0 0 0 1px " + palette().inputBorder,
      }}
      thumbClass="size-4 rounded-full shadow-sm transition-transform checked:translate-x-5"
      thumbStyle={{ backgroundColor: crop() ? palette().accentForeground : palette().switchKnob }}
    />
  );
}

function dimInputStyle() {
  const p = palette();
  return {
    width: 96,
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

function DimFields() {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0 }}>
      <Input
        testID="dim-width"
        value={dimWidth()}
        onChange={(e) => dimWidth.set(e.value)}
        placeholder="宽"
        accessibilityLabel="目标宽度（像素）"
        style={dimInputStyle()}
      />
      <Text style={{ color: palette().textSecondary, fontSize: 13 }}>×</Text>
      <Input
        testID="dim-height"
        value={dimHeight()}
        onChange={(e) => dimHeight.set(e.value)}
        placeholder="高"
        accessibilityLabel="目标高度（像素）"
        style={dimInputStyle()}
      />
    </View>
  );
}

/* ── the panel ─────────────────────────────────────────────────────────── */

export function SettingsPanel() {
  return (
    <View style={{ gap: 10 }}>
      <SectionTitle title="放大设置" />
      <View style={{ gap: 4 }}>
        <SettingCard title="放大模型" desc="从 tools/models/ 自动检测，固定 4x 输出" testID="setting-model">
          <ModelCombobox />
        </SettingCard>
        <SettingCard title="放大模式" desc="按比例放大，或缩放到精确的目标尺寸" testID="setting-mode">
          <ModeSelector />
        </SettingCard>
        <If when={mode() === "scale"}>
          {() => (
            <SettingCard title="放大倍数" desc="模型固定 4x，目标 1–8x" testID="setting-scale">
              <ScaleSlider />
            </SettingCard>
          )}
        </If>
        <If when={mode() === "dim"}>
          {() => (
            <View style={{ gap: 4 }}>
              <SettingCard title="目标尺寸" desc="宽 × 高（px）" testID="setting-dim">
                <DimFields />
              </SettingCard>
              <SettingCard title="裁剪到目标尺寸" desc="不开启则等比适配（contain）" testID="setting-crop">
                <CropSwitch />
              </SettingCard>
            </View>
          )}
        </If>
        {/* Video tasks only run the primary model, so the shared image-page
            second-model choices are hidden here (not cleared) and a hint says why. */}
        <If when={page() !== "clip"}>
          {() => (
            <SettingCard
              title="混合第二模型"
              desc="可选，两个模型的放大结果按比例混合"
              testID="setting-second"
            >
              <SecondModelCombobox />
            </SettingCard>
          )}
        </If>
        <If when={page() !== "clip" && secondModel() !== ""}>
          {() => (
            <SettingCard title="混合比例" desc="0 = 纯模型 1，1 = 纯模型 2" testID="setting-mix">
              <MixSlider />
            </SettingCard>
          )}
        </If>
        <If when={page() === "clip"}>
          {() => (
            <SettingCard
              title="视频仅使用第一模型"
              desc="视频放大不支持第二模型与混合比例；切回图片页可继续使用原有的混合设置。"
              testID="setting-video-single-model"
            />
          )}
        </If>
        <SettingCard
          title="输出格式"
          desc={formatDescription(page() === "clip")}
          testID="setting-format"
        >
          <FormatCombobox />
        </SettingCard>
      </View>
    </View>
  );
}
