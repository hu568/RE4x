// WinUI-flavoured colour palette. Everything reads `colorScheme()`, so any
// style or text binding that calls `palette()` follows the theme natively.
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
  menuBg: string;
}

const LIGHT: Palette = {
  bg: "#F3F3F3",
  navBg: "#ECEEF2",
  navBorder: "rgba(0, 0, 0, 0.06)",
  card: "rgba(255, 255, 255, 0.72)",
  cardHover: "rgba(255, 255, 255, 0.92)",
  cardBorder: "rgba(0, 0, 0, 0.07)",
  cardBorderStrong: "rgba(0, 0, 0, 0.14)",
  divider: "rgba(0, 0, 0, 0.06)",
  text: "rgba(0, 0, 0, 0.89)",
  textSecondary: "rgba(0, 0, 0, 0.62)",
  textTertiary: "rgba(0, 0, 0, 0.45)",
  textDisabled: "rgba(0, 0, 0, 0.34)",
  accent: "#0067C0",
  accentHover: "#005BA1",
  accentForeground: "#FFFFFF",
  accentText: "#0D4897",
  accentSubtle: "rgba(0, 103, 192, 0.10)",
  accentBorder: "rgba(0, 103, 192, 0.42)",
  controlBg: "rgba(255, 255, 255, 0.86)",
  controlHover: "rgba(0, 0, 0, 0.035)",
  inputBg: "#FFFFFF",
  inputBorder: "rgba(0, 0, 0, 0.16)",
  hover: "rgba(0, 0, 0, 0.04)",
  pressed: "rgba(0, 0, 0, 0.07)",
  pickBg: "rgba(255, 255, 255, 0.55)",
  errorText: "#B3261E",
  errorBg: "rgba(196, 43, 28, 0.07)",
  errorBorder: "rgba(196, 43, 28, 0.32)",
  warningText: "#8A5200",
  warningBg: "rgba(157, 93, 0, 0.08)",
  warningBorder: "rgba(157, 93, 0, 0.32)",
  successText: "#0F6B0F",
  successBg: "rgba(15, 123, 15, 0.07)",
  successBorder: "rgba(15, 123, 15, 0.30)",
  infoText: "#0D4897",
  infoBg: "rgba(0, 103, 192, 0.07)",
  infoBorder: "rgba(0, 103, 192, 0.30)",
  overlay: "rgba(0, 0, 0, 0.34)",
  shadow: "0 10px 32px rgba(0, 0, 0, 0.18), 0 1px 3px rgba(0, 0, 0, 0.10)",
  codeBg: "rgba(0, 0, 0, 0.05)",
  trackBg: "rgba(0, 0, 0, 0.12)",
  menuBg: "#FFFFFF",
};

const DARK: Palette = {
  bg: "#202020",
  navBg: "#1B1B1D",
  navBorder: "rgba(255, 255, 255, 0.06)",
  card: "rgba(255, 255, 255, 0.051)",
  cardHover: "rgba(255, 255, 255, 0.08)",
  cardBorder: "rgba(255, 255, 255, 0.08)",
  cardBorderStrong: "rgba(255, 255, 255, 0.16)",
  divider: "rgba(255, 255, 255, 0.06)",
  text: "#FFFFFF",
  textSecondary: "rgba(255, 255, 255, 0.77)",
  textTertiary: "rgba(255, 255, 255, 0.53)",
  textDisabled: "rgba(255, 255, 255, 0.34)",
  accent: "#4CC2FF",
  accentHover: "#62C9FF",
  accentForeground: "#000000",
  accentText: "#99EBFF",
  accentSubtle: "rgba(76, 194, 255, 0.14)",
  accentBorder: "rgba(76, 194, 255, 0.45)",
  controlBg: "rgba(255, 255, 255, 0.06)",
  controlHover: "rgba(255, 255, 255, 0.05)",
  inputBg: "rgba(255, 255, 255, 0.06)",
  inputBorder: "rgba(255, 255, 255, 0.14)",
  hover: "rgba(255, 255, 255, 0.06)",
  pressed: "rgba(255, 255, 255, 0.10)",
  pickBg: "rgba(255, 255, 255, 0.035)",
  errorText: "#FF99A4",
  errorBg: "rgba(255, 153, 164, 0.10)",
  errorBorder: "rgba(255, 153, 164, 0.32)",
  warningText: "#FCE100",
  warningBg: "rgba(252, 225, 0, 0.08)",
  warningBorder: "rgba(252, 225, 0, 0.30)",
  successText: "#6CCB5F",
  successBg: "rgba(108, 203, 95, 0.10)",
  successBorder: "rgba(108, 203, 95, 0.32)",
  infoText: "#99EBFF",
  infoBg: "rgba(76, 194, 255, 0.10)",
  infoBorder: "rgba(76, 194, 255, 0.32)",
  overlay: "rgba(0, 0, 0, 0.55)",
  shadow: "0 10px 32px rgba(0, 0, 0, 0.55), 0 1px 3px rgba(0, 0, 0, 0.35)",
  codeBg: "rgba(255, 255, 255, 0.08)",
  trackBg: "rgba(255, 255, 255, 0.14)",
  menuBg: "#2D2D2D",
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
