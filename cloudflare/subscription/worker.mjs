const KEY = 'current.json';
const MAX_BODY = 131072;
const headers = {
  'Cache-Control': 'no-store, private, max-age=0',
  'X-Content-Type-Options': 'nosniff',
  'Referrer-Policy': 'no-referrer',
  'X-Robots-Tag': 'noindex, nofollow, noarchive',
};

export async function digest(value) {
  const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value));
  return Array.from(new Uint8Array(bytes), b => b.toString(16).padStart(2, '0')).join('');
}

async function authorized(token, expected) {
  if (!/^[a-f0-9]{64}$/.test(expected || '') || typeof token !== 'string' || token.length > 256) return false;
  const actual = await digest(token);
  let difference = 0;
  for (let i = 0; i < 64; i++) difference |= actual.charCodeAt(i) ^ expected.charCodeAt(i);
  return difference === 0;
}

function response(body, status = 200, extra = {}) {
  return new Response(body, { status, headers: { ...headers, 'Content-Type': 'text/plain; charset=utf-8', ...extra } });
}

function validUri(value) {
  if (typeof value !== 'string' || value.length > 8192 || /[\r\n]/.test(value)) return false;
  try {
    const u = new URL(value);
    return u.protocol === 'vless:' && !!u.username && !!u.hostname && Number(u.port) > 0 &&
      Number(u.port) <= 65535 && u.searchParams.get('security') === 'reality' && !!u.searchParams.get('pbk');
  } catch { return false; }
}

async function readBody(request) {
  if (Number(request.headers.get('Content-Length')) > MAX_BODY) throw new Error('size');
  const reader = request.body?.getReader();
  if (!reader) throw new Error('body');
  const parts = []; let length = 0;
  while (true) {
    const { value, done } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > MAX_BODY) { await reader.cancel(); throw new Error('size'); }
    parts.push(value);
  }
  const bytes = new Uint8Array(length); let offset = 0;
  for (const part of parts) { bytes.set(part, offset); offset += part.length; }
  return JSON.parse(new TextDecoder().decode(bytes));
}

async function load(env) {
  if (env.POOL) { const object = await env.POOL.get(KEY); return object ? object.json() : null; }
  if (env.POOL_KV) return env.POOL_KV.get(KEY, { type: 'json', cacheTtl: 30 });
  throw new Error('storage');
}

async function store(env, value) {
  const text = JSON.stringify(value);
  if (env.POOL) return env.POOL.put(KEY, text, { httpMetadata: { contentType: 'application/json' } });
  if (env.POOL_KV) return env.POOL_KV.put(KEY, text, { expirationTtl: 600 });
  throw new Error('storage');
}

export async function handle(request, env, now = Date.now() / 1000) {
  const url = new URL(request.url);
  if (url.pathname === '/api/snapshot' && request.method === 'PUT') {
    const bearer = request.headers.get('Authorization') || '';
    if (!bearer.startsWith('Bearer ') || !await authorized(bearer.slice(7), env.WRITE_TOKEN_HASH)) return response('Not found', 404);
    let payload;
    try { payload = await readBody(request); } catch { return response('Invalid snapshot', 400); }
    if (!payload || typeof payload !== 'object' || payload.version !== 1 || !Number.isFinite(payload.published_at) ||
      Math.abs(now - payload.published_at) > 120 || !Array.isArray(payload.configs) || payload.configs.length > 31) {
      return response('Invalid snapshot', 400);
    }
    const configs = []; const seen = new Set();
    for (const config of payload.configs) {
      if (!config || typeof config !== 'object' || !validUri(config.uri) || !Number.isFinite(config.checked_at) || config.checked_at > now + 30 ||
        now - config.checked_at > 120 || !['main', 'reserve'].includes(config.role)) return response('Invalid snapshot', 400);
      if (seen.has(config.uri)) continue;
      seen.add(config.uri);
      configs.push({ uri: config.uri, role: config.role, checked_at: config.checked_at });
    }
    if (configs.filter(c => c.role === 'main').length > 1) return response('Invalid snapshot', 400);
    configs.sort((a, b) => Number(b.role === 'main') - Number(a.role === 'main'));
    try { await store(env, { version: 1, published_at: payload.published_at, stored_at: now, configs }); }
    catch { return response('Service unavailable', 503); }
    return response(JSON.stringify({ ok: true, count: configs.length, policy_version: 2,
      max_age: env.POOL ? 120 : 300 }), 200, { 'Content-Type': 'application/json' });
  }
  const match = /^\/s\/([A-Za-z0-9_-]{43})$/.exec(url.pathname);
  if (!match || !['GET', 'HEAD'].includes(request.method) || !await authorized(match[1], env.READ_TOKEN_HASH)) return response('Not found', 404);
  let snapshot;
  try { snapshot = await load(env); } catch { return response('Service unavailable', 503); }
  // A stopped publisher must never make a cached list look like fresh observations.
  const maximumAge = env.POOL ? 120 : 300;
  if (!snapshot || now - snapshot.stored_at > (env.POOL ? 180 : maximumAge)) return response('No fresh configurations', 503);
  const configs = snapshot.configs.filter(c => now - c.checked_at <= maximumAge);
  if (!configs.length) return response('No fresh configurations', 503);
  let text = configs.map(c => c.uri).join('\n') + '\n';
  if (url.searchParams.get('format') === 'base64') {
    text = btoa(Array.from(new TextEncoder().encode(text), b => String.fromCharCode(b)).join(''));
  }
  return response(request.method === 'HEAD' ? null : text, 200, {
    'X-V2DPI-Updated-At': new Date(snapshot.published_at * 1000).toISOString(),
    'Profile-Update-Interval': '1',
  });
}

export default { fetch(request, env) { return handle(request, env); } };
