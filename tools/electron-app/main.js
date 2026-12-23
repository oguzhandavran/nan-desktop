// tools/clients.py starts this with --ozone-platform=wayland inside a nested
// session: one window, closed by the compositor (nande msg close).
const { app, BrowserWindow } = require("electron");

app.whenReady().then(() => {
  const win = new BrowserWindow({ width: 480, height: 240, title: "nande electron test" });
  win.loadURL("data:text/html,<h1>nande</h1><p>Electron on Wayland</p>");
});

app.on("window-all-closed", () => app.quit());
