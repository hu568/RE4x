// The single entry point. Everything else lives in ./src.
import { mount } from "nsh";
import { Window } from "nsh/desktop";
import type { WindowRef } from "nsh/desktop";
import { AppShell } from "./src/AppShell";
import { nativeBackend } from "./src/backend";

let mainWindow: WindowRef | undefined;
let closing = false;

async function closeApp(): Promise<void> {
  if (closing) return;
  closing = true;
  try {
    // Stop child processes and background tasks before letting the window go.
    await nativeBackend.shutdown();
  } catch {
    // A failed cleanup must never keep the window open.
  }
  mainWindow?.close();
}

mount(() => (
  <Window
    id="main"
    title="SD Enhance 图片放大工具"
    defaultSize={{ width: 1120, height: 780 }}
    minSize={{ width: 960, height: 640 }}
    closeOnPress={false}
    ref={(node) => {
      mainWindow = node;
    }}
    onClosePress={() => {
      void closeApp();
    }}
  >
    <AppShell />
  </Window>
));
