const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { test } = require('node:test');
const vm = require('node:vm');

const src = readFileSync(join(__dirname, '../src-tauri/src/lib.rs'), 'utf8');
const validation = src.split('const SESSION_KEEPALIVE_PING_SCRIPT: &str = r#"')[1].split('"#;')[0];
const endpoint = 'https://setup.icloud.com/setup/ws/1/validate';

async function check(status, data, online = true) {
  const window = {};
  window.top = window;
  let url;
  vm.runInNewContext(validation, {
    window, URL, crypto: require('node:crypto'), AbortSignal,
    location: { origin: 'https://www.icloud.com' },
    navigator: { onLine: online },
    performance: { getEntriesByType: () => [
      { name: endpoint + '?clientId=test&requestId=previous' },
      { name: endpoint + '-other' },
    ] },
    fetch: async (href, options) => {
      url = new URL(href);
      assert.equal(options.credentials, 'include');
      assert.equal(options.method, 'POST');
      assert.equal(options.body, undefined);
      return { status, ok: status === 200, json: async () => data };
    },
  });
  await new Promise(setImmediate);
  return { status: window.__icloudValidation, url };
}

test('validation keeps the client and gets a unique request ID', async () => {
  const { status, url } = await check(200, { dsInfo: {}, webservices: {}, isExtendedLogin: true });
  assert.equal(status, 2);
  assert.equal((await check(200, { dsInfo: {}, webservices: {} })).status, 1);
  assert.equal(url.origin + url.pathname, endpoint);
  assert.equal(url.searchParams.get('clientId'), 'test');
  assert.ok(url.searchParams.get('requestId'));
  assert.notEqual(url.searchParams.get('requestId'), 'previous');
});

test('signed-out responses are distinct from network failures', async () => {
  assert.equal((await check(200, { error: true })).status, -2);
  assert.equal((await check(421)).status, -2);
  assert.equal((await check(503)).status, -1);
  assert.deepEqual(await check(0, null, false), { status: -1, url: undefined });
});

const extendedLogin = readFileSync(join(__dirname, '../src-tauri/src/extended-login.js'), 'utf8');
const loginUrl = 'https://setup.icloud.com/setup/ws/1/accountLogin?requestId=1';

async function sent(input, init, hostname = 'www.icloud.com') {
  let call;
  const window = { fetch: async (...args) => { call = args; } };
  vm.runInNewContext(extendedLogin, {
    window, URL, Request,
    location: { protocol: 'https:', hostname, href: `https://${hostname}/notes` },
  });
  await window.fetch(input, init);
  return call;
}

test('sign-in always asks Apple for the extended login', async () => {
  const login = { dsWebAuthToken: 't', accountCountryCode: 'USA', extended_login: false, trustToken: 'x' };
  const init = { method: 'POST', credentials: 'include', body: JSON.stringify(login) };
  // Apple's app passes a Request. Cover the plain (url, init) form as well.
  for (const args of [[new Request(loginUrl, init)], [loginUrl, init]]) {
    const [request] = await sent(...args);
    assert.equal(request.url, loginUrl);
    assert.equal(request.method, 'POST');
    assert.equal(request.credentials, 'include');
    assert.deepEqual(await request.json(), { ...login, extended_login: true });
  }
});

test('other requests and hosts are left alone', async () => {
  const init = { method: 'POST', body: '{"dsWebAuthToken":"t","extended_login":false}' };
  for (const url of [endpoint, 'https://setup.icloud.com.example/setup/ws/1/accountLogin']) {
    assert.deepEqual(await sent(url, init), [url, init]);
  }
  assert.deepEqual(await sent(loginUrl, init, 'idmsa.apple.com'), [loginUrl, init]);
  // Requests without a sign-in token, or with an unexpected body, pass through.
  for (const body of ['{"extended_login":false}', 'not json', 'null']) {
    const [request] = await sent(loginUrl, { method: 'POST', body });
    assert.equal(await request.text(), body);
  }
});
