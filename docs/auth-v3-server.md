# Auth v3 server trial

This branch adds an isolated v3 protocol alongside the existing authentication API. It is a server candidate for end-to-end testing before addon migration. The legacy `/v1/auth` contract and `/v2/auth` compatibility alias continue to serve license units that have not enrolled in v3.

V3 routes are installed even when the provider is unconfigured; they return 503 until the application explicitly injects a `V3Server`. Runtime provider configuration is described in the crypto profile. No customer enrollment, addon migration, deployment, or historical credential cleanup runs automatically.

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
  "product": "retailplay-addon",
  "operation": "activate",
  "client_nonce": "<32 random bytes encoded as unpadded base64url>"
}
```

`operation` is exactly `activate`, `recover`, or `auth`. The returned signed challenge binds product, operation, the client nonce, a random challenge ID, the server encryption key ID, server time, and an expiry no later than 60 seconds. Clients must verify the root-signed manifest and online challenge before disclosing credentials.

An activation request's signed payload is:

```json
{
  "v": 3,
  "product": "retailplay-addon",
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

Enrollment atomically binds the public keys, records a peppered HMAC-SHA-256 verifier, raises the selected license row's protocol floor to 3, consumes the challenge, and persists the exact encrypted response and a durable security event. That selected row then rejects v1/v2 authentication. Other rows using the same credential remain on their original protocol until explicitly enrolled. No new license is created by activation. Generic updates to the raw credential of an enrolled row are rejected atomically: rotating a v3 credential also requires its provider-owned peppered verifier to change in a reviewed v3 control-plane transaction. This trial does not expose that rotation workflow.

A renewal uses the same context fields with `operation: "auth"`, `path: "/v3/auth"`, and `installation_id`. It must omit `license_key`, `legacy_device`, and both JWKs. Its inner type is `koentji-v3-auth+jws`. The registered installation key verifies the proof; a supplied new key cannot replace it.

Recovery uses `/v3/activate`, `operation: "recover"`, a fresh challenge, the original signing/encryption public keys, and the original credential for lookup. Both keys must match the active durable enrollment. Recovery returns the same identity with `requires_auth: true` and no lease. It cannot create another slot, undo an operator reset, or reopen an expired lease.

## Responses and expiry

The server signs each result and encrypts the signed token to the registered installation encryption key. The outer type is `koentji-v3-response+jwe`. Inner types distinguish enrollment, recovery, lease, and denial:

| Result | Inner `typ` | HTTP status |
| --- | --- | --- |
| Enrollment with first lease | `koentji-v3-enrollment+jws` | 200 |
| Recovery receipt without a lease | `koentji-v3-receipt+jws` | 200 |
| Renewal lease | `koentji-v3-lease+jws` | 200 |
| Authenticated policy denial | `koentji-v3-denial+jws` | 401 |

Successful lease and enrollment claims bind issuer, audience, product, operation, request ID, client nonce, challenge ID, opaque license and installation IDs, both key thumbprints, authorization epoch, issue time, and expiry. Authenticated denials bind the request context, installation, authorization epoch, reason, and deadline. Enrollment contains its first lease under `lease`. Renewal includes the subscription and a `features` array containing the same subscription label; future addon integration must define how that label maps to actual product capabilities. No lease contains a raw credential, private key, email address, or username.

Lease expiry is the earlier of issue time plus 300 seconds and subscription expiry. Signed and persisted deadlines use whole Unix seconds; subscription expiry is rounded down conservatively. A database-clock check after signing prevents committing a success past the signed expiry. Recovery receipts and denials have at most 60 seconds of validity. Validation and recovery consume no business quota.

Early parse, decryption, unknown-identity, or invalid-proof errors are generic JSON errors. Their HTTP status never constitutes a signed license decision. Once proof and recipient context are known, revocation, expiry, retired installations, and binding mismatches yield signed/encrypted denials. Clients must verify every layer and request correlation before changing state.

## Consistency and retries

All pods use shared primary PostgreSQL state. Authorization locks the existing license row, security metadata, installation, and challenge in that order. Admin policy updates take the same license-row lock and advance the security epoch. Credential or device reassignment also retires the old installation. Every operation persists its immutable encrypted result and security event in the authorization transaction; no success is returned before commit.

Once any unit enrolls, rollback must retain authoritative v3 protocol-floor checks. A pre-v3 binary is not a safe rollback target for that database; never lower the floor or restore legacy access to recover availability.

Exact retries are scoped by license row and request ID. A SHA-256 hash covers the exact inner signed JWS bytes, including its signature, operation, keys, and context. Exact retries return the original ciphertext and deadline for ten minutes; reusing the ID with different signed bytes conflicts. Retrying an expired lease does not extend it. A replay after result cleanup cannot reuse the consumed challenge; same-key recovery uses a fresh challenge.

Provider operations have a two-second timeout within the transaction. Database lock timeout is two seconds and statement timeout is five seconds. Provider, database, audit, or commit failures roll back enrollment, challenge consumption, and immutable results. The best-effort ClickHouse analytics pipeline is separate from the durable security log.

`V3Server::reset_installation(license_id, actor)` is an operator integration point, not a public HTTP route. An authenticated control plane must call it. It locks the license/security state, retires active installations, advances the epoch, and records a durable actor event without lowering the protocol floor or deleting old identities. A later one-key activation must enroll fresh signing and encryption keys. Neither proposed key may reuse any retired key from that license, including reuse in the other cryptographic role; retired identities cannot recover, re-enroll, or authorize. Already committed offline leases retain their original expiry.

## Bounded public state

Challenge issuance uses shared global and source counters: initially 600 requests per minute globally and 120 per source. Encrypted operations use 6,000 globally and 600 per source. Counter accounting occurs before expensive cryptography. A fixed advisory lock serializes counter capacity, and expired buckets are cleaned up. At most 10,000 retained challenges are accepted; expired challenges and operation results are cleaned during challenge issuance.

The trial uses the connection peer IP and never trusts arbitrary forwarding headers. Behind one nginx/ingress peer, clients can share a source bucket. Production needs a verified ingress source policy and measured limits for the real NAT/load distribution. The current limits are trial safeguards, not a demonstrated production fairness or performance guarantee.

## Verification and production gates

`tests/auth_v3_e2e.rs` drives actual Actix routes with real JOSE envelopes and a disposable PostgreSQL database. It covers signed bootstrap; activation, renewal, and recovery; no business-quota charge; 100 concurrent exact retries across three service instances; conflicting retries; wrong proof and ciphertext; challenge preservation after invalid proofs; revocation/expiry/reassignment; provider and durable-audit rollback; duplicate legacy credentials; per-unit protocol floors; operator reset; strict parsing; shared limits and capacity.

The trial profile currently fixes the product and audience to `retailplay-addon`. Define explicit product identifiers and capability mapping before migrating other addons.

The test fixture generates private root/online/client keys only in test memory. Runtime pods must never carry the offline root private key. Production still requires a reviewed key provider and lifecycle, independent crypto review, verified ingress and admin MFA/origin protection, operational reset authorization, CNPG durability/failover and restore fencing, key rotation/recovery drills, load tests, and real addon verification with protected storage and conservative monotonic deadlines. An old database restore must keep v3 issuance disabled until epochs, revocations, and replay state are reconciled against an independent recovery source.

Legacy PostgreSQL rows and v1/v2 success responses retain raw credentials for coexistence. The new verifier and encrypted result tables do not store raw credentials, plaintext requests, plaintext leases, or private keys. Historical database/ClickHouse/backups cleanup remains separate reviewed production work.

## Running the isolated file-provider trial

The application defaults to `AUTH_V3_PROVIDER=disabled`. The only supplied
runtime provider is `experimental-file`, using exportable software keys. It is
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
renewal and rotation require the later reviewed provider/control-plane work.

`AUTH_V3_ISSUANCE_ENABLED=false` leaves the v3 service unconfigured. Both this
fence and the manifest high-water check apply at process startup. Restart every
trial instance to apply configuration changes; an already-running instance
retains its loaded manifest until expiry. This is not an independent restore
fence or an emergency multi-pod key-retirement mechanism.

`tests/auth_v3_live_http.rs` launches the actual Koentji binary and generator,
verifies the signed manifest from public trust, and exercises activation,
renewal, exact retries, both legacy routes, and a signed revocation denial over
real HTTP sockets. It uses only the disposable Rust test database and removes
its temporary keys and process on completion.


## Dependency release blocker

A fresh RustSec audit on 2 December 2026 reports **35 vulnerability findings**
after the repository's two existing exceptions. Auditing the original
`07f65c7` lockfile against the same advisory database produces the identical
35 advisory/package/version tuples: this branch introduces no additional
findings. No new exceptions were added. The inherited findings include Actix
HTTP parsing/decompression, cookie, TLS/QUIC, Swagger ZIP extraction, and zstd
packages. The image build also reports four existing npm dependency findings;
this branch does not change the npm lockfile.

This server trial is not a production release candidate until the inherited
framework and dependency findings are reviewed and remediated. V3 rejects HTTP
`Content-Encoding` with 415 before invoking a body extractor; compact encrypted
JOSE needs no HTTP compression. That focused guard does not fix the shared
HTTP parser or the other inherited dependency findings. See the original
advisory identifiers in the local audit evidence and the
[RustSec database](https://rustsec.org/advisories/) for remediation details.

Historical analytics retain their earlier labels. Queries grouped by the old `auth_key` label can show separate historical and new label series during coexistence; historical data is not rewritten by this trial.
