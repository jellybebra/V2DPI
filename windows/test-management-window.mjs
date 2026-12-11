// Exercise the WebView2 window from the installed MSI with a private fixture host.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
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
      { id: 'two', name: '🇩🇪 Запасной сервер DE', address: '192.0.2.18:443' },
    ],
    profiles: [
      { id: 'recommended', name: 'Рекомендуемый профиль', recommended: true },
      { id: 'home', name: 'Тестовый профиль', recommended: false },
    ],
    catalogUpdate: { available: false, busy: false },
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
  // CDP lists hidden pages too. Ignore the untitled WebView2 helper window.
  const visible = () => execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
    `(Get-Process -Id ${child.pid}).MainWindowTitle -eq 'V2DPI'`],
    { windowsHide: true, encoding: 'utf8' }).trim() === 'True';
  const lines = createInterface({ input: child.stdout });
  let firstSnapshot;
  let loadError = scale > 1 ? 'Ошибка загрузки' : null;
  function sendSnapshot(id) {
    const reply = loadError ? { id, error: loadError } : { id, result: state };
    child.stdin.write(JSON.stringify(reply) + '\n');
  }
  let finderOptions = { sourceText: '', countries: '', requireUdp: true,
    continuous: true, speedTest: false, publish: false, worker: '', readToken: '', writeToken: '', r2: false };
  let catalogChecks = 0;
  let appInstalls = 0;
  let newerCatalog = true;
  lines.on('line', line => {
    const { id, command, payload } = JSON.parse(line);
    if (command === 'snapshot') {
      if (firstSnapshot === undefined) firstSnapshot = id;
      else sendSnapshot(id);
      return;
    }
    if (command === 'action' && payload.type === 'checkProfiles') {
      catalogChecks++;
      state.catalogUpdate.available = newerCatalog;
    }
    if (command === 'action' && payload.type === 'refreshProfiles') {
      assert.equal(state.catalogUpdate.available, true);
      newerCatalog = false;
      state.catalogUpdate.available = false;
    }
    if (command === 'action' && payload.type === 'installUpdate') {
      assert.equal(state.update.available, true);
      appInstalls++;
      Object.assign(state.update, { busy: true, phase: 'download', received: 37, total: 100 });
    }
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
    await page.emulateMedia({ colorScheme: scale > 1 ? 'dark' : 'light' });
    while (firstSnapshot === undefined && Date.now() < deadline) await delay(50);
    assert.ok(firstSnapshot, 'The hidden window should request its first snapshot');
    child.stdin.write(JSON.stringify({ event: 'show', page: 'servers' }) + '\n');
    assert.equal(visible(), false, 'Repeated tray clicks must not reveal the loader');
    assert.equal(await page.locator('.loading').count(), 0, 'No loading frame before the first snapshot');
    sendSnapshot(firstSnapshot);
    await page.locator(loadError ? '.loading [role=alert]' : '.management').waitFor();
    const showDeadline = Date.now() + 5000;
    while (!visible()) {
      assert.ok(Date.now() < showDeadline, 'The window must reveal rendered content or a startup error');
      await delay(50);
    }
    await page.bringToFront();
    if (loadError) {
      loadError = null;
      await page.getByRole('button', { name: 'Повторить' }).click();
    }
    await page.getByRole('button', { name: /Выбрать.*Запасной сервер/ }).click();
    await page.waitForFunction(() => document.readyState === 'complete');
    const changed = Date.now() + 5000;
    while (state.selectedServer !== 'two' && Date.now() < changed) await delay(50);
    assert.equal(state.selectedServer, 'two', 'Window should send the selected server to the tray');
    await page.locator('.connection-panel [role=combobox]').first().getByText(state.servers[1].name, { exact: true }).waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const cdp = await ctx.newCDPSession(page);
    await cdp.send('DOM.enable');
    await cdp.send('CSS.enable');
    const { root } = await cdp.send('DOM.getDocument');
    for (const selector of [
      'button[aria-label="Выбрать 🇩🇪 Запасной сервер DE"] [data-slot=item-title]',
      '.connection-panel [role=combobox] [data-slot=select-value]',
    ]) {
      const { nodeId } = await cdp.send('DOM.querySelector', { nodeId: root.nodeId, selector });
      const { fonts } = await cdp.send('CSS.getPlatformFontsForNode', { nodeId });
      assert.ok(fonts.some(f => f.isCustomFont && f.postScriptName === 'TwemojiMozilla' && f.glyphCount === 1),
        'WebView2 should render the regional-indicator pair as one bundled flag glyph');
    }
    await cdp.detach();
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
      if (route === 'profiles') {
        const update = page.getByRole('button', { name: 'Обновить рекомендуемые профили', exact: true });
        await update.waitFor();
        const heading = await page.getByRole('heading', { name: 'Рекомендуемые', exact: true }).boundingBox();
        const row = await update.boundingBox();
        const profile = await page.getByRole('button', { name: 'Выбрать Рекомендуемый профиль' }).boundingBox();
        assert.ok(heading && row && profile && heading.y + heading.height <= row.y
          && row.y + row.height <= profile.y, 'The update row belongs above the recommended profiles');
        assert.ok(await update.getByText('Обновить', { exact: true }).isVisible());
        await update.getByText('Доступно обновление профилей').click();
        await update.waitFor({ state: 'hidden' });
        assert.equal(catalogChecks, 1);
        await nav.getByRole('tab', { name: 'Серверы' }).click();
        await nav.getByRole('tab', { name: 'Профили' }).click();
        const deadline = Date.now() + 5000;
        while (catalogChecks === 1 && Date.now() < deadline) await delay(50);
        assert.equal(catalogChecks, 2, 'Each visit should check the catalog');
        assert.equal(await update.count(), 0, 'An up-to-date catalog has no update row');
      }
      if (route === 'finder') {
        await page.getByRole('textbox', { name: 'Страны выхода' }).fill('DE, NL');
        const savedBy = Date.now() + 5000;
        while (finderOptions.countries !== 'DE, NL' && Date.now() < savedBy) await delay(50);
        assert.equal(finderOptions.countries, 'DE, NL', 'Finder settings should save while typing');
        assert.equal(await page.getByRole('button', { name: 'Сохранить', exact: true }).count(), 0);
      }
      if (route === 'settings') {
        await page.locator('footer').getByText('Версия 0.1.0', { exact: true }).waitFor();
        assert.equal(await page.getByRole('heading', { name: 'Обновления', exact: true }).count(), 0);
        assert.equal(await page.getByRole('button', { name: /^(Проверить|Проверить обновления)$/ }).count(), 0);
        assert.equal(await page.getByRole('group', { name: 'Тема оформления' }).count(), 0);
        assert.equal(await page.getByRole('button', { name: 'Тёмная', exact: true }).count(), 0);
        assert.equal(await page.locator('aside.rail').count(), 0);
      }
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await page.screenshot({ path: join(screenshots, route + '-' + scale + '.png') });
    }
    const header = page.locator('.tabs-bar');
    assert.equal(await header.getByRole('button').count(), 0, 'No install or check action without a release');
    Object.assign(state.update, { available: true, nextVersion: '0.1.1' });
    await header.getByRole('button', { name: 'Обновить V2DPI до 0.1.1' }).click();
    const progress = header.getByRole('progressbar', { name: 'Загрузка обновления V2DPI' });
    await progress.waitFor();
    await page.getByRole('tab', { name: 'Настройки' }).click();
    assert.equal(await progress.getAttribute('aria-valuenow'), '37');
    assert.equal(await header.getByRole('button').count(), 0);
    state.update.phase = 'verify';
    await header.getByRole('progressbar', { name: 'Проверка обновления V2DPI' }).waitFor();
    state.update = { version: '0.1.1', available: false, busy: false, status: '' };
    await page.locator('footer').getByText('Версия 0.1.1', { exact: true }).waitFor();
    assert.equal(await header.getByRole('progressbar').count(), 0);
    assert.equal(await header.getByRole('button').count(), 0);
    assert.equal(appInstalls, 1, 'Installation takes one user action');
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
