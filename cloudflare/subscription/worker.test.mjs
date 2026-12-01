import test from 'node:test';
import assert from 'node:assert/strict';
import worker, { handle, digest } from './worker.mjs';

const read = 'r'.repeat(43), write = 'w'.repeat(43);
const main = 'vless://main@server.example.com:443?security=reality&pbk=abc#US';
const reserve = 'vless://backup@backup.example.com:443?security=reality&pbk=def#KR';
async function environment() {
  let data = null;
  return { READ_TOKEN_HASH: await digest(read), WRITE_TOKEN_HASH: await digest(write),
    POOL: { get: async () => data === null ? null : { json: async () => JSON.parse(data) }, put: async (_, text) => { data = text; } } };
}
function upload(configs, token = write, at = 1000) {
  return new Request('https://test.example.com/api/snapshot', { method: 'PUT', headers: { Authorization: 'Bearer ' + token },
    body: JSON.stringify({ version: 1, published_at: at, configs }) });
}
const entries = [{ uri: reserve, role: 'reserve', checked_at: 999 }, { uri: main, role: 'main', checked_at: 1000 }];

test('unauthorized reads and writes disclose no list; read token cannot write', async () => {
  const env = await environment();
  for (const path of ['/', '/current.json', '/s/' + 'x'.repeat(43)]) assert.equal((await handle(new Request('https://test.example.com' + path), env, 1000)).status, 404);
  assert.equal((await handle(upload(entries, read), env, 1000)).status, 404);
  assert.equal((await handle(upload(entries), env, 1000)).status, 200);
  assert.equal((await handle(new Request('https://test.example.com/s/' + write), env, 1000)).status, 404);
});
test('main is first, exact URI strings survive and updates are immediately visible through R2', async () => {
  const env = await environment();
  await handle(upload(entries), env, 1000);
  const url = 'https://test.example.com/s/' + read;
  const first = await handle(new Request(url), env, 1001);
  assert.equal(await first.text(), main + '\n' + reserve + '\n');
  assert.match(first.headers.get('Cache-Control'), /no-store/);
  await handle(upload([{ uri: reserve, role: 'main', checked_at: 1002 }], write, 1002), env, 1002);
  assert.equal(await (await handle(new Request(url), env, 1003)).text(), reserve + '\n');
  assert.equal(Buffer.from(await (await handle(new Request(url + '?format=base64'), env, 1003)).text(), 'base64').toString(), reserve + '\n');
});
test('stale snapshots and loss of all channels stop serving old configurations', async () => {
  const env = await environment(); const url = 'https://test.example.com/s/' + read;
  await handle(upload(entries), env, 1000);
  assert.equal((await handle(new Request(url), env, 1181)).status, 503);
  await handle(upload([], write, 1181), env, 1181);
  assert.equal((await handle(new Request(url), env, 1181)).status, 503);
});
test('only VLESS + Reality is accepted, with valid timestamps and bounded body', async () => {
  const env = await environment();
  for (const uri of ['vless://id@127.0.0.1:11080?security=none', main + '\n' + reserve]) {
    assert.equal((await handle(upload([{ uri, role: 'main', checked_at: 1000 }]), env, 1000)).status, 400);
  }
  assert.equal((await handle(upload([{ uri: main, role: 'main', checked_at: 500 }]), env, 1000)).status, 400);
  assert.equal((await handle(upload(entries, write, 500), env, 1000)).status, 400);
  assert.equal((await handle(upload([null]), env, 1000)).status,400);
  assert.equal((await handle(new Request('https://test.example.com/api/snapshot',{method:'PUT',headers:{Authorization:'Bearer '+write},body:'null'}),env,1000)).status,400);
  const request = new Request('https://test.example.com/api/snapshot', { method: 'PUT', headers: { Authorization: 'Bearer ' + write }, body: 'x'.repeat(131073) });
  assert.equal((await handle(request, env, 1000)).status, 400);
});
test('KV fallback stays private and still checks observation freshness', async () => {
  const env = await environment(); delete env.POOL; let data;
  env.POOL_KV = { put: async (_, value) => { data = value; }, get: async () => data ? JSON.parse(data) : null };
  await handle(upload(entries), env, 1000);
  assert.equal((await handle(new Request('https://test.example.com/s/' + read), env, 1001)).status, 200);
  assert.equal((await handle(new Request('https://test.example.com/s/' + read), env, 1155)).status, 200);
  assert.equal((await handle(new Request('https://test.example.com/s/' + read), env, 1181)).status, 200);
  assert.equal((await handle(new Request('https://test.example.com/s/' + read), env, 1301)).status, 503);
});

test('Cloudflare fetch entrypoint uses wall time rather than execution context', async () => {
  const env = await environment(), now = Date.now() / 1000;
  assert.equal((await worker.fetch(upload([{uri:main,role:'main',checked_at:now}],write,now),env,{})).status,200);
  assert.equal((await worker.fetch(new Request('https://test.example.com/s/'+read),env,{})).status,200);
});

test('KV lease covers two-minute publication gaps and then expires without new writes', async () => {
  const env = await environment(); delete env.POOL; let data; let writes=0; let reads=0;
  env.POOL_KV = {
    put: async (_, value, options) => { writes++; data=value; assert.equal(options.expirationTtl,600); },
    get: async () => { reads++; return JSON.parse(data); },
  };
  const result=await handle(upload([{uri:main,role:'main',checked_at:940}]),env,1000);
  assert.equal((await result.json()).policy_version,2);
  const request=()=>new Request('https://test.example.com/s/'+read);
  assert.equal((await handle(request(),env,1121)).status,200);
  assert.equal((await handle(request(),env,1241)).status,503);
  assert.equal(writes,1);assert.equal(reads,2);
});
