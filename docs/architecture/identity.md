# Identity

Part of the [target architecture](README.md). App to harness works since PR 04 and sealed runs since PR 05.
People and devices work since PR 08 as the library `platform-identity`. The routes that call it come with PR 12.

| | Personal deployment | Company deployment |
| --- | --- | --- |
| Identity provider | Cloudflare Access Managed OAuth (beta), passkeys, one-time PIN for enrolment and recovery | Microsoft Entra ID |
| Person key | team domain and `sub` | `tid` and `oid` |
| Web | Access at the hostname, assertion checked in Rust | code with PKCE, then ID token checked in Rust |
| Apps | system browser, code with PKCE, `resource` | system browser, code with PKCE, `scope` |

`platform-identity` is a library, and its tables live in the database of each app. A revoked grant and the write it must
stop are then in one commit. It uses `openidconnect` 4.1.1 and `jsonwebtoken` 12. The contract suite runs both providers
as local mocks, on PostgreSQL and in workerd. Real accounts were not used.

Tokens must be signed with RS256 by a published key of the one provider, for the audience of the hostname they came to.
Clocks may differ by 30 seconds. Keys are kept for at most an hour. An unknown key id asks the provider again, at most
once a minute in each process, whatever the provider answers. Requests that come meanwhile wait for the same answer. So a
new key can take a minute to work, and a provider that fails once is asked again after a minute. Tokens with a known key
do not wait and work until that hour is over.

The personal deployment has two Access applications, because the token of an app and a browser sign-in look the same to
our server. The web hostname accepts browser sign-in only. Managed OAuth is switched on for the API hostname only, and
that hostname refuses every request without a device secret, except a registration. So a stolen app token cannot open a
web session.

Provider webhooks are the only paths without Access, and they never reach a route for people. Rust checks the signature,
team, audience and subject of the forwarded assertion on every request, also behind a service binding. A service token
without a person is refused. There are no WebSockets. The first administrator is a subject set in the deployment
configuration. The first visitor never becomes the owner.

## Web session

After the proof of the provider the server sets one opaque `__Host-` cookie: `Secure`, `HttpOnly`, `SameSite=Strict`, at
most eight hours and never longer than the proof allows. Only its digest is stored. Writes require the exact own
`Origin`. Sign-in ends on a small same-site page, so that the strict cookie is sent on the next step. In the company the
proof is the ID token, which lives about an hour, so the browser then goes through Entra again. In the personal
deployment Access asserts the person on every request, and the cookie must belong to the same person.

## Device

A signed-in app registers and gets a device id and a 256-bit secret once. Every request carries the access token of the
provider and the device secret. The token proves the person and the secret names the device, so either one alone is
useless. The server reads the person and the device on every request. There are no refresh tokens of our own, because the
provider already rotates its own. A person has at most 20 devices, and a registration not used within 300 seconds
disappears. With personal reading switched off, existing devices keep their teams and no new device can register.

Removing a device asks whether it was lost. A lost device ends all other web sessions of the person and locks new web
sessions and new devices. Otherwise a thief could use the sign-in that the provider keeps in the browser of the phone and
register again. The session that reported the loss can approve a new device. Without it, an administrator lifts the lock
in the company, and a recovery code from the first setup does so in the personal deployment. An approval covers exactly
one new device or one new web session, within 15 minutes. Every later one also needs approval until the person switches
this off from a trusted session. The rule does not depend on the provider. The person should still end the session at the
provider, and the app links to the page for that.

- A report of a loss and the code of an administrator also end every registration that was not used yet, because the finder
  could have prepared one.
- The recovery code opens one web session and ends all others. That session approves the devices. A device cannot use the
  code, because a device approves nothing and the person would stay locked out.
- A code that is given is always checked, also when no loss was reported. A right one is used up with the same effect, and
  a wrong one is refused.
- A recovery code works once. To replace it takes the old one. The setup must offer it at the first sign-in, and again
  after it was used.
- When the database loses the reply of a commit that made or used a code, the server looks for the new session, device or
  code and returns it. If the answer is lost between the server and the app, the code is used: the session approves the
  device again, and a recovery code is gone.
- While approval is needed, a web session that ends also needs a code to come back. So the person should end the session
  at the provider and then switch approval off.
- In the company the only administrator has nobody who could approve. The first administrator should therefore name a
  second one.

A stolen secret and token together work until the device is revoked. We accept that.
[Decision 3](decisions.md#3-one-identity-provider-per-deployment-and-a-secret-per-device) gives the reason.

## Delay after revocation

| Event | Effect |
| --- | --- |
| Device, session, member or person disabled in Orbit | next request, next commit, next page (at most 50 records) of an export, which then ends without its end mark |
| Account disabled only at the provider | up to the life of the access token, a setting at Access (15 minutes by default), 60 to 90 minutes by default at Entra, and up to eight hours for an open web session. Entra does not cancel an old refresh token when it gives a new one. Administrators also disable the person in Orbit |
| Device offline | until it reconnects or the offline lease ends, at most 24 hours |
| Model call in flight | cannot be stopped; its result is discarded |

Every commit of a person checks the versions of the person, the credential, the membership and the policy, and the
time of a web session, in the same transaction as the write. The person comes from the proof, never from the caller, also
where a document has an access list. A job that refreshes a team source checks the team, the policy and the connector
instead, so it goes on when the person who added it leaves.

## Audit

An edit and its audit entry are one commit. When a person publishes an upload, the entry and the receipt are in the commit
that makes it visible. The steps before it change nothing that anybody sees, so they have neither.

The entries of a space form a chain: each is encrypted and holds the hash of the one before, and an encrypted head holds
the number and hash of the last. Each edit and each page checks the end of the chain. If it was changed, reading and
editing stop. A person reads the entries of one feature at a time. The chain does not notice when somebody puts back an
old copy of the whole database.

## App to harness

Each request carries an Ed25519 token for that request: app, environment, space, allowed routes, method, path, body
digest, run version and request id, at most 300 seconds, single use. After a lost reply the app asks for the status with a
new token. The harness stores public keys only and builds the space as `<app>_<space>`. Clients never hold a harness
credential. Each request also carries the key of its run, and the harness stores the run only sealed with it.
[App access](../../harness/protocol/README.md) describes the registry, the rotation of keys and the run key.

## Limits

Limits per address, person, device and app are counted in the database, with edge limits in front: 10 sign-in starts per
minute, 120 API calls per minute, and model budgets separately. The 120 calls count for a session or device. The database
stores a keyed tag of an address, never the address.

An address counts every sign-in and registration, also a refused one. A person counts only those that were let in: 10 a
minute without a code, and 10 more with one. So whoever keeps asking with the sign-in of a lost phone cannot use up the
tries of its owner. Parallel guesses of a code are held back by the window of each address and by the code itself, which
has 120 random bits. An approval also ends after 15 minutes. A guess needs the sign-in of the same person at the provider.
