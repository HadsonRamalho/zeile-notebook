import { defineConfig, devices } from "@playwright/test";

const APP_URL = "http://localhost:3100";
const isCI = Boolean(process.env.CI);
// Wide and tall enough for the desktop layout of every block, Excalidraw included.
const viewport = { width: 1600, height: 1000 };

export default defineConfig({
  testDir: "e2e",
  testMatch: "**/*.e2e.ts",
  fullyParallel: true,
  forbidOnly: isCI,
  retries: 0,
  workers: 2,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: isCI
    ? [["list"], ["github"], ["html", { open: "never" }]]
    : [["list"]],
  use: {
    baseURL: APP_URL,
    locale: "pt-BR",
    // Requests made by a service worker would bypass the network rules in e2e/support.
    serviceWorkers: "block",
    trace: "retain-on-failure",
  },
  projects: [
    { name: "chromium", use: { ...devices["Desktop Chrome"], viewport } },
    { name: "firefox", use: { ...devices["Desktop Firefox"], viewport } },
  ],
  webServer: {
    command: "node_modules/.bin/next start -p 3100",
    url: `${APP_URL}/pt-br/login`,
    reuseExistingServer: !isCI,
    timeout: 60_000,
  },
});
