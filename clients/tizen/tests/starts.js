// Starts the built app in a browser, where its C++ part makes a certificate.
// A browser has no sockets, so this is as far as it goes without a TV.
//
//   node starts.js [folder of the app]
'use strict';

const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

let playwright;
try {
  playwright = require('playwright');
} catch {
  playwright = require('playwright-core');
}

const APP = process.argv[2] || path.join(__dirname, '..', 'build', 'app');
const TYPES = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.wasm': 'application/wasm' };

const server = http.createServer((request, response) => {
  const file = path.join(APP, path.basename(request.url.split('?')[0]) || 'index.html');
  // webapis.js comes from the TV
  if (!fs.existsSync(file)) return response.writeHead(404).end();
  response.writeHead(200, {
    'Content-Type': TYPES[path.extname(file)] || 'application/octet-stream',
    // Threads need these
    'Cross-Origin-Opener-Policy': 'same-origin',
    'Cross-Origin-Embedder-Policy': 'require-corp',
  });
  return response.end(fs.readFileSync(file));
});

async function main() {
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  const browser = await playwright.chromium.launch(process.env.CI ? { channel: 'chrome' } : {});
  const page = await browser.newPage();
  page.on('pageerror', (error) => console.error(error.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/index.html`);
  await page.waitForFunction(() => localStorage.identity, null, { timeout: 60000 });
  const { certificate } = await page.evaluate(() => JSON.parse(localStorage.identity));
  if (!certificate.startsWith('-----BEGIN CERTIFICATE-----')) throw new Error('No certificate: ' + certificate);
  console.log('The app starts');
  await browser.close();
  server.close();
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
