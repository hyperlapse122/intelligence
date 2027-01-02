// Signs app requests without the Rust client, so that a mistake on one side shows up.
const encoder = new TextEncoder();
const base64url = bytes => btoa(String.fromCharCode(...new Uint8Array(bytes)))
  .replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');

/** A new key pair. `secret` is a JWK, so that it can be sent to another runtime. */
export async function createKey() {
  const pair = await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify']);
  return {
    secret: await crypto.subtle.exportKey('jwk', pair.privateKey),
    publicKey: base64url(await crypto.subtle.exportKey('raw', pair.publicKey)),
  };
}

/** `who` holds app, environment, space, routes, keyId and secret. `claims` replaces single claims. */
export async function authorization(who, { method, path, version, body = '' }, claims = {}) {
  const issued = Math.floor(Date.now() / 1000);
  const payload = JSON.stringify({
    app: who.app, environment: who.environment, space: who.space, routes: who.routes,
    method, path, version: version ?? null,
    body_sha256: base64url(await crypto.subtle.digest('SHA-256', encoder.encode(body))),
    request: crypto.randomUUID(), issued, expires: issued + 60, ...claims,
  });
  const signed = 'harness1.' + who.keyId + '.' + base64url(encoder.encode(payload));
  const key = await crypto.subtle.importKey('jwk', who.secret, 'Ed25519', false, ['sign']);
  const signature = await crypto.subtle.sign('Ed25519', key, encoder.encode(signed));
  return 'Bearer ' + signed + '.' + base64url(signature);
}

/** The SQL that an operator runs to let an app in. */
export function registration(app, keyId, publicKey, routes) {
  return `INSERT INTO apps (id, routes) VALUES ('${app}', '${JSON.stringify(routes)}');
INSERT INTO app_keys (app, id, public_key) VALUES ('${app}', '${keyId}', '${publicKey}');`;
}
