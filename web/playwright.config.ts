import { defineConfig } from '@playwright/test';

export default defineConfig({
  testDir: 'tests/browser',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  reporter: 'list',
  projects: [
    { name: 'webkit', use: { browserName: 'webkit', viewport: { width: 1360, height: 860 } } },
    {
      name: 'iphone',
      use: {
        browserName: 'webkit',
        viewport: { width: 390, height: 844 },
        deviceScaleFactor: 3,
        isMobile: true,
        hasTouch: true,
      },
    },
    { name: 'chromium', use: { browserName: 'chromium', viewport: { width: 1360, height: 860 } } },
  ],
});
