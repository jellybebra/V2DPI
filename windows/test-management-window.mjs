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
      { id: 'recommended', name: 'Встроенный профиль', recommended: true },
      { id: 'home', name: 'Тестовый профиль', recommended: false },
    ],
    routes: { youtube: 'zapret', discord: 'zapret', telegram: 'ws', telegramFallback: 'warp', meta: 'zapret', twitter: 'zapret',
      rkn: { withZapret: 'zapret', withoutZapret: 'warp' }, ru: 'direct', remaining: 'direct' },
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
  let readyAttempts = 0;
  const readyAfter = scale > 1 ? 2 : 1;
  let deferredSnapshots;
  let loadError = scale > 1 ? 'Ошибка загрузки' : null;
  function sendSnapshot(id) {
    const reply = loadError ? { id, error: loadError } : { id, result: state };
    child.stdin.write(JSON.stringify(reply) + '\n');
  }
  let finderOptions = { sourceText: '', countries: '', requireUdp: true,
    continuous: true, speedTest: false, publish: false, worker: '', readToken: '', writeToken: '', r2: false };
  let holdFinderSaves = false;
  let pendingSave;
  async function nextSave() {
    const deadline = Date.now() + 5000;
    while (!pendingSave && child.exitCode === null && Date.now() < deadline) await delay(50);
    assert.ok(pendingSave, 'The current Finder draft must be saved');
    const save = pendingSave;
    pendingSave = undefined;
    return save;
  }
  const protonChecks = [];
  let catalogChecks = 0;
  let appInstalls = 0;
  let newerCatalog = true;
  lines.on('line', line => {
    const { id, command, payload } = JSON.parse(line);
    if (command === 'windowReady') {
      const reply = ++readyAttempts < readyAfter ? { id, error: 'Ошибка показа окна' } : { id, result: null };
      child.stdin.write(JSON.stringify(reply) + '\n');
      return;
    }
    if (command === 'snapshot') {
      if (firstSnapshot === undefined) firstSnapshot = id;
      else if (deferredSnapshots) deferredSnapshots.push(id);
      else sendSnapshot(id);
      return;
    }
    if (command === 'probeProton') {
      assert.equal(payload.hop, 'warp');
      assert.ok(payload.selection.source.includes('US-FREE#7'));
      protonChecks.push(payload.selection.server?.name ?? 'US-FREE#7');
      child.stdin.write(JSON.stringify({ id, result: { metric: { country: 'US', ms: 853 } } }) + '\n');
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
    if (command === 'action' && payload.type === 'selectProfile') state.selectedProfile = payload.id;
    if (command === 'action' && payload.type === 'configureProfile') {
      state.routes = payload.routes;
      if (payload.proton) state.proton = { original: 'US-FREE#7', selected: payload.proton.server?.name };
      if (payload.removeProton) state.proton = null;
    }
    if (command === 'action' && payload.type === 'selectServer') {
      state.selectedServer = payload.id;
      state.auto = false;
    }
    if (command === 'action' && payload.type === 'setAuto') {
      state.auto = payload.enabled;
      state.selectedServer = null;
    }
    if (command === 'action' && payload.type === 'setPriority') state.priority = payload.ids;
    if (command === 'action' && payload.type === 'startFinder') {
      Object.assign(state.finder, { running: true, phase: 'Проверка', candidates: 2, tested: 1 });
    }
    if (command === 'action' && payload.type === 'stopFinder') {
      Object.assign(state.finder, { running: false, phase: 'Поиск остановлен' });
    }
    if (command === 'action' && payload.type === 'saveFinderOptions') {
      if (holdFinderSaves) {
        assert.equal(pendingSave, undefined);
        pendingSave = { id, options: payload.options };
        return;
      }
      finderOptions = payload.options;
    }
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
    assert.equal(readyAttempts, 0, 'Requesting a snapshot must not disarm the tray startup timeout');
    assert.equal(await page.locator('.loading').count(), 0, 'No loading frame before the first snapshot');
    sendSnapshot(firstSnapshot);
    await page.locator(loadError ? '.loading [role=alert]' : '.management').waitFor();
    const showDeadline = Date.now() + 5000;
    while (!visible()) {
      assert.ok(Date.now() < showDeadline, 'The window must reveal rendered content or a startup error');
      await delay(50);
    }
    while (readyAttempts < readyAfter && Date.now() < showDeadline) await delay(50);
    assert.equal(readyAttempts, readyAfter, 'An unsuccessful window_ready must be retried');
    await page.bringToFront();
    if (loadError) {
      // A periodic snapshot can otherwise remove the retry button while
      // Playwright is checking its stability. Let the click clear the error.
      deferredSnapshots = [];
      await page.getByRole('button', { name: 'Повторить' }).click();
      await page.locator('.loading [role=alert]').waitFor({ state: 'hidden' });
      loadError = null;
      for (const id of deferredSnapshots) sendSnapshot(id);
      deferredSnapshots = undefined;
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
    const pages = { servers: 'Серверы', profiles: 'Профили', settings: 'Настройки' };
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
      if (route === 'servers') {
        const manual = page.getByRole('heading', { name: 'Мои серверы' });
        await manual.waitFor();
        assert.equal(await page.getByRole('button', { name: 'Проверить все', exact: true }).count(), 0);
        assert.ok(await page.getByRole('button', { name: 'Проверить мои серверы' }).isVisible());
        const servers = state.servers;
        state.servers = servers.map(server => ({ ...server, group: 'example.com', groupId: 'feed' }));
        await page.getByRole('heading', { name: 'example.com' }).waitFor();
        assert.ok(await page.getByRole('button', { name: 'Проверить серверы подписки example.com' }).isVisible());
        assert.equal(await manual.count(), 0, 'Hide the entire empty manual group');
        state.servers = servers;
        await manual.waitFor();

        const server = panel.getByRole('combobox', { name: 'Сервер', exact: true });
        const order = panel.getByRole('button', { name: 'Порядок серверов' });
        assert.equal(await order.count(), 0);
        const manualBounds = await server.boundingBox();
        state.enabled = true;
        state.needsVless = true;
        await server.click();
        await page.getByRole('option', { name: 'Автопереключение' }).click();
        await panel.getByText('Ожидание сервера').waitFor();
        await order.waitFor();
        const serverBounds = await server.boundingBox();
        const caption = await panel.getByText('Сервер', { exact: true }).boundingBox();
        const orderBounds = await order.boundingBox();
        assert.ok(Math.abs(serverBounds.y - manualBounds.y) <= 1, 'Switching modes keeps the selector in place');
        assert.ok(
          caption.x + caption.width < orderBounds.x
            && Math.abs(caption.y + caption.height / 2 - orderBounds.y - orderBounds.height / 2) <= 1
            && orderBounds.y + orderBounds.height < serverBounds.y
            && Math.abs(orderBounds.x + orderBounds.width - serverBounds.x - serverBounds.width) <= 1,
          'Priority belongs to the right of the server label, aligned to the edge of the selector',
        );
        assert.equal(await page.getByText(/^(Основной|Резерв \d+)$/).count(), 0);
        const active = server.getByRole('status', { name: 'Активный сервер' });
        // The connected server can differ from the first one in the priority list.
        state.selectedServer = 'two';
        await active.getByText(servers[1].name).waitFor();
        await server.getByText(/^Авто/).waitFor();
        await page.screenshot({ path: join(screenshots, 'auto-' + scale + '.png') });
        state.selectedServer = 'one';
        await active.getByText(servers[0].name).waitFor();
        await order.click();
        const priority = page.getByRole('dialog', { name: 'Порядок автопереключения' });
        await priority.getByRole('button', { name: 'Ниже' }).first().click();
        await priority.getByRole('button', { name: 'Сохранить' }).click();
        await priority.waitFor({ state: 'hidden' });
        assert.deepEqual(state.priority, ['two', 'one']);
        await order.and(page.locator(':focus')).waitFor();
        state.enabled = false;
        await active.waitFor({ state: 'hidden' });
        assert.equal(await server.innerText(), 'Автопереключение');
        assert.ok(await order.isVisible());
        await server.click();
        await page.getByRole('option', { name: servers[1].name }).click();
        await order.waitFor({ state: 'hidden' });

        await page.getByRole('button', { name: 'Свернуть Мои серверы' }).click();
        const collapseSearch = page.getByRole('button', { name: 'Свернуть Бесплатные серверы' });
        assert.equal(await collapseSearch.count(), 0, 'No disclosure control for an empty search');
        await page.getByRole('button', { name: 'Найти серверы' }).click();
        await collapseSearch.waitFor();
        await page.getByRole('progressbar', { name: 'Проверено серверов' }).waitFor();
        const stop = page.getByRole('button', { name: 'Остановить поиск' });
        await stop.waitFor();
        await page.getByRole('button', { name: 'Параметры поиска' }).click();
        const finder = page.getByRole('dialog', { name: 'Параметры поиска' });
        await finder.waitFor();
        assert.ok(await finder.getByRole('textbox', { name: 'Страны выхода' }).isDisabled());
        await page.keyboard.press('Escape');
        await finder.waitFor({ state: 'hidden' });
        await page.getByRole('button', { name: 'Развернуть Мои серверы' }).click();
        await stop.click();
        await page.getByRole('button', { name: 'Найти серверы' }).waitFor();
      }
      if (route === 'profiles') {
        const update = page.getByRole('button', { name: 'Обновить правила', exact: true });
        await update.waitFor();
        const heading = await page.getByRole('heading', { name: 'Встроенный профиль', exact: true }).boundingBox();
        const row = await update.boundingBox();
        assert.equal(await page.getByRole('combobox', { name: 'Режим' }).count(), 0);
        const selector = name => page.getByRole('combobox', { name, exact: true });
        const value = label => selector(label).locator('[data-slot=select-value]');
        const option = name => page.getByRole('option', { name, exact: true });
        const choose = async (label, name, opensDialog = false) => {
          const menu = selector(label);
          await menu.click();
          await option(name).click();
          if (!opensDialog) await value(label).filter({ hasText: name }).waitFor();
        };
        const profile = await selector('YouTube').boundingBox();
        assert.ok(heading && row && profile && heading.y + heading.height <= row.y
          && row.y + row.height <= profile.y, 'The update row belongs above the built-in routes');
        assert.ok(await update.getByText('Обновить', { exact: true }).isVisible());
        await update.getByText('Доступно обновление правил').click();
        await update.waitFor({ state: 'hidden' });
        assert.equal(catalogChecks, 1);
        const supported = 'Доступное через zapret (РКН)';
        const tunnel = 'Недоступное через zapret (РКН)';
        assert.equal(await page.getByText('Заблокировано РКН', { exact: true }).count(), 0);
        assert.equal(await page.getByRole('combobox', { name: /\(РКН\)$/ }).count(), 2);
        assert.equal(await page.locator('.route-row .route-label svg').count(), 12);
        assert.equal(await page.locator('.route-row').getByRole('combobox').count(), 12);
        for (const label of [supported, tunnel, 'Требуется зарубежный IP']) {
          assert.equal(await selector(label).locator('.route-label').innerText(), label);
        }
        for (const label of ['YouTube', supported, tunnel]) {
          assert.ok(await selector(label).isDisabled(), 'Personal profile stays independent');
        }
        await page.getByRole('button', { name: 'Выбрать', exact: true }).click();
        await selector(supported).hover();
        assert.ok(await selector(supported).evaluate(trigger => {
          const row = trigger.parentElement.getBoundingClientRect();
          const hover = trigger.getBoundingClientRect();
          return hover.left === row.left && hover.right === row.right && getComputedStyle(trigger).borderRadius === '0px';
        }), 'The highlighted row must align with its divider');
        await choose('YouTube', 'VLESS');
        const reserve = selector('Резерв Telegram');
        assert.equal(await value('Резерв Telegram').innerText(), 'WARP');
        await reserve.click();
        await option('VLESS').waitFor();
        assert.deepEqual(await page.getByRole('option').allTextContents(), ['WARP', 'VLESS']);
        await option('VLESS').click();
        await reserve.getByText('VLESS', { exact: true }).waitFor();
        assert.equal(state.routes.telegramFallback, 'vless');
        await choose('Telegram', 'WARP');
        await reserve.waitFor({ state: 'hidden' });
        await choose('Telegram', 'WebSocket');
        await reserve.getByText('VLESS', { exact: true }).waitFor();
        await choose('Резерв Telegram', 'WARP');
        assert.equal(state.routes.telegramFallback, 'warp');
        await choose(tunnel, 'VLESS');
        assert.equal(await value('Резерв Telegram').innerText(), 'WARP');
        await choose(tunnel, 'WARP');
        const picker = panel.getByRole('button', { name: 'Сервер Proton VPN' });
        assert.equal(await picker.count(), 0);
        await choose('ChatGPT', 'Proton VPN', true);
        const dialog = page.getByRole('dialog');
        await dialog.getByRole('heading', { name: 'Proton VPN' }).waitFor();
        await dialog.getByRole('button', { name: 'Отмена', exact: true }).click();
        await dialog.waitFor({ state: 'hidden' });
        assert.equal(await value('ChatGPT').innerText(), 'VLESS');
        await choose('ChatGPT', 'Proton VPN', true);
        assert.equal(await dialog.getByRole('textbox').count(), 0);
        assert.equal(await dialog.getByRole('checkbox').count(), 0);
        assert.equal(await dialog.getByRole('link', {name: /Скачать .conf/}).getAttribute('href'), 'https://account.protonvpn.com/downloads');
        await dialog.locator('input[type=file]').setInputFiles({
          name: 'test.conf', mimeType: 'text/plain', buffer: Buffer.from('[Interface]\n[Peer]\n# US-FREE#7'),
        });
        const us = dialog.getByRole('radio', { name: /US-FREE#7(?![0-9])/ });
        assert.ok((await us.innerText()).includes('🇺🇸'));
        await dialog.getByRole('button', { name: 'Проверить US-FREE#7', exact: true }).click();
        await us.getByText('853 мс').waitFor();
        assert.deepEqual(protonChecks.splice(0), ['US-FREE#7']);
        const checkAll = dialog.getByRole('button', { name: 'Проверить все', exact: true });
        await checkAll.click();
        await checkAll.waitFor();
        const serverNames = await dialog.getByRole('button', { name: /^Проверить US-/ }).evaluateAll(
          buttons => buttons.map(button => button.getAttribute('aria-label').replace('Проверить ', '')));
        assert.deepEqual(protonChecks.sort(), serverNames.sort(), 'Check every US server including the one just tested');
        await dialog.getByRole('button', { name: 'Подключить', exact: true }).click();
        await dialog.waitFor({ state: 'hidden' });
        await picker.waitFor();
        assert.equal(await value('ChatGPT').innerText(), 'Proton VPN');
        assert.equal(await selector('Proton VPN').count(), 0);
        await choose('Discord', 'Proton VPN');
        await choose('ChatGPT', 'VLESS');
        assert.ok(await picker.isVisible());
        assert.equal(state.routes.wireguardVia, 'warp');
        assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth
          && document.documentElement.scrollHeight <= innerHeight), 'The window itself must not scroll');
        await page.screenshot({ path: join(screenshots, 'proton-' + scale + '.png') });
        await picker.click();
        await page.getByRole('menuitem', { name: /US-FREE#7(?![0-9])/ }).waitFor();
        await page.keyboard.press('Escape');
        await choose('Discord', 'zapret');
        await picker.waitFor({state:'hidden'});
        await choose('ChatGPT', 'Proton VPN');
        await picker.waitFor();
        assert.equal(await dialog.count(), 0);
        await choose('ChatGPT', 'VLESS');
        await picker.waitFor({state:'hidden'});
        const savedServers = state.servers;
        state.servers = [];
        state.selectedServer = null;
        await panel.getByRole('button', { name: 'Добавить сервер' }).waitFor();
        for (const label of ['Резерв Telegram', supported, tunnel]) {
          await selector(label).click();
          await option('VLESS').waitFor();
          assert.ok(await option('VLESS').isDisabled());
          assert.ok(await option('WARP').isEnabled());
          await page.keyboard.press('Escape');
          await page.getByRole('listbox').waitFor({ state: 'hidden' });
        }
        await choose('ChatGPT', 'Proton VPN');
        await picker.waitFor();
        assert.equal(await selector('Proton VPN').count(), 0);
        await choose('YouTube', 'Proton VPN');
        assert.equal(state.routes.youtube, 'proton');
        assert.equal(state.routes.wireguardVia, 'warp');
        state.servers = savedServers;
        state.selectedServer = 'two';
        await panel.getByRole('combobox', { name: 'Сервер VLESS' }).waitFor();
        await choose('YouTube', 'VLESS');
        await choose('ChatGPT', 'VLESS');
        assert.equal(await value('Требуется зарубежный IP').innerText(), 'VLESS');
        assert.equal(await page.getByText(/Claude, Gemini, Notion/).count(), 0);
        await choose('Discord', 'WARP');
        assert.equal(await value(supported).innerText(), 'zapret');
        assert.equal(await value(tunnel).innerText(), 'WARP');
        await selector(tunnel).click();
        await option('Без правила').waitFor();
        assert.equal(await option('zapret').count(), 0);
        await option('VLESS').click();
        await selector(tunnel).getByText('VLESS', { exact: true }).waitFor();
        await choose(supported, 'WARP');
        assert.deepEqual(state.routes.rkn, { withZapret: 'warp', withoutZapret: 'vless' });
        await choose(tunnel, 'WARP');
        await selector(supported).focus();
        await page.keyboard.press('Enter');
        await option('WARP').and(page.locator(':focus')).waitFor();
        await page.keyboard.press('ArrowUp');
        await option('zapret').and(page.locator(':focus')).waitFor();
        await page.keyboard.press('Enter');
        await selector(supported).getByText('zapret', { exact: true }).waitFor();
        await selector(supported).and(page.locator(':focus')).waitFor();
        assert.equal(await value(tunnel).innerText(), 'WARP');
        const ru = selector('Трафик РФ');
        const rest = selector('Остальной трафик');
        assert.ok((await selector(supported).boundingBox()).y < (await selector(tunnel).boundingBox()).y);
        assert.ok((await selector(tunnel).boundingBox()).y < (await ru.boundingBox()).y);
        assert.ok((await ru.boundingBox()).y < (await rest.boundingBox()).y);
        assert.equal(await page.locator('.profile-routes > :last-child').getByRole('combobox', { name: 'Остальной трафик' }).count(), 1);
        assert.equal(await value('Остальной трафик').innerText(), 'Напрямую');
        assert.equal(await value('Трафик РФ').innerText(), 'Напрямую');
        await choose('Трафик РФ', 'WARP');
        assert.equal(await value('Остальной трафик').innerText(), 'Напрямую');
        await choose('Instagram', 'WARP');
        assert.deepEqual(state.routes, { youtube: 'vless', discord: 'warp', telegram: 'ws', telegramFallback: 'warp',
          meta: 'warp', twitter: 'zapret',
          rkn: { withZapret: 'zapret', withoutZapret: 'warp' }, ru: 'warp', remaining: 'direct' });
        assert.equal(await page.getByRole('button', { name: 'Действия со встроенным профилем' }).count(), 1);
        await nav.getByRole('tab', { name: 'Серверы' }).click();
        await nav.getByRole('tab', { name: 'Профили' }).click();
        const deadline = Date.now() + 5000;
        while (catalogChecks === 1 && Date.now() < deadline) await delay(50);
        assert.equal(catalogChecks, 2, 'Each visit should check the catalog');
        assert.equal(await update.count(), 0, 'An up-to-date catalog has no update row');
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
    child.stdin.write(JSON.stringify({ event: 'navigate', page: 'finder' }) + '\n');
    const finder = page.getByRole('dialog', { name: 'Параметры поиска', exact: true });
    await finder.waitFor();
    assert.ok(await page.locator('.page-servers').isVisible(), 'The server list remains behind the dialog');
    await finder.getByRole('textbox', { name: 'Страны выхода' }).fill('DE, NL');
    const savedBy = Date.now() + 5000;
    while (finderOptions.countries !== 'DE, NL' && Date.now() < savedBy) await delay(50);
    assert.equal(finderOptions.countries, 'DE, NL', 'Finder settings should save while typing');
    assert.equal(await finder.getByRole('button', { name: 'Сохранить', exact: true }).count(), 0);
    await page.screenshot({ path: join(screenshots, 'finder-' + scale + '.png') });
    const done = finder.getByRole('button', { name: 'Готово' });
    const search = page.getByRole('button', { name: 'Найти серверы' });
    holdFinderSaves = true;
    await finder.getByRole('textbox', { name: 'Страны выхода' }).fill('DE, IT');
    const failed = await nextSave();
    child.stdin.write(JSON.stringify({ id: failed.id, error: 'Ошибка сохранения' }) + '\n');
    await finder.getByText('Ошибка сохранения').waitFor();
    assert.ok(await done.isDisabled());
    await page.keyboard.press('Escape');
    await finder.waitFor({ state: 'hidden' });
    assert.ok(await search.isDisabled());
    await page.getByRole('button', { name: 'Параметры поиска' }).click();
    await finder.getByText('Ошибка сохранения').waitFor();
    holdFinderSaves = false;
    await finder.getByRole('button', { name: 'Повторить' }).click();
    await done.click();
    await finder.waitFor({ state: 'hidden' });
    await search.and(page.locator(':enabled')).waitFor();
    assert.equal(finderOptions.countries, 'DE, IT');
    const header = page.locator('.tabs-bar');
    assert.equal(await header.getByRole('button').count(), 0, 'No install or check action without a release');
    await page.getByRole('separator', { name: 'Ширина левой панели' }).press('Home');
    const panelFits = () => page.locator('.left-panel').evaluate(panel => panel.scrollWidth <= panel.clientWidth);
    Object.assign(state.update, { available: true, nextVersion: '0.1.1' });
    await header.getByRole('button', { name: 'Обновить V2DPI до 0.1.1' }).click();
    const progress = header.getByRole('progressbar', { name: 'Загрузка обновления V2DPI' });
    await progress.waitFor();
    assert.ok(await panelFits(), 'Download progress must fit the narrowest panel');
    await page.getByRole('tab', { name: 'Настройки' }).click();
    assert.equal(await progress.getAttribute('aria-valuenow'), '37');
    assert.equal(await header.getByRole('button').count(), 0);
    state.update.phase = 'verify';
    await header.getByRole('progressbar', { name: 'Проверка обновления V2DPI' }).waitFor();
    assert.ok(await panelFits(), 'Update phase labels must fit the narrowest panel');
    state.update = { version: '0.1.1', available: false, busy: false, status: '' };
    await page.locator('footer').getByText('Версия 0.1.1', { exact: true }).waitFor();
    assert.equal(await header.getByRole('progressbar').count(), 0);
    assert.equal(await header.getByRole('button').count(), 0);
    assert.equal(appInstalls, 1, 'Installation takes one user action');
    if (scale === 1) {
      child.stdin.end();
    } else {
      const requestClose = () => execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
        `if (!(Get-Process -Id ${child.pid}).CloseMainWindow()) { throw 'Cannot request close' }`],
        { windowsHide: true });
      child.stdin.write(JSON.stringify({ event: 'navigate', page: 'finder' }) + '\n');
      const countries = page.getByRole('textbox', { name: 'Страны выхода' });
      holdFinderSaves = true;
      await countries.fill('DE');
      const first = await nextSave();
      assert.equal(first.options.countries, 'DE');
      await countries.fill('DE, IT');
      requestClose();
      await countries.and(page.locator(':disabled')).waitFor();
      assert.equal(pendingSave, undefined, 'Finder saves must be serialized');
      sendSnapshot(first.id);
      const latest = await nextSave();
      assert.equal(latest.options.countries, 'DE, IT');
      child.stdin.write(JSON.stringify({ id: latest.id, error: 'Ошибка сохранения' }) + '\n');
      const dialog = page.getByRole('dialog', { name: 'Параметры поиска не сохранены' });
      await dialog.getByRole('button', { name: 'Вернуться' }).click();
      assert.equal(await countries.inputValue(), 'DE, IT', 'Cancelling close must retain the draft');
      await countries.fill('DE, IT, NL');
      requestClose();
      const last = await nextSave();
      assert.equal(last.options.countries, 'DE, IT, NL');
      await countries.and(page.locator(':disabled')).waitFor();
      sendSnapshot(last.id);
    }
    const status = await Promise.race([exited, delay(10_000, null, { ref: false })]);
    assert.deepEqual(status, [0, null], 'The window must close cleanly');
  } finally {
    lines.close();
    if (child.exitCode === null) child.kill();
    await browser?.close();
    await rm(join(data, 'webview-' + scale), { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
}

for (const scale of [1, 1.5]) await run(scale);
