// Exercise the WebView2 window from the installed MSI with a private fixture host.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';

const { chromium } = createRequire(new URL('../desktop/package.json', import.meta.url))('playwright-core');
const [exe, data, screenshots] = process.argv.slice(2);
await mkdir(screenshots, { recursive: true });

async function run(scale) {
  const socket = createServer().listen(0, '127.0.0.1');
  await once(socket, 'listening');
  const port = socket.address().port;
  await new Promise(resolve => socket.close(resolve));

  const state = {
    servers: [
      { id: 'one', name: 'Тестовый сервер', address: 'example.com:443', latency: 42 },
      { id: 'two', name: 'Запасной сервер', address: '192.0.2.18:443' },
    ],
    profiles: [{ id: 'home', name: 'Тестовый профиль', recommended: false }],
    selectedServer: 'one', selectedProfile: 'home', enabled: false, busy: false,
    checking: false, auto: false, priority: ['one', 'two'], port: 49956, autostart: false,
    update: { version: '0.1.0', status: '', available: false, busy: false },
    finder: { running: false, phase: '', tested: 0, candidates: 0, found: 0, results: [] },
  };
  const child = spawn(exe, ['--native-bridge', '--page', 'servers'], {
    stdio: ['pipe', 'pipe', 'inherit'], env: {
      ...process.env, WEBVIEW2_USER_DATA_FOLDER: join(data, 'webview-' + scale),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
        `--remote-debugging-address=127.0.0.1 --remote-debugging-port=${port} --force-device-scale-factor=${scale}`,
    },
  });
  const exited = once(child, 'exit');
  const lines = createInterface({ input: child.stdout });
  let finderOptions = { sourceText: '', countries: '', requireUdp: true,
    continuous: true, speedTest: false, publish: false, worker: '', readToken: '', writeToken: '', r2: false };
  lines.on('line', line => {
    const { id, command, payload } = JSON.parse(line);
    if (command === 'action' && payload.type === 'selectServer') state.selectedServer = payload.id;
    if (command === 'action' && payload.type === 'saveFinderOptions') finderOptions = payload.options;
    if (command === 'finderOptions') {
      child.stdin.write(JSON.stringify({ id, result: finderOptions }) + '\n');
      return;
    }
    child.stdin.write(JSON.stringify({ id, result: state }) + '\n');
  });
  let browser;
  try {
    const endpoint = `http://127.0.0.1:${port}`;
    const deadline = Date.now() + 45_000;
    do {
      assert.equal(child.exitCode, null, 'Installed management window exited before the test connected');
      try {
        if ((await fetch(endpoint + '/json/version')).ok) break;
      } catch {}
      await delay(200);
    } while (Date.now() < deadline);
    browser = await chromium.connectOverCDP(endpoint, { timeout: 5000 });
    const ctx = browser.contexts()[0];
    const page = ctx.pages()[0] ?? await ctx.waitForEvent('page', { timeout: 10_000 });
    await page.bringToFront();
    await page.emulateMedia({ colorScheme: scale > 1 ? 'dark' : 'light' });
    await page.getByRole('button', { name: /Выбрать.*Запасной сервер/ }).click();
    await page.waitForFunction(() => document.readyState === 'complete');
    const changed = Date.now() + 5000;
    while (state.selectedServer !== 'two' && Date.now() < changed) await delay(50);
    assert.equal(state.selectedServer, 'two', 'Window should send the selected server to the tray');
    const pages = { servers: 'Серверы', profiles: 'Профили', settings: 'Настройки', finder: 'Параметры поиска' };
    for (const [route, title] of Object.entries(pages)) {
      // This also checks the tray-to-window navigation protocol for a running instance.
      child.stdin.write(JSON.stringify({ event: 'navigate', page: route }) + '\n');
      await page.getByRole('heading', { name: title, exact: true, level: 1 }).waitFor();
      const panel = page.getByRole('complementary', { name: 'Подключение' });
      await panel.waitFor();
      const nav = page.getByRole('tablist', { name: 'Разделы' });
      assert.deepEqual(await nav.getByRole('tab').allTextContents(), ['Серверы', 'Профили', 'Настройки']);
      const left = await nav.boundingBox();
      const right = await panel.boundingBox();
      assert.ok(left && right && right.x >= left.x + left.width - 1, 'Connection panel belongs to the right of the tabs');
      if (route === 'finder') {
        await page.getByRole('textbox', { name: 'Страны выхода' }).fill('DE, NL');
        const savedBy = Date.now() + 5000;
        while (finderOptions.countries !== 'DE, NL' && Date.now() < savedBy) await delay(50);
        assert.equal(finderOptions.countries, 'DE, NL', 'Finder settings should save while typing');
        assert.equal(await page.getByRole('button', { name: 'Сохранить', exact: true }).count(), 0);
      }
      if (route === 'settings') {
        assert.equal(await page.getByRole('group', { name: 'Тема оформления' }).count(), 0);
        assert.equal(await page.getByRole('button', { name: 'Тёмная', exact: true }).count(), 0);
        assert.equal(await page.locator('aside.rail').count(), 0);
      }
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await page.screenshot({ path: join(screenshots, route + '-' + scale + '.png') });
    }
    child.stdin.end();
    const status = await Promise.race([exited, delay(10_000, null, { ref: false })]);
    assert.deepEqual(status, [0, null], 'The window must close cleanly when its tray process exits');
  } finally {
    lines.close();
    if (child.exitCode === null) child.kill();
    await browser?.close();
    await rm(join(data, 'webview-' + scale), { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
}

for (const scale of [1, 1.5]) await run(scale);
