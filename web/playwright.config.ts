import { defineConfig, type PlaywrightTestOptions } from '@playwright/test';

/** What the hub does is the same for each browser, so these tests need only one. */
const once = /@once/;
const desktop: Partial<PlaywrightTestOptions> = { viewport: { width: 1360, height: 860 } };

export default defineConfig({
  testDir: 'tests/browser',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  reporter: 'list',
  projects: [
    // They start first, because one of them waits for a minute.
    { name: 'hub', grep: once, use: { browserName: 'webkit', ...desktop } },
    { name: 'webkit', grepInvert: once, use: { browserName: 'webkit', ...desktop } },
    {
      name: 'iphone',
      grepInvert: once,
      use: {
        browserName: 'webkit',
        viewport: { width: 390, height: 844 },
        deviceScaleFactor: 3,
        isMobile: true,
        hasTouch: true,
      },
    },
    { name: 'chromium', grepInvert: once, use: { browserName: 'chromium', ...desktop } },
  ],
});
