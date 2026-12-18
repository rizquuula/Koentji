# Auth v3 server

Production serves `/v3` on a separate backend. Pilot clients must receive the [public root pin](auth-v3-production-trust.json) through their trusted release channel. Verify the manifest against that pin before enrollment. Do not derive the pin from the endpoint being checked. Under the coexistence policy updated on 3 December 2026, the same eligible bound license row can authenticate through `/v1/auth`, the `/v2/auth` compatibility alias, and v3 after enrollment.

V3 enrollment does not disable legacy credential access. Installation proof,
signed challenges, encrypted leases, and replay controls remain mandatory on
the v3 path; they are not requirements for every authorization of that license
because v1/v2 still accept its raw credential and device binding. Clients choose
their protocol explicitly; a failed v3 call does not introduce an automatic
fallback to a legacy endpoint.

V3 routes are installed even when the provider is unconfigured; they return 503 until the application explicitly injects a `V3Server`. Runtime provider configuration is described in the crypto profile. No customer enrollment, addon migration, deployment, or historical credential cleanup runs automatically.

## Runtime and rollout safeguards

Configured providers bind every v3 transaction, including manifest reads, to an
exact persisted manifest/root/pepper identity. Migration 011 adds this registry
binding and a persistent issuance fence. Promotion waits for in-flight guarded
transactions, then already-running stale services return unavailable. Ordinary
restart cannot reopen a persisted fence or replace a bound pepper. Pepper
rotation and adoption of a pre-binding database with existing trial enrollment
require separately reviewed procedures.

Keep v3 disabled until every serving pod understands the runtime guard. Binaries
predating the guard cannot obey a lock they do not acquire. A provider alone does
not complete trust-root renewal, backup reconciliation, proxy identity or actual
addon acceptance requirements.

The legacy server validates administrator and session settings before database writes. The separate v3 binary runs no migrations and exposes no administrator or legacy routes.
Migration lock waits are capped at five seconds and statements at sixty seconds,
preserving stricter operator limits. These transaction-local caps do not guarantee
uninterrupted legacy latency during contended DDL. The infra rollout runbook
prepares database-backed readiness, startup allowance, shutdown grace and tested
backup/rollback operations.

## Add-on IDs and rollout

The root-signed manifest from `GET /v3/keys` authorizes either one exact
`product` or `"product": "*"` for all valid add-on IDs. Production and the disposable
trial generator use `*`. Existing manifests keep their original scope. Both the
file and OpenBao providers enforce the signed scope on challenges and
operations, including retries.

Use a stable, case-sensitive ID of 1–64 ASCII characters. Start with a letter
or digit and use only letters, digits, dots, underscores and hyphens. Replace
`example-addon` in the examples with that ID. The wildcard is valid only
in the manifest. The signed request audience stays `koentji`. Check that
`product` and `aud` on each signed challenge, receipt, lease and denial equal
the expected concrete ID.

Under an all-add-on manifest, any eligible unbound row can enroll for any
valid add-on. The product ID identifies the installation. It grants no
extra subscription features. A row has one active installation across all
add-ons. Changing the ID on an active installation fails even with the
original keys. To switch add-ons, reset the installation and enroll with
fresh keys. An explicit operator device reassignment also retires the
installation. A first legacy device claim preserves it.

1. Apply [migration 012](../migrations/012_auth_v3_installation_product.sql)
   with the migration runner before upgrading the separate v3 service. It
   requires the original product on databases with a registered manifest or
   previous installations. Verify the previous manifest against the pinned
   root and pass its concrete ID as a PostgreSQL session option on the
   migration connection, for example `options[koentji.legacy_product]=example-addon`
   in the SQLx connection URL. Keep the real ID in private operator settings.
   The migration assigns it to existing installations and older writers
   during rollout. Fresh databases need no override. New writers always supply the verified ID.
   The dedicated service checks for the column before promoting a snapshot.
2. Upgrade all v3 replicas and verify clients can interpret a signed wildcard.
   Keep the main app's v3 provider disabled. Avoid changing the pilot scope
   until all affected clients can verify the new manifest.
3. To accept all add-ons, set `product` to `"*"` in the manifest claims,
   sign at a higher epoch and preserve that scope during renewal. Confirm the
   projected manifest and a synthetic enrollment on each target environment.
   If rollback requires older binaries, stop v3 issuance first. They cannot
   enforce the product binding. Preserve installation and replay state.

## HTTP contract

| Route | Request | Successful response |
| --- | --- | --- |
| `GET /v3/keys` | No body | Root-signed compact JWS manifest |
| `POST /v3/challenge` | Strict JSON shown below | Online-signed compact JWS challenge |
| `POST /v3/activate` | Compact JWE containing an installation-signed compact JWS | Encrypted, signed enrollment receipt or recovery receipt |
| `POST /v3/auth` | Compact JWE containing an installation-signed compact JWS | Encrypted, signed lease |

JOSE responses use `Content-Type: application/jose` and `Cache-Control: no-store`. Request envelopes and challenge JSON are limited to 32 KiB before cryptographic processing. The strict JOSE wrapper rejects duplicate JSON members, unsupported headers, algorithms, types, compression, malformed keys, and noncanonical base64url encodings.

A challenge request is:

```json
{
  "v": 3,
  "product": "example-addon",
  "operation": "activate",
  "client_nonce": "<32 random bytes encoded as unpadded base64url>"
}
```

`operation` is exactly `activate`, `recover`, or `auth`. The returned signed challenge binds product, operation, the client nonce, a random challenge ID, the server encryption key ID, server time, and an expiry no later than 60 seconds. Clients must verify the root-signed manifest and online challenge before disclosing credentials.

An activation request's signed payload is:

```json
{
  "v": 3,
  "product": "example-addon",
  "aud": "koentji",
  "operation": "activate",
  "method": "POST",
  "path": "/v3/activate",
  "request_id": "<32 random bytes encoded as unpadded base64url>",
  "client_nonce": "<nonce from the challenge request>",
  "challenge_id": "<verified challenge ID>",
  "license_key": "<existing operator-issued license credential>",
  "legacy_device": "<existing device binding, when needed>",
  "signing_jwk": {"kty":"EC","crv":"P-256","x":"...","y":"..."},
  "encryption_jwk": {"kty":"EC","crv":"P-256","x":"...","y":"..."}
}
```

`legacy_device` is internal compatibility mapping, never an additional user credential. It is optional when the credential identifies exactly one existing row. A credential shared by several device rows requires exact device mapping; the server rejects ambiguity rather than merging allowances. The signing and encryption keys must be separate valid public P-256 keys. The inner JWS uses the installation signing key's RFC 7638 thumbprint as `kid`. Its `typ` is `koentji-v3-activate+jws`; the enclosing JWE uses `koentji-v3-request+jwe` and the encryption key ID selected by the trusted challenge.

Enrollment atomically binds the public keys, records a peppered HMAC-SHA-256 verifier, consumes the challenge, and persists the exact encrypted response and a durable security event. The selected row remains available through v1/v2 with their normal device-binding, revocation, expiry, and business-quota checks. Other rows sharing the credential remain independent; no rows or device allowances are merged, and no new license is created by activation. Forward migration 010 sets the compatibility metadata `protocol_floor` to 1 while retaining existing installation identities, epochs, and credential verifiers. This replaces the earlier v3-exclusive policy.

Generic updates to the raw credential of an enrolled row remain rejected
atomically: rotating a v3 credential also requires its provider-owned peppered
verifier to change in a reviewed v3 control-plane transaction. This trial does
not expose that rotation workflow.

An enrolled row whose legacy device is still the unclaimed `-` sentinel may
adopt its first real device through v1/v2 without retiring its v3 keys or
installation. Explicit operator device reassignment remains a different
operation and retires the active v3 installation.

A renewal uses the same context fields with `operation: "auth"`, `path: "/v3/auth"`, and `installation_id`. It must omit `license_key`, `legacy_device`, and both JWKs. Its inner type is `koentji-v3-auth+jws`. The registered installation key verifies the proof; a supplied new key cannot replace it.

A fresh `activate` request for an already enrolled installation with matching keys returns HTTP 409. Retry the original signed request to replay the first lease, or recover the installation ID and renew through `/v3/auth`.

Recovery uses `/v3/activate`, `operation: "recover"`, a fresh challenge, the original signing/encryption public keys, and the original credential for lookup. Both keys must match the active durable enrollment. Recovery returns the same identity with `requires_auth: true` and no lease. It cannot create another slot, undo an operator reset, or reopen an expired lease.

If a pending activation retry or recovery still carries `legacy_device: "-"`
after the first legacy call has bound a real device, lookup may resolve only a
unique existing active enrollment using the same product, valid credential and both original
registered key thumbprints. That compatibility lookup cannot create another
slot or replace keys. Other explicit real-device mappings retain their normal
exact matching behavior.

## Responses and expiry

The server signs each result and encrypts the signed token to the registered installation encryption key. The outer type is `koentji-v3-response+jwe`. Inner types distinguish enrollment, recovery, lease, and denial:

| Result | Inner `typ` | HTTP status |
| --- | --- | --- |
| Enrollment with first lease | `koentji-v3-enrollment+jws` | 200 |
| Recovery receipt without a lease | `koentji-v3-receipt+jws` | 200 |
| Renewal lease | `koentji-v3-lease+jws` | 200 |
| Authenticated policy denial | `koentji-v3-denial+jws` | 401 |

Successful lease and enrollment claims bind issuer, audience, product, operation, request ID, client nonce, challenge ID, opaque license and installation IDs, both key thumbprints, authorization epoch, issue time, and expiry. Authenticated denials bind the request context, installation, authorization epoch, reason, and deadline. Enrollment contains its first lease under `lease`. Renewal includes the subscription and a `features` array containing the same subscription label; future addon integration must define how that label maps to actual product capabilities. No lease contains a raw credential, private key, email address, or username.

Lease expiry is the earlier of issue time plus 300 seconds and subscription expiry. Signed and persisted deadlines use whole Unix seconds; subscription expiry is rounded down conservatively. A database-clock check after signing prevents committing a success past the signed expiry. Recovery receipts and denials have at most 60 seconds of validity.

### Renewal quota

Each new successful `POST /v3/auth` consumes one unit from the enrolled license row. V1 and v2 share this balance. Challenges, first enrollment, recovery, failures and exact retries cost zero. The last full unit is spendable. The next use after the configured interval since the last successful debit starts with the full allowance. Continuous use moves that deadline forward.

If less than one unit is available, the server returns HTTP 429 with `{"error":"License quota exceeded."}`. It issues no lease, stores no result and leaves the challenge unused. The client can retry while the challenge is valid. A previously verified lease retains its original deadline. Public request limits can also return HTTP 429 with `{"error":"Request limit exceeded."}`.

Early parse, decryption, unknown-identity, or invalid-proof errors are generic JSON errors. Their HTTP status never constitutes a signed license decision. Once proof and recipient context are known, revocation, expiry, retired installations, and binding mismatches yield signed/encrypted denials. Clients must verify every layer and request correlation before changing state.

## Consistency and retries

All pods use shared primary PostgreSQL state. Authorization locks the existing license row, security metadata, installation, and challenge in that order. Admin policy updates take the same license-row lock and advance the security epoch. Explicit operator device reassignment retires the old installation. Each signed result and its security event commit in the authorization transaction along with any quota debit. A signing or audit failure rolls back the entire transaction.

Rollback must preserve the current coexistence policy, enrolled identities,
credential verifiers, epochs, revocations, and the distinction between a first
legacy sentinel claim and an explicit operator reassignment. Apply the forward
compatibility migration rather than deleting enrollment state or restoring an
older database. Legacy access is an intentional server policy, not an automatic
client downgrade after a failed v3 request.

Initial-claim coexistence needs coordinated upgrade ordering. Old pods do not
write the new transaction-local first-claim marker. After migration 010 enables
floor 1, an old pod can serve a legacy sentinel claim that the new database
trigger treats as an explicit reassignment, retiring the v3 installation.
Upgrade the participating instances together during maintenance, or use a
separately reviewed staged rollout that handles this mixed-version interval,
before relying on first-claim preservation. See the [production validation
record](auth-v3-validation.md) for deployment and migration results.

Exact retries are scoped by license row and request ID. A SHA-256 hash covers the exact inner signed JWS bytes, including its signature, operation, keys, and context. Exact retries return the original ciphertext and deadline for ten minutes; reusing the ID with different signed bytes conflicts. Retrying an expired lease does not extend it. A replay after result cleanup cannot reuse the consumed challenge; same-key recovery uses a fresh challenge.

Provider operations have a two-second timeout within the transaction. Database lock timeout is two seconds and statement timeout is five seconds. Provider, database, audit, or commit failures roll back enrollment, challenge consumption, and immutable results. The best-effort ClickHouse analytics pipeline is separate from the durable security log.

`V3Server::reset_installation(license_id, actor)` is an operator integration point, not a public HTTP route. An authenticated control plane must call it. It locks the license/security state, retires active v3 installations, advances the epoch, and records a durable actor event without deleting old identities. A later one-key v3 activation must enroll fresh signing and encryption keys. Neither proposed key may reuse any retired key from that license, including reuse in the other cryptographic role; retired identities cannot recover, re-enroll, or authorize through v3. The reset targets v3 installation access only; eligible v1/v2 credential access remains available. Revoke the license row to disable authorization through every protocol. Already committed offline v3 leases retain their original expiry.

## Bounded public state

Challenge issuance uses shared global and source counters: initially 600 requests per minute globally and 120 per source. Encrypted operations use 6,000 globally and 600 per source. Counter accounting occurs before expensive cryptography. A fixed advisory lock serializes counter capacity, and expired buckets are cleaned up. At most 10,000 retained challenges are accepted; expired challenges and operation results are cleaned during challenge issuance.

The trial uses the connection peer IP and never trusts arbitrary forwarding headers. Behind one nginx/ingress peer, clients can share a source bucket. Production needs a verified ingress source policy and measured limits for the real NAT/load distribution. The current limits are trial safeguards, not a demonstrated production fairness or performance guarantee.

## Verification and production gates

`tests/auth_v3_e2e.rs` drives actual Actix routes with real JOSE envelopes and a disposable PostgreSQL database. Its regression scope includes signed bootstrap; activation, renewal, and recovery; shared quota charging, exhaustion and refill; 100 concurrent exact retries across three service instances; conflicting retries; wrong proof and ciphertext; challenge preservation after invalid proofs; revocation/expiry/reassignment; provider and durable-audit rollback; duplicate legacy credentials; shared-row protocol coexistence; operator reset; strict parsing; shared limits and capacity. See the validation record for the completed coexistence checks and the revision used for each packaged-image run.

Verify the subscription-to-capability mapping for each add-on before migration. Test that another product cannot renew or recover the installation.

The test fixture generates private root/online/client keys only in test memory. Runtime pods must never carry the offline root private key. Production still requires a reviewed key provider and lifecycle, independent crypto review, verified ingress and admin MFA/origin protection, operational reset authorization, CNPG durability/failover and restore fencing, key rotation/recovery drills, load tests, and real addon verification with protected storage and conservative monotonic deadlines. An old database restore must keep v3 issuance disabled until epochs, revocations, and replay state are reconciled against an independent recovery source.

Legacy PostgreSQL rows and v1/v2 success responses retain raw credentials for coexistence. The new verifier and encrypted result tables do not store raw credentials, plaintext requests, plaintext leases, or private keys. Historical database/ClickHouse/backups cleanup remains separate reviewed production work.

## OpenBao runtime provider

`AUTH_V3_PROVIDER=openbao` supplies Transit ES256 signing and the explicitly
accepted wrapped-software decryption model. Enable it only with
`AUTH_V3_ISSUANCE_ENABLED=true` and an `AUTH_V3_CONFIG_FILE`; disabled remains the
default. It supports the existing secure-cookie posture. This setting alone
does not satisfy the production gates above.

The strict JSON configuration contains public root trust, a root-signed manifest,
its minimum epoch, signing key name/version and key ID, the current encryption
key ID, wrapped encryption keys, wrapped pepper and stable pepper version,
the HTTPS OpenBao URL and explicit CA file, Kubernetes auth mount/role and
projected JWT file, and the Transit mount and separate wrapping-key names.
`OpenBaoConfig` in `src/infrastructure/crypto/openbao_provider.rs` defines the
exact schema. No offline root private key, signing private key, raw decryption
private key, plaintext pepper, service-account JWT or OpenBao token belongs in
that configuration. The infra operator helper prepares this file without
putting credentials in command arguments or output.

Startup authenticates through Kubernetes auth, validates the non-exportable
Transit key metadata, and verifies an actual signature from the pinned signing
key version against the manifest. It unwraps the separate P-256 recipient key
and credential pepper into Koentji memory and validates the recipient's public
key. Signing stays in OpenBao; decryption and pepper use occur in software in
Koentji. Zeroing selected temporary buffers does not guarantee removal of every
copy from process memory. OpenBao's native ECDH derivation uses HKDF rather than
the JOSE Concat KDF and is deliberately not used as a JOSE decryption adapter.

The client trusts only the explicit CA, requires HTTPS/TLS 1.2 or newer, and
disables proxies, redirects and automatic transport retries. Each HTTP call is
bounded to 600 ms with a 300 ms connection limit; the surrounding v3 provider
operation retains its two-second limit. Tokens are short-lived (at most 900
seconds), renewed early, and replaced with a fresh projected-JWT login after a
denial. The projected JWT is read from one bounded regular-file descriptor so
an atomic Kubernetes volume update cannot mix generations. Unverified JWT
claims are only rejection bounds; OpenBao's TokenReview authenticates it.

Provider outages fail v3 issuance with a sanitized 503 and transaction rollback.
V1/v2 and database readiness do not depend on OpenBao. A running process can
still unwrap requests with its already-loaded recipient key; it must obtain
every new server signature from OpenBao. The original server reads configuration at startup. The dedicated
`koentji-v3` binary polls the projected directory every five seconds, validates
the full configuration against a separately mounted root and promotes it before
replacing the per-request snapshot. The root itself is pinned at startup. Database runtime binding fences stale snapshots during a
promotion. Normal renewal must preserve the pepper identity and wrapped keys;
pepper replacement requires a separately reviewed verifier migration.

The separate `auth-v3-manifest` binary supports `init-root` and `sign` operations
with file paths only. It creates private root files with mode 0600, refuses
overwrites, validates manifests, and never prints key material. Keep the private
root offline; only its public trust and signed manifests enter runtime
configuration. The normal application image contains the server, so run this
tool from a controlled Rust 1.91 build environment, not in a runtime pod.

## Running the isolated file-provider trial

The application defaults to `AUTH_V3_PROVIDER=disabled`. The disposable
`experimental-file` provider uses exportable software keys. It is
refused when `COOKIE_SECURE=true`; the server does not weaken its existing
production cookie requirements to enable a trial. Use a disposable database
and a loopback listener. This provider does not supply production KMS behavior.

Generate a new local configuration with Rust 1.91:

```sh
mkdir -p .plans
docker run --rm -v "$PWD":/app -w /app rust:1.91-bookworm \
  cargo run --locked --features ssr --bin auth-v3-trial-config \
  -- .plans/auth-v3-trial.json
```

The command creates a mode-0600 private configuration and a separate
`.trust.json` containing only public test trust. It refuses to overwrite either
file. The offline root private key signs the manifest in the generator process
and is not saved or loaded by the server. The runtime file contains separate
online signing and decryption private keys and a random credential pepper;
keep it local and outside version control.

Run the server with the existing local database/admin settings and:

```sh
AUTH_V3_PROVIDER=experimental-file \
AUTH_V3_ISSUANCE_ENABLED=true \
AUTH_V3_CONFIG_FILE=.plans/auth-v3-trial.json \
COOKIE_SECURE=false \
LEPTOS_SITE_ADDR=127.0.0.1:3000 \
cargo run --locked --features ssr --bin koentji
```

On a host without Cargo, execute the same server command in the Rust container,
mounting the workspace and passing a database URL reachable from that container.
The configuration path must exist inside the container. The normal Docker
runtime image contains only the server; the generator runs in the builder or a
separate development container.

Startup verifies the root signature, protocol/product/issuer, manifest epoch,
validity, role separation, online public/private key consistency, key IDs, key
active periods, and pepper format. A database high-water mark pins the root and
manifest hash at each accepted epoch. Older epochs, a different manifest at the
same epoch, and a different root are rejected. Signing and decryption also
check the loaded manifest and key active periods on every operation.

Generated manifests expire after one hour. This disposable generator deliberately
discards the root private key: generating another configuration creates a new
root and pepper and cannot replace the identity pinned in an existing database.
Start a fresh disposable database for a new trial identity. Do not clear a real
database's trust pin or change a live pepper to work around this guard. Managed
renewal uses the separate OpenBao provider and operator workflow; the disposable
generator is not a renewal tool.

`AUTH_V3_ISSUANCE_ENABLED=false` leaves the v3 service unconfigured. Startup and
transaction-level runtime binding both enforce the database issuance fence and
manifest identity. Restart every trial instance to load configuration changes;
an already-running stale snapshot is fenced after promotion. This is not an
independent restore fence: restoring the database can restore its old guard too.

`tests/auth_v3_live_http.rs` launches the actual Koentji binary and generator,
verifies the signed manifest from public trust, and exercises activation,
renewal, exact retries, both legacy routes, and a signed revocation denial over
real HTTP sockets. It uses only the disposable Rust test database and removes
its temporary keys and process on completion.


## Dependency security and remaining release gates

The dependency remediation retains stable Leptos 0.8 and the declared Rust
1.91 toolchain. The resolved graph uses Actix Web 4.20.0 / Actix HTTP 3.22.2,
maintained `cookie` 0.18.3 through `admin_session`, Utoipa 6 with vendored Swagger
UI 10.0.2 / ZIP 9.9.0, and patched compression dependencies. Actix's optional
older cookie and HTTP/2 dependency paths, including Leptos Actix's default
HTTP/2 feature, are disabled. This app's origin serves HTTP/1; ingress transport
configuration remains an operational concern.

SQLx remains on 0.8.6 with the PostgreSQL runtime and row derives. Its chrono,
UUID, and JSON codecs are enabled directly on the PostgreSQL driver. Unused
MySQL, SQLite, RSA, and optional TLS/QUIC lockfile paths are removed rather than
hidden by audit exceptions. PostgreSQL TLS remains unconfigured in this profile;
this dependency cleanup does not establish encrypted internal database traffic.

The earlier server-trial report contained 35 vulnerability findings after its
two inherited exceptions. A fresh **full audit without ignores** of the resolved
lockfile on 2 December 2026 reports **one vulnerability and two unmaintained
warnings**. The obsolete RSA and h2 exceptions are removed, and CI continues to
show the complete audit result. This is not a zero-finding audit.

The remaining vulnerability is `actix-files` 0.6.10,
[RUSTSEC-2026-0443](https://rustsec.org/advisories/RUSTSEC-2026-0443.html): hidden
file disclosure through Windows 8.3 short-name aliases. The advisory's
`affected.os` metadata lists only `windows`, so the Linux Docker/RKE2 deployment
is outside this advisory's affected OS. The full platform-unfiltered audit
still fails. The explicit decision to preserve the stable Leptos 0.8 integration
retains that dependency; the advisory identifies `actix-files >=0.7.4` as the
patched line. Do not infer support for Windows deployments or suppress the
finding from this Linux applicability assessment.

The remaining warnings identify unmaintained `chrono` 0.4.45 and `paste` 1.0.15.
They remain visible and are not described as fixed. On 7 December, the OpenBao
integration also updated `serde_json` to 1.0.157 for RUSTSEC-2026-0649 and
RUSTSEC-2026-0650; a fresh full scan retains the same one Windows-only
vulnerability and two warnings. The source, coexistence, Go, browser and image
checks are separated by stage and revision in
[the validation record](auth-v3-validation.md).

V3 continues to reject HTTP `Content-Encoding` with 415 before its body
extractor; compact encrypted JOSE needs no HTTP compression. This protocol guard
is independent of the patched shared HTTP parsing/decompression dependencies.
The reviewed KMS/key lifecycle, real ingress/admin protections, database
failover and external restore fencing, rotation drills, and addon integration
gates described above remain prerequisites for production.

Historical analytics retain their earlier labels. Queries grouped by the old `auth_key` label can show separate historical and new label series during coexistence; historical data is not rewritten by this trial.
