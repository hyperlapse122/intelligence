// The issuer, the model and the browsers of a test. Nothing here reaches the network.
import assert from 'node:assert/strict';

const encoder = new TextEncoder();
export const base64url = bytes => Buffer.from(bytes).toString('base64url');
export const random = () => base64url(crypto.getRandomValues(new Uint8Array(32)));
const digest = async text => base64url(await crypto.subtle.digest('SHA-256', encoder.encode(text)));

export const TEAM = 'probe-test.cloudflareaccess.com';
export const TENANT = '11111111-2222-4333-8444-555555555555';
export const SCOPE = 'note.use';
const ENTRA = `https://login.microsoftonline.com/${TENANT}`;

/** Signs for Cloudflare Access and for Entra ID, which both publish this one key. */
export async function createIssuer() {
  const rsa = { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' };
  const pair = await crypto.subtle.generateKey(
    { ...rsa, modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]) }, true, ['sign', 'verify']);
  const jwk = { ...await crypto.subtle.exportKey('jwk', pair.publicKey), kid: 'one', alg: 'RS256', use: 'sig' };
  async function token(claims) {
    const now = Math.floor(Date.now() / 1000);
    const part = value => base64url(encoder.encode(JSON.stringify(value)));
    const signed = part({ alg: 'RS256', kid: 'one' }) + '.' + part({ iat: now, nbf: now, exp: now + 3600, ...claims });
    return signed + '.' + base64url(await crypto.subtle.sign(rsa.name, pair.privateKey, encoder.encode(signed)));
  }
  const entra = (aud, oid, more) => token({ iss: ENTRA + '/v2.0', tid: TENANT, aud, oid, sub: 'pairwise', ...more });
  const logins = new Map();
  return {
    access: (aud, sub) => token({ iss: 'https://' + TEAM, aud: [aud], sub, type: 'app' }),
    entraApi: (aud, oid) => entra(aud, oid, { scp: SCOPE }),
    /** A person completes the page behind `location`. Returns the query of the way back. */
    authorize(location, oid) {
      const url = new URL(location), get = name => url.searchParams.get(name);
      assert.equal(url.origin + url.pathname, ENTRA + '/oauth2/v2.0/authorize');
      const code = random();
      logins.set(code, { oid, nonce: get('nonce'), challenge: get('code_challenge'), web: get('client_id'), back: get('redirect_uri') });
      return new URLSearchParams({ code, state: get('state') });
    },
    /** The part of the issuer that the server calls itself. */
    async answer(url, form) {
      if (url === `https://${TEAM}/cdn-cgi/access/certs` || url === ENTRA + '/discovery/v2.0/keys') return { keys: [jwk] };
      assert.equal(url, ENTRA + '/oauth2/v2.0/token');
      const get = name => new URLSearchParams(form).get(name);
      const login = logins.get(get('code'));
      logins.delete(get('code'));
      assert.equal(await digest(get('code_verifier')), login.challenge);
      assert.deepEqual([get('client_id'), get('redirect_uri')], [login.web, login.back]);
      return { token_type: 'Bearer', access_token: 'unused', id_token: await entra(login.web, login.oid, { nonce: login.nonce }) };
    },
  };
}

/** Answers like OpenRouter, with words that come from the request. */
export function createModel() {
  const model = {
    calls: [],
    /** The status of the next answer, when it must fail. */
    fail: undefined,
    answer(body) {
      // A provider that keeps prompts must never get one.
      assert.deepEqual(body.provider, { data_collection: 'deny' });
      const goal = body.messages.at(-1).content;
      model.calls.push(goal);
      const status = model.fail ?? 200;
      model.fail = undefined;
      const message = { role: 'assistant', content: '요약: ' + goal.split('\n').at(-1) };
      return { status, body: { model: body.model, choices: [{ message, finish_reason: 'stop' }], usage: { total_tokens: 5 } } };
    },
  };
  return model;
}
export const ROUTES = JSON.stringify([{
  alias: 'text', tenants: ['*'], tools: [],
  primary: { provider: 'openrouter', model: 'mock', max_tokens: 512 },
  delegate: { provider: 'openrouter', model: 'mock', max_tokens: 512 },
}]);

/** A new signing key of an app: what the app keeps, and the SQL that lets it into the harness. */
export async function register(app) {
  const pair = await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify']);
  const { d, x } = await crypto.subtle.exportKey('jwk', pair.privateKey);
  return {
    secret: d,
    sql: [`INSERT INTO apps (id, routes) VALUES ('${app}', '["text"]')`,
      `INSERT INTO app_keys (app, id, public_key) VALUES ('${app}', 'k1', '${x}')`],
  };
}
/** The settings that both hosts read by the same names. */
export const settings = (app, secret) => ({
  APP_ID: app, ORIGIN: `https://${app}.example.com`, DATA_KEY: random(), FIRST_ADMINISTRATOR: 'ann',
  HARNESS_ENVIRONMENT: 'test', HARNESS_KEY_ID: 'k1', HARNESS_KEY: secret, HARNESS_SEAL: random(), HARNESS_ROUTE: 'text',
});

/** The `Cookie` header of a browser that got this answer. */
export const kept = answer => answer.headers.getSetCookie()
  .filter(cookie => !cookie.includes('Max-Age=0')).map(cookie => cookie.split(';')[0]).join('; ');
