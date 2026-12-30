import "@fontsource-variable/national-park/wght.css";
import "@fontsource/commit-mono/400.css";
import "@fontsource/commit-mono/400-italic.css";
import "@fontsource/commit-mono/700.css";
import "@xterm/xterm/css/xterm.css";
import "./styles/app.css";
import { createRoot } from "react-dom/client";
import { App, CrashScreen } from "./App";
import { startTransport } from "./lib/ipc";
import { watchForUpdates } from "./components/updates";
import { isWindows } from "./lib/platform";
import { start } from "./lib/store";
import { keepTabs } from "./terminal/sessions";

// Windows draws its own title bar, so the page needs no room for window buttons.
if (isWindows) document.documentElement.dataset.os = "windows";

await startTransport();
createRoot(document.getElementById("root")!).render(
  <CrashScreen>
    <App />
  </CrashScreen>,
);
void start().then(() => {
  keepTabs();
  watchForUpdates();
});
