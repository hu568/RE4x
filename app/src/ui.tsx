// Small presentational building blocks shared by every page. Everything here
// is a plain function of its props and reads the palette at render time, so
// theme changes follow `colorScheme()`.
import { Text, View } from "nsh";
import type { JSX, StyleProp, ViewStyle } from "nsh";
import { Button } from "nsh/base";
import { dismissInfo, info } from "./store";
import { type InfoKind, infoTone, palette } from "./theme";

export function infoGlyph(kind: InfoKind): string {
  switch (kind) {
    case "error":
      return "✕";
    case "warning":
      return "⚠";
    case "success":
      return "✓";
    default:
      return "ℹ";
  }
}

/** The dismissible InfoBar. A second instance can be placed inside a dialog
 *  (`prefix="about-infobar"`) so feedback is visible above the modal layer. */
export function InfoBarView(props: { prefix?: string }) {
  return (
    <If when={info()}>
      {(bar) => (
        <View
          testID={props.prefix ?? "infobar"}
          role="alert"
          accessibilityLiveRegion="polite"
          style={{
            flexDirection: "row",
            alignItems: "flex-start",
            gap: 10,
            paddingHorizontal: 14,
            paddingVertical: 10,
            borderRadius: 8,
            borderWidth: 1,
            backgroundColor: infoTone(bar().kind, palette()).bg,
            borderColor: infoTone(bar().kind, palette()).border,
            flexShrink: 0,
          }}
        >
          <Text
            style={{
              color: infoTone(bar().kind, palette()).text,
              fontSize: 15,
              fontWeight: 700,
              lineHeight: 20,
            }}
          >
            {infoGlyph(bar().kind)}
          </Text>
          <View style={{ flex: 1, gap: 2, minWidth: 0 }}>
            <Text
              testID={(props.prefix ?? "infobar") + "-title"}
              style={{
                color: infoTone(bar().kind, palette()).text,
                fontSize: 13,
                fontWeight: 700,
                lineHeight: 19,
              }}
            >
              {bar().title}
            </Text>
            <Text
              testID={(props.prefix ?? "infobar") + "-message"}
              style={{ color: palette().text, fontSize: 13, lineHeight: 19 }}
            >
              {bar().message}
            </Text>
          </View>
          <Button
            testID={(props.prefix ?? "infobar") + "-close"}
            accessibilityLabel="关闭提示"
            onPress={() => dismissInfo()}
            style={{
              width: 24,
              height: 24,
              alignItems: "center",
              justifyContent: "center",
              borderRadius: 4,
              flexShrink: 0,
            }}
            hoverStyle={{ backgroundColor: palette().hover }}
            activeStyle={{ opacity: 0.7 }}
          >
            <Text style={{ color: palette().textSecondary, fontSize: 12 }}>✕</Text>
          </Button>
        </View>
      )}
    </If>
  );
}

/** The accent (primary) action: used for 「开始处理」 and dialog confirmations. */
export function AccentButton(props: {
  label: string;
  onPress: () => void;
  disabled?: boolean;
  testID?: string;
}) {
  return (
    <Button
      testID={props.testID}
      disabled={props.disabled}
      onPress={props.onPress}
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "center",
        paddingHorizontal: 22,
        paddingVertical: 9,
        borderRadius: 6,
        backgroundColor: palette().accent,
        flexShrink: 0,
      }}
      hoverStyle={{ backgroundColor: palette().accentHover }}
      activeStyle={{ opacity: 0.82 }}
      disabledStyle={{ opacity: 0.42 }}
    >
      <Text style={{ color: palette().accentForeground, fontSize: 14, fontWeight: 600 }}>{props.label}</Text>
    </Button>
  );
}

/** A neutral secondary button: subtle fill, 1px border, rounded corners. */
export function SecondaryButton(props: {
  label: string;
  onPress: () => void;
  disabled?: boolean;
  testID?: string;
}) {
  return (
    <Button
      testID={props.testID}
      disabled={props.disabled}
      onPress={props.onPress}
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "center",
        paddingHorizontal: 14,
        paddingVertical: 8,
        borderRadius: 6,
        borderWidth: 1,
        borderColor: palette().inputBorder,
        backgroundColor: palette().controlBg,
        flexShrink: 0,
      }}
      hoverStyle={{ backgroundColor: palette().controlHover }}
      activeStyle={{ opacity: 0.72 }}
      disabledStyle={{ opacity: 0.4 }}
    >
      <Text style={{ color: palette().text, fontSize: 13, fontWeight: 500 }}>{props.label}</Text>
    </Button>
  );
}

/** A text-only hyperlink-style button (repository link, copy link, log folder). */
export function LinkButton(props: {
  label: string;
  onPress: () => void;
  testID?: string;
  muted?: boolean;
  underline?: boolean;
}) {
  return (
    <Button
      testID={props.testID}
      onPress={props.onPress}
      style={{
        paddingHorizontal: 6,
        paddingVertical: 4,
        borderRadius: 5,
        flexShrink: 0,
      }}
      hoverStyle={{ backgroundColor: palette().hover }}
      activeStyle={{ opacity: 0.7 }}
    >
      <Text
        style={{
          color: props.muted ? palette().textSecondary : palette().accentText,
          fontSize: 13,
          fontWeight: 500,
          textDecorationLine: props.underline === false ? "none" : "underline",
        }}
      >
        {props.label}
      </Text>
    </Button>
  );
}

/** A small heading inside the page content (「选择图片」, 「放大设置」, 「开始」). */
export function SectionTitle(props: { title: string }) {
  return (
    <Text style={{ fontSize: 15, fontWeight: 600, color: palette().text, lineHeight: 22 }}>
      {props.title}
    </Text>
  );
}

/** A rounded bordered card on the app background. */
export function Card(props: { children?: JSX.Element; style?: StyleProp<ViewStyle>; testID?: string }) {
  return (
    <View
      testID={props.testID}
      style={[
        {
          borderRadius: 8,
          borderWidth: 1,
          borderColor: palette().cardBorder,
          backgroundColor: palette().card,
        },
        props.style,
      ]}
    >
      {props.children}
    </View>
  );
}
