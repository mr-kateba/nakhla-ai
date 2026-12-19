// Closes a test instance of Nakhla AI gracefully over its DevTools port (the app then stops its
// own engines). Usage: node scripts/close-test-app.js [port]
const { chromium } = require('playwright-core');
(async () => {
  const port = process.argv[2] || 9341;
  const b = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
  const page = b.contexts()[0].pages()[0];
  await page.evaluate(() => window.__TAURI__.window.getCurrentWindow().close()).catch(() => {});
  await new Promise((r) => setTimeout(r, 3000));
  await b.close().catch(() => {});
  console.log('closed');
})().catch((e) => console.log('error', e.message));
