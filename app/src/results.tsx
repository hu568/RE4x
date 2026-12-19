// 「开始」 zone: the submit button, status text, determinate progress bar and
// the result cards. Also hosts the main InfoBar.
import { Text, View } from "nsh";
import type { TextStyle, ViewStyle } from "nsh";
import { Progress } from "nsh/base";
import type { TaskState } from "./backend";
import { stageLabel } from "./format";
import {
  busy,
  openResultFile,
  results,
  revealResultFile,
  saveResultAs,
  startTask,
  statusText,
  taskState,
} from "./store";
import { palette } from "./theme";
import { AccentButton, InfoBarView, SecondaryButton, SectionTitle } from "./ui";

function resultCardStyle(): ViewStyle {
  const p = palette();
  return {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderRadius: 8,
    borderWidth: 1,
    borderColor: p.cardBorder,
    backgroundColor: p.card,
  };
}

function resultPathStyle(): TextStyle {
  return { color: palette().textTertiary, fontSize: 11, lineHeight: 16 };
}

function stageCounts(task: TaskState): string {
  if (task.stageDone !== null && task.stageDone !== undefined && task.stageTotal !== null && task.stageTotal !== undefined) {
    return task.stageDone + "/" + task.stageTotal;
  }
  return "";
}

export function TaskZone() {
  return (
    <View style={{ gap: 10 }}>
      <SectionTitle title="开始" />
      <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
        <Text
          testID="status-text"
          style={{ flex: 1, color: palette().textSecondary, fontSize: 13, lineHeight: 20 }}
        >
          {statusText()}
        </Text>
        <AccentButton
          label="开始处理"
          testID="submit-btn"
          disabled={busy()}
          onPress={() => {
            void startTask();
          }}
        />
      </View>

      <If when={taskState()}>
        {(task) => (
          <View testID="progress-wrap" style={{ gap: 6 }}>
            <Progress
              testID="progress-bar"
              value={task().progress}
              accessibilityLabel="任务进度"
              style={{ width: "100%" }}
              trackStyle={{ height: 4, borderRadius: 2, backgroundColor: palette().trackBg }}
              indicatorStyle={{ height: 4, borderRadius: 2, backgroundColor: palette().progressFill }}
            />
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Text
                testID="stage-label"
                style={{ color: palette().text, fontSize: 13, fontWeight: 600, lineHeight: 20 }}
              >
                {stageLabel(task().stage)}
              </Text>
              <Text
                testID="stage-counts"
                style={{ color: palette().textSecondary, fontSize: 12, lineHeight: 20 }}
              >
                {stageCounts(task())}
              </Text>
              <Text
                testID="progress-percent"
                style={{ flex: 1, textAlign: "right", color: palette().textSecondary, fontSize: 12, lineHeight: 20 }}
              >
                {(task().progress ?? 0) + "%"}
              </Text>
            </View>
          </View>
        )}
      </If>

      <InfoBarView />

      <If when={results().length > 0}>
        {() => (
          <View style={{ gap: 6 }} testID="results">
            <Text style={{ fontSize: 14, fontWeight: 600, color: palette().text, lineHeight: 20 }}>
              处理结果
            </Text>
            <Each of={results()} key={(r) => r.path}>
              {(item, index) => (
                <View style={resultCardStyle()} testID={"result-card-" + index()}>
                  <Text
                    style={{ color: palette().successText, fontSize: 15, fontWeight: 700, lineHeight: 20 }}
                  >
                    ✓
                  </Text>
                  <View style={{ flex: 1, gap: 2, minWidth: 0 }}>
                    <Text
                      testID={"result-name-" + index()}
                      style={{
                        color: palette().text,
                        fontSize: 13,
                        fontWeight: 600,
                        lineHeight: 20,
                        numberOfLines: 1,
                        textOverflow: "ellipsis",
                      }}
                    >
                      {item().filename}
                    </Text>
                    <Text
                      testID={"result-path-" + index()}
                      style={[
                        resultPathStyle(),
                        { numberOfLines: 1, textOverflow: "ellipsis" },
                      ]}
                    >
                      {item().path}
                    </Text>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
                    <SecondaryButton
                      label="打开"
                      testID={"result-open-" + index()}
                      onPress={() => {
                        void openResultFile(item().path);
                      }}
                    />
                    <SecondaryButton
                      label="所在文件夹"
                      testID={"result-folder-" + index()}
                      onPress={() => {
                        void revealResultFile(item().path);
                      }}
                    />
                    <SecondaryButton
                      label="另存为…"
                      testID={"result-save-" + index()}
                      onPress={() => {
                        void saveResultAs(item().path, item().filename);
                      }}
                    />
                  </View>
                </View>
              )}
            </Each>
          </View>
        )}
      </If>
    </View>
  );
}
