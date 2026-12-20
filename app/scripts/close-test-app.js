// Closes a test instance of Nakhla AI gracefully over its DevTools port (the app then stops its
// own engines). Usage: node scripts/close-test-app.js <port>   (or NAKHLA_AI_CDP_PORT)
// The port is required: copies of the repo run their own test apps side by side, and closing on a
// shared default port closes another run's app in the middle of its steps.
const { chromium } = require('playwright-core');
(async () => {
  const port = process.argv[2] || process.env.NAKHLA_AI_CDP_PORT;
  if (!port) {
    console.log('usage: node scripts/close-test-app.js <port>');
    process.exit(2);
  }
  const b = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
  const page = b.contexts()[0].pages()[0];
  await page.evaluate(() => window.__TAURI__.window.getCurrentWindow().close()).catch(() => {});
  await new Promise((r) => setTimeout(r, 3000));
  await b.close().catch(() => {});
  console.log('closed');
})().catch((e) => console.log('error', e.message));
