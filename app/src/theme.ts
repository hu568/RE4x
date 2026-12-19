// Skynight colour palette — dark: 深墨底 · 樱粉强调, light: 冷灰纸底 · 冰薄荷强调.
// Colour source of truth: Skynight/assets/css/tokens.css (--bg, --panel, --panel-2,
// --btn-text, --link-text, --muted, --line, --hover …) and the component usage in
// components.css / base.css. RE4x keeps its own component roles; only the colours change.
//
// Every surface reads `palette()`, which reads `colorScheme()`, so a theme switch
// recolours the whole UI natively (same storage key / switch logic as before).
//
// Value notation:
//   • Plain colours are copied verbatim from a Skynight token.
//   • Alpha colours use #RRGGBBAA — the same colour Skynight writes as rgba(...), e.g.
//     --hover rgba(255,255,255,.05) → #FFFFFF0D. Hex keeps the value usable inside
//     Tailwind arbitrary-value state classes (focus:bg-[#FFFFFF0D]) as well as styles.
//   • "derived" marks a colour Skynight does not ship verbatim; the comment gives the
//     recipe. Primary/secondary text, link text, text on accent and InfoBar titles meet
//     WCAG AA (4.5:1) on the surfaces they sit on; de-emphasised hints (textTertiary)
//     stay ≥4.5:1 on the canvas, cards and the navigation panel.
//
// Skynight tokens intentionally not given a palette role: --focus / --focus-glow
// (Skynight paints :focus-visible outlines; nsh/base draws focus natively and RE4x has
// no focus style slot), --link (hover-only saturated links), --soft (emphasis ink) and
// the unused --surf-topbar / -quote / -stat / -chip / surf-pill surface variants.
import { colorScheme } from "nsh";

export interface Palette {
  bg: string;
  navBg: string;
  navBorder: string;
  card: string;
  cardHover: string;
  cardBorder: string;
  cardBorderStrong: string;
  divider: string;
  text: string;
  textSecondary: string;
  textTertiary: string;
  textDisabled: string;
  accent: string;
  accentHover: string;
  accentForeground: string;
  accentText: string;
  accentSubtle: string;
  accentBorder: string;
  controlBg: string;
  controlHover: string;
  inputBg: string;
  inputBorder: string;
  hover: string;
  pressed: string;
  pickBg: string;
  errorText: string;
  errorBg: string;
  errorBorder: string;
  warningText: string;
  warningBg: string;
  warningBorder: string;
  successText: string;
  successBg: string;
  successBorder: string;
  infoText: string;
  infoBg: string;
  infoBorder: string;
  overlay: string;
  shadow: string;
  codeBg: string;
  trackBg: string;
  /** 进度条已填区与滑块已选区。亮色 --btn-text 的薄荷太浅，改用同源 --link-text。 */
  progressFill: string;
  menuBg: string;
  // Skynight toggle / range / segmented-control tokens that RE4x's nsh/base controls
  // style directly: Switch → switchTrack + switchKnob, Slider → sliderThumb +
  // sliderThumbBorder, the 按比例/按尺寸 selector → segmentBg. Kept alongside the
  // original roles so those controls carry no hard-coded Tailwind colours either.
  switchTrack: string;
  switchKnob: string;
  sliderThumb: string;
  sliderThumbBorder: string;
  segmentBg: string;
}

const LIGHT: Palette = {
  bg: "#E1E6EA", // --bg（冷灰纸底）
  navBg: "#DBE1E6", // --panel-2（Skynight --surface-side 的亮色值）
  navBorder: "#16191C24", // --line rgba(22,25,28,.14)
  card: "#FFFFFF", // --panel（Skynight --surface-panel 的亮色值）
  cardHover: "#F5F5F5", // derived: --hover composited over --panel
  cardBorder: "#16191C24", // --line
  cardBorderStrong: "#16191C42", // --line-2 rgba(22,25,28,.26)
  divider: "#16191C24", // --line
  text: "#374049", // derived: --text 提亮为冷调深灰（白底 10.5:1，主底 8.4:1）
  textSecondary: "#575F65", // --muted
  textTertiary: "#5B636A", // derived: --muted 略压深（白卡片 6.1:1，主底 4.9:1，侧栏 4.6:1）
  textDisabled: "#878E94", // derived: --muted 65% over --bg（禁用态）
  accent: "#C5FFF8", // --btn-text / --select-bg（冰薄荷填充）
  accentHover: "#ADDFD9", // color-mix(--btn-text 86%, --text)，Skynight 亮色 .btn-primary:hover 的同款公式
  accentForeground: "#374049", // derived: --on-accent 改用与正文一致的深灰（冰薄荷底 9.6:1，hover 底 7.2:1）
  accentText: "#4B45C6", // --link-text（链接/主导航选中文字/圆点/▶）
  accentSubtle: "#C5FFF880", // --btn-text 的 50% alpha 薄荷薄染（选中项/激活选择卡；--link-text 对比 ≈5.9:1）
  accentBorder: "#4B45C680", // derived: --link-text 50%（选卡/导航条/悬停描边；亮色薄荷只做底不做描边，1.5px 薄荷线在浅底上会消失）
  controlBg: "#FFFFFF", // --panel / --surface-field（次级按钮）
  controlHover: "#F5F5F5", // derived: --hover composited over --panel
  inputBg: "#FFFFFF", // --panel / --surface-field（输入框、下拉框）
  inputBorder: "#16191C42", // --line-2（Skynight 输入框描边）
  hover: "#16191C0B", // --hover rgba(22,25,28,.045)
  pressed: "#16191C12", // --surf-active rgba(22,25,28,.07)
  pickBg: "#FFFFFF", // --panel（未激活的选图卡）
  errorText: "#B42335", // derived: 冷纸底上的深绯红，与冰薄荷形成冷暖对照；白底 6.5:1
  errorBg: "#B4233512", // derived: errorText 7% tint
  errorBorder: "#B423354D", // derived: errorText 30%
  warningText: "#825000", // derived: 深琥珀棕，亮底可读（白底 6.8:1），不与薄荷强调争色
  warningBg: "#82500014", // derived: warningText 8% tint
  warningBorder: "#8250004D", // derived: warningText 30%
  successText: "#0B6A58", // derived: 冰薄荷的深墨绿版（同色相压深到可用于文字；白底 6.5:1）
  successBg: "#0B6A5814", // derived: successText 8% tint
  successBorder: "#0B6A584D", // derived: successText 30%
  infoText: "#4B45C6", // --link-text（信息=链接靛蓝；白底 7.1:1，信息底上 6.3:1）
  infoBg: "#4B45C614", // derived: --link-text 8% tint
  infoBorder: "#4B45C64D", // derived: --link-text 30%
  overlay: "rgba(23,25,27,0.34)", // derived: --on-accent（墨色 #17191B）做弹窗遮罩
  shadow: "0 24px 60px -24px rgba(22,25,28,0.22), 0 2px 10px -6px rgba(22,25,28,0.18), 0 1px 2px rgba(22,25,28,0.05)", // Skynight --shadow-lg + --shadow，外加一层同色墨影为弹窗抬升
  codeBg: "#DBE1E6", // --panel-2（白色对话框里的冷灰代码片）
  trackBg: "#16191C42", // --line-2（Skynight range 轨道 / 进度条底）
  progressFill: "#4B45C6", // --link-text（亮色薄荷 --btn-text 在浅底只有 ~1.1:1，进度/滑块已填区改用同色系最深的一档）
  menuBg: "#FFFFFF", // --panel（弹窗/下拉菜单）
  switchTrack: "#D3E8E5", // --switch-track
  switchKnob: "#4B45C6", // derived: --link-text 靛蓝圆钮（冷灰槽底 5.5:1），与亮色强调色系协调
  sliderThumb: "#4B45C6", // derived: --link-text，与亮色 progressFill 同色（白描边保留）
  sliderThumbBorder: "#FFFFFF", // Skynight 亮色 range 圆钮的白描边
  segmentBg: "#DBE1E6", // --panel-2（分段选择器的冷灰槽底）
};

const DARK: Palette = {
  bg: "#23272A", // --bg（深墨底）
  navBg: "#1C1F21", // --panel-2（Skynight 暗色 --surface-side 本是 --bg；RE4x 有意让侧栏再深一档）
  navBorder: "#FFFFFF33", // --line rgba(255,255,255,.20)
  card: "#1C1F21", // --panel-2（Skynight --surface-panel 的暗色值）
  cardHover: "#272A2C", // derived: --hover composited over --panel-2
  cardBorder: "#FFFFFF33", // --line
  cardBorderStrong: "#FFFFFF57", // --line-2 rgba(255,255,255,.34)
  divider: "#FFFFFF33", // --line
  text: "#FFFFFF", // --text
  textSecondary: "#A6A6A6", // --muted
  textTertiary: "#9AA0A5", // derived: --muted 微压暗并偏冷（--panel 输入底上仍 4.8:1）
  textDisabled: "#727374", // derived: --muted 60% over --bg（禁用态）
  accent: "#FFC5EB", // --btn-text / --select-bg（樱粉填充）
  accentHover: "#FFCDEE", // color-mix(--btn-text 86%, --text)，--text 在暗色是白 → 同款提亮公式
  accentForeground: "#17191B", // --on-accent（樱粉底上的字用深墨色，12:1）
  accentText: "#8688F4", // --link-text（链接/主导航选中文字/圆点/▶；暗底 4.9:1，卡片上 5.4:1）
  accentSubtle: "#FFFFFF0F", // --surf-nav-on rgba(255,255,255,.06)（激活项。粉色薄染会把 --link-text 压到 4.5 以下，故用 Skynight 自己的选中表面色）
  accentBorder: "#FFC5EB8C", // derived: --btn-text 55%（选卡/导航条/悬停描边）
  controlBg: "#2E3438", // --panel / --surface-field（次级按钮，比 --panel-2 卡片抬起一档）
  controlHover: "#383E42", // derived: --hover composited over --panel
  inputBg: "#2E3438", // --panel / --surface-field（输入框、下拉框）
  inputBorder: "#FFFFFF57", // --line-2（Skynight 输入框描边）
  hover: "#FFFFFF0D", // --hover rgba(255,255,255,.05)
  pressed: "#FFFFFF0F", // --surf-active rgba(255,255,255,.06)
  pickBg: "#1C1F21", // --panel-2（未激活的选图卡）
  errorText: "#FF8F8F", // derived: 深墨底上的珊瑚红，与樱粉强调区分；本底 6.9:1，信息底上 5.7:1
  errorBg: "#FF8F8F1A", // derived: errorText 10% tint
  errorBorder: "#FF8F8F59", // derived: errorText 35%
  warningText: "#FFD27D", // derived: 奶金琥珀，暗底高可读（8.3:1），与粉/薄荷/靛蓝均不撞色
  warningBg: "#FFD27D1A", // derived: warningText 10% tint
  warningBorder: "#FFD27D59", // derived: warningText 35%
  successText: "#7EE6C1", // derived: 暗底上的薄荷青（亮色强调冰薄荷的可读提亮版；本底 10:1，信息底上 7.9:1）
  successBg: "#7EE6C11A", // derived: successText 10% tint
  successBorder: "#7EE6C159", // derived: successText 35%
  infoText: "#9A9CFF", // derived: --link-text #8688F4 提亮一档（原值在 10% 靛蓝信息底上仅 4.2:1；提亮后 5.2:1，仍同色相）
  infoBg: "#9A9CFF1A", // derived: infoText 10% tint
  infoBorder: "#9A9CFF59", // derived: infoText 35%
  overlay: "rgba(21,23,25,0.72)", // derived: --outer（#151719）做弹窗遮罩
  shadow: "0 24px 60px -20px rgba(0,0,0,0.65), 0 2px 10px -6px rgba(0,0,0,0.70), 0 1px 2px rgba(0,0,0,0.35)", // Skynight --shadow-lg + --shadow，外加一层同色暗影为弹窗抬升
  codeBg: "#2E3438", // --panel（深色对话框里的输入底式代码片）
  trackBg: "#FFFFFF57", // --line-2（Skynight range 轨道 / 进度条底）
  progressFill: "#FFC5EB", // --btn-text（暗色樱粉进度/滑块已填区）
  menuBg: "#1C1F21", // --panel-2（弹窗/下拉菜单）
  switchTrack: "#171A1D", // --switch-track
  switchKnob: "#FFC5EB", // --switch-knob
  sliderThumb: "#FFC5EB", // --btn-text（Skynight 暗色 range 的樱粉圆钮）
  sliderThumbBorder: "#17191B", // --on-accent（圆钮深色描边）
  segmentBg: "#2E3438", // --panel（分段选择器的凹槽，落在 --panel-2 卡片上）
};

/** The palette for the appearance shown now (reactive when read in a binding). */
export function palette(): Palette {
  return colorScheme() === "dark" ? DARK : LIGHT;
}

/** The colour of an InfoBar kind. */
export type InfoKind = "error" | "warning" | "success" | "info";

export interface InfoTone {
  text: string;
  bg: string;
  border: string;
}

export function infoTone(kind: InfoKind, p: Palette): InfoTone {
  switch (kind) {
    case "error":
      return { text: p.errorText, bg: p.errorBg, border: p.errorBorder };
    case "warning":
      return { text: p.warningText, bg: p.warningBg, border: p.warningBorder };
    case "success":
      return { text: p.successText, bg: p.successBg, border: p.successBorder };
    default:
      return { text: p.infoText, bg: p.infoBg, border: p.infoBorder };
  }
}
