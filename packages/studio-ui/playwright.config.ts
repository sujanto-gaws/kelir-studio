import { defineConfig, devices } from '@playwright/test'

/** Each test starts its own `kelir studio`, built with the pages in it. */
export default defineConfig({
  testDir: './e2e',
  fullyParallel: true,
  // A retry would hide a defect that comes and goes.
  retries: 0,
  forbidOnly: !!process.env.CI,
  reporter: process.env.CI ? 'line' : 'list',
  use: { trace: 'retain-on-failure' },
  projects: [
    { name: 'chromium', use: { ...devices['Desktop Chrome'] } },
    { name: 'firefox', use: { ...devices['Desktop Firefox'] } },
  ],
})
