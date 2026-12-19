// The app shell: left side navigation + the scrollable content area.
import { Scroll, Text, View, colorScheme } from "nsh";
import type { TextStyle } from "nsh";
import { Switch } from "nsh/base";
import { PAGE_ORDER, PAGE_TITLES, type PageId } from "./format";
import { AboutDialog, ClearCacheDialog } from "./dialogs";
import { BatchSource, DirSource, SingleSource, ClipSource } from "./pages";
import { TaskZone } from "./results";
import { SettingsPanel } from "./settings";
import {
  aboutOpen,
  applyThemeChoice,
  bootstrap,
  goPage,
  handleFileDrop,
  openClearConfirm,
  page,
  versionLabel,
} from "./store";
import { palette } from "./theme";

/* ── sidebar ───────────────────────────────────────────────────────────── */

function navGroupLabelStyle(): TextStyle {
  return {
    color: palette().textTertiary,
    fontSize: 11,
    fontWeight: 600,
    letterSpacing: 0.4,
    paddingHorizontal: 10,
    paddingBottom: 6,
    lineHeight: 16,
  };
}

function NavItem(props: { id: PageId }) {
  return (
    <View
      testID={"nav-" + props.id}
      role="button"
      accessibilityLabel={PAGE_TITLES[props.id]}
      accessibilityState={{ selected: page() === props.id }}
      onPress={() => goPage(props.id)}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 6,
        backgroundColor: page() === props.id ? palette().accentSubtle : "transparent",
      }}
      hoverStyle={{
        backgroundColor: page() === props.id ? palette().accentSubtle : palette().hover,
      }}
      activeStyle={{ opacity: 0.78 }}
    >
      <View
        style={{
          width: 3,
          height: 16,
          borderRadius: 2,
          backgroundColor: page() === props.id ? palette().accentBorder : "transparent",
        }}
      />
      <Text
        style={{
          color: page() === props.id ? palette().accentText : palette().text,
          fontSize: 13,
          fontWeight: page() === props.id ? 600 : 400,
          lineHeight: 20,
        }}
      >
        {PAGE_TITLES[props.id]}
      </Text>
    </View>
  );
}

function NavAction(props: { testID: string; label: string; onPress: () => void }) {
  return (
    <View
      testID={props.testID}
      role="button"
      onPress={props.onPress}
      style={{
        flexDirection: "row",
        alignItems: "center",
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 6,
      }}
      hoverStyle={{ backgroundColor: palette().hover }}
      activeStyle={{ opacity: 0.78 }}
    >
      <Text style={{ color: palette().text, fontSize: 13, lineHeight: 20 }}>{props.label}</Text>
    </View>
  );
}

function ThemeSwitch() {
  return (
    <Switch
      testID="theme-switch"
      checked={colorScheme() === "dark"}
      onChange={({ checked }) => applyThemeChoice(checked)}
      accessibilityLabel="深色模式"
      trackClass="w-10 rounded-full p-0.5 transition-colors"
      trackStyle={{
        backgroundColor: colorScheme() === "dark" ? palette().accent : palette().switchTrack,
        boxShadow: "inset 0 0 0 1px " + palette().inputBorder,
      }}
      thumbClass="size-4 rounded-full shadow-sm transition-transform checked:translate-x-5"
      thumbStyle={{ backgroundColor: colorScheme() === "dark" ? palette().accentForeground : palette().switchKnob }}
    />
  );
}

function SideNav() {
  return (
    <View
      testID="nav-panel"
      style={{
        width: 236,
        flexShrink: 0,
        backgroundColor: palette().navBg,
        borderRightWidth: 1,
        borderRightColor: palette().navBorder,
        paddingHorizontal: 12,
        paddingTop: 18,
        paddingBottom: 12,
      }}
    >
      <View style={{ paddingHorizontal: 10, gap: 2, marginBottom: 18 }}>
        <Text style={{ color: palette().text, fontSize: 18, fontWeight: 700, lineHeight: 26 }}>
          SD Enhance
        </Text>
        <Text style={{ color: palette().textTertiary, fontSize: 11, lineHeight: 16 }}>
          图片放大工具
        </Text>
      </View>
      <Text style={navGroupLabelStyle()}>放大处理</Text>
      <View style={{ gap: 2 }}>
        {PAGE_ORDER.map((id) => (
          <NavItem id={id} />
        ))}
      </View>
      <View style={{ flex: 1 }} />
      <View style={{ gap: 2 }}>
        <NavAction
          testID="nav-clear-cache"
          label="清理缓存"
          onPress={() => openClearConfirm()}
        />
        <NavAction
          testID="nav-about"
          label="关于"
          onPress={() => aboutOpen.set(true)}
        />
      </View>
      <View
        style={{
          height: 1,
          backgroundColor: palette().divider,
          marginVertical: 10,
        }}
      />
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          paddingHorizontal: 10,
          paddingVertical: 2,
        }}
      >
        <Text style={{ color: palette().text, fontSize: 13 }}>深色模式</Text>
        <ThemeSwitch />
      </View>
      <Text
        testID="nav-version"
        style={{
          color: palette().textTertiary,
          fontSize: 11,
          paddingHorizontal: 10,
          paddingTop: 8,
          lineHeight: 16,
        }}
      >
        {versionLabel()}
      </Text>
    </View>
  );
}

/* ── content ──────────────────────────────────────────────────────────── */

function pageTitleStyle(): TextStyle {
  return { color: palette().text, fontSize: 26, fontWeight: 700, lineHeight: 34 };
}

function ContentArea() {
  return (
    <Scroll
      testID="content-scroll"
      style={{ flex: 1 }}
      contentStyle={{
        paddingHorizontal: 32,
        paddingTop: 22,
        paddingBottom: 44,
        gap: 18,
      }}
    >
      <Text testID="page-title" style={pageTitleStyle()}>
        {PAGE_TITLES[page()]}
      </Text>
      <If when={page() === "single"}>{() => <SingleSource />}</If>
      <If when={page() === "batch"}>{() => <BatchSource />}</If>
      <If when={page() === "dir"}>{() => <DirSource />}</If>
      <If when={page() === "clip"}>{() => <ClipSource />}</If>
      <SettingsPanel />
      <TaskZone />
    </Scroll>
  );
}

/** The root component rendered inside the main window. */
export function AppShell() {
  // Kick off AppInfo / models / startup check / theme restore once.
  bootstrap();
  return (
    <View
      testID="app-root"
      onFileDrop={(event) => handleFileDrop(event)}
      style={{ flex: 1, flexDirection: "row", backgroundColor: palette().bg }}
    >
      <SideNav />
      <View style={{ flex: 1, minWidth: 0 }}>
        <ContentArea />
      </View>
      <AboutDialog />
      <ClearCacheDialog />
    </View>
  );
}
