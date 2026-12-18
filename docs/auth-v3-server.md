# Auth v3 server

Production serves the opt-in v3 pilot on the dedicated `koentji-v3` backend.
The web deployment keeps its v3 provider disabled and returns HTTP 503 for
valid v3 requests. Enrolled licenses retain eligible v1/v2 access and share
one quota balance across all three protocols. Clients select a protocol
explicitly and require valid v3 proof for a v3 grant. Never fall back to
v1/v2 automatically after a failed v3 call.

Distribute the production root pin through the add-on's trusted release
channel. The integration and architecture guides cover the client workflow
and current deployments. [Add-on integration](addon-v3-integration.md) · [Production root pin](auth-v3-production-trust.json) · [Operations](../ARCHITECTURE.md#operations)

## Runtime and rollout safeguards

Configured providers bind each v3 transaction, including manifest reads, to the
persisted manifest, root and pepper identity. [Migration 011](../migrations/011_auth_v3_runtime_binding.sql)
adds the registry binding and a persistent issuance fence. Promotion waits for
in-flight guarded transactions. Replicas still using the previous snapshot
then return HTTP 503. The database fence and pepper binding persist across
restarts. Pepper rotation and adoption of a database with enrollments that
predate the binding require separate procedures.

Keep v3 disabled during a rollout from binaries that predate the runtime
guard until every serving pod supports it.

The web binary validates administrator and session settings before running
migrations. The separate v3 binary serves v3 and health routes. Apply required
migrations with the web binary before promoting an issuer. The current issuer
checks for the product binding from migration 012 and the API version column
from migration 013 during promotion. [Migration and rollout procedure](../ARCHITECTURE.md#build-and-release)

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

Under an all-add-on manifest, an eligible license row with no active v3
installation can enroll for any valid add-on, including a row with an existing
legacy device binding. The product ID identifies the add-on. The
subscription determines the features. Each row supports one active v3
installation across all add-ons. To switch add-ons, reset the installation
and enroll with fresh keys.

### Upgrading an issuer that predates product binding

1. Apply [migration 012](../migrations/012_auth_v3_installation_product.sql)
   with the migration runner before upgrading the separate v3 service. It
   requires the original product on databases with a registered manifest or
   previous installations. Verify the previous manifest against the pinned
   root and pass its concrete ID as a PostgreSQL session option on the
   migration connection, for example `options[koentji.legacy_product]=example-addon`
   in the SQLx connection URL. Keep the real ID in private operator settings.
   The migration assigns it to existing installations and older writers
   during rollout. Fresh databases need no override. New writers supply the verified ID.
2. Confirm [migration 013](../migrations/013_last_auth_version.sql) has also
   run. Upgrade all v3 replicas and verify clients can interpret a signed wildcard.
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

Send challenge requests as `application/json` and encrypted operations as
`application/jose`. JOSE responses use `Content-Type: application/jose` and
`Cache-Control: no-store`. Request bodies are limited to 32 KiB. The v3 routes
reject any HTTP `Content-Encoding` header with 415 before extracting the body.
[Cryptographic wire profile](auth-v3-crypto-profile.md#wire-profile)

Send a challenge request for the intended operation.

```json
{
  "v": 3,
  "product": "example-addon",
  "operation": "activate",
  "client_nonce": "<32 random bytes encoded as unpadded base64url>"
}
```

`operation` is exactly `activate`, `recover`, or `auth`. The returned signed challenge binds product, operation, the client nonce, a random challenge ID, the server encryption key ID, server time, and an expiry no later than 60 seconds. Clients must verify the root-signed manifest and online challenge before disclosing credentials.

Use these claims in the signed activation payload.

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

`legacy_device` identifies an existing device binding when multiple rows share
the credential. It provides no proof of identity. Omit it when the credential
identifies exactly one row.
Ambiguous lookup returns HTTP 409. The signing and encryption keys must be
separate valid public P-256 keys. The inner JWS uses `koentji-v3-activate+jws`
as `typ` and the installation signing key's RFC 7638 thumbprint as `kid`.
The enclosing JWE uses `koentji-v3-request+jwe` and the encryption key ID from
the verified challenge.

Enrollment atomically binds the public keys, records a peppered HMAC-SHA-256
verifier, consumes the challenge and persists the exact encrypted response and a
durable security event. It attaches the installation to the existing license
row. Each row sharing the credential keeps its own device binding and allowance.
The selected row remains eligible for v1/v2 under the normal device-binding,
revocation, expiry and business-quota checks. [Coexistence migration](../migrations/010_auth_protocol_coexistence.sql)

The server rejects generic credential updates on enrolled rows atomically.
Credential rotation would also need to update the provider-owned peppered
verifier in a reviewed control-plane transaction.

An enrolled row whose legacy device is still the unclaimed `-` sentinel may
adopt its first real device through v1/v2 without retiring its v3 keys or
installation. Explicit operator device reassignment remains a different
operation and retires the active v3 installation.

A renewal uses the same context fields with `operation: "auth"`,
`path: "/v3/auth"` and `installation_id`. Omit `license_key`,
`legacy_device` and both JWKs. The inner type is `koentji-v3-auth+jws`.
The server verifies the proof with the registered installation key.

A fresh `activate` request for an already enrolled installation with matching keys returns HTTP 409. Retry the original signed request to replay the first lease, or recover the installation ID and renew through `/v3/auth`.

Recovery uses `/v3/activate`, `operation: "recover"`, a fresh challenge, the
original signing and encryption public keys and the credential for lookup.
Both keys must match the active enrollment. Recovery returns the same identity
with `requires_auth: true`. A new `auth` operation is required for a lease.

If a pending activation retry or recovery still carries `legacy_device: "-"`
after the first legacy call has bound a real device, lookup may resolve only a
unique existing active enrollment using the same product, valid credential and both original
registered key thumbprints. That compatibility lookup cannot create another
slot or replace keys. Other explicit real-device mappings retain their normal
exact matching behavior.

## Responses and expiry

The server signs the result and encrypts it to the installation recipient key.
The outer type is `koentji-v3-response+jwe`.

| Result | Inner `typ` | HTTP status |
| --- | --- | --- |
| Enrollment with first lease | `koentji-v3-enrollment+jws` | 200 |
| Recovery receipt without a lease | `koentji-v3-receipt+jws` | 200 |
| Renewal lease | `koentji-v3-lease+jws` | 200 |
| Authenticated policy denial | `koentji-v3-denial+jws` | 401 |

Successful enrollment, recovery and lease claims bind issuer, audience, product,
operation, request ID, client nonce, challenge ID, opaque license and installation
IDs, both key thumbprints, authorization epoch, issue time and expiry.
Authenticated denials bind the request context, installation ID, authorization
epoch, reason and deadline. Enrollment contains its first lease under `lease`.
Both first and renewed leases return `features: [subscription]` when a
subscription is set, or `subscription: null` and `features: []`. Each add-on
defines its own mapping from subscription labels to capabilities.

Lease expiry is the earlier of issue time plus 300 seconds and subscription
expiry. Signed and persisted deadlines use whole Unix seconds, with
subscription expiry rounded down. After signing, the server checks the
database clock against the signed expiry before persisting the result.
Recovery receipts and denials have at most 60 seconds of validity.

### Renewal quota

Each new successful `POST /v3/auth` consumes one unit from the enrolled license row. V1 and v2 share this balance. Challenges, first enrollment, recovery, failures and exact retries cost zero. The last full unit is spendable. The next use after the configured interval since the last successful debit starts with the full allowance. Continuous use moves that deadline forward.

If less than one unit is available, the server returns HTTP 429 with `{"error":"License quota exceeded."}`. It issues no lease, stores no result and leaves the challenge unused. The client can retry while the challenge is valid. A previously verified lease retains its original deadline. Public request limits can also return HTTP 429 with `{"error":"Request limit exceeded."}`.

Early parse, decryption, unknown-identity and invalid-proof errors use generic
JSON. An HTTP status alone cannot prove a license decision. Once the server
establishes the proof and recipient context, revocation,
expiry, retired installations and binding mismatches yield signed and encrypted
denials. Clients must verify every layer and match the request context before
changing license state.

## Consistency and retries

All pods use shared primary PostgreSQL state. Authorization locks the existing license row, security metadata, installation, and challenge in that order. Admin policy updates take the same license-row lock and advance the security epoch. Explicit operator device reassignment retires the old installation. Each signed result and its security event commit in the authorization transaction along with any quota debit. A signing or audit failure rolls back the entire transaction.

Rollback must preserve the current coexistence policy, enrolled identities,
credential verifiers, epochs, revocations and the distinction between a first
legacy sentinel claim and an explicit operator reassignment. The forward
compatibility migration sets `protocol_floor` to 1 and keeps existing
identities, epochs and verifiers.

Initial-claim coexistence needs coordinated upgrade ordering. Old pods do not
write the new transaction-local first-claim marker. After migration 010 enables
floor 1, an old pod can serve a legacy sentinel claim that the new database
trigger treats as an explicit reassignment, retiring the v3 installation.
Upgrade the participating instances together during maintenance, or use a
separately reviewed staged rollout that handles this mixed-version interval,
before relying on first-claim preservation. See the [production validation
record](auth-v3-validation.md) for deployment and migration results.

Exact retries are scoped by license row and request ID. A SHA-256 hash covers
the exact inner signed JWS bytes, including its signature. Valid exact retries
return the original ciphertext and deadline during the ten-minute retention
window. Reusing the ID with different signed bytes conflicts. Replayed leases
keep their original expiry. Use a fresh challenge for same-key recovery after
the stored result is gone.

Provider operations have a two-second timeout within the transaction. Database lock timeout is two seconds and statement timeout is five seconds. Provider, database, audit, or commit failures roll back enrollment, challenge consumption, and immutable results. The best-effort ClickHouse analytics pipeline is separate from the durable security log.

The dashboard's **Reset Device** action clears the legacy device binding and
retires the active v3 installation in one transaction while preserving quota.
For a v3-only reset, an authenticated control plane can call the internal
`V3Server::reset_installation(license_id, actor)` method. Reset advances the
authorization epoch and records an actor event. Re-enrollment requires fresh
signing and encryption keys. The server rejects reuse of either retired key
in either role. Revoke the license row to block new authorization across all
protocols. Already issued offline leases retain their original expiry.
[Dashboard device controls](../ARCHITECTURE.md#key-changes-and-history)

## Bounded public state

Challenge issuance allows 600 requests globally and 120 per source per minute.
Encrypted operations allow 6,000 globally and 600 per source per minute. Both
use shared PostgreSQL counters before cryptographic processing. Challenge
issuance cleans up expired results and challenges past their retention window
and enforces a cap of 10,000 retained challenges.

The source is the connection peer IP. Clients behind the same ingress peer
can share a source bucket. Verify the source policy and measure limits against
the real ingress and NAT traffic distribution before expanding the pilot.

## Verification and production gates

The opt-in pilot is live. Use the validation record for the deployed revisions,
completed checks and outstanding work. Wider rollout still depends on independent
crypto review, production ingress and administrator protections, operational
reset authorization, durability and restore fencing, key lifecycle drills,
representative load and acceptance of the actual add-on. Test the
subscription-to-capability mapping and verify that another product cannot
renew or recover the installation. [Production validation record](auth-v3-validation.md)

The Actix integration suite exercises real JOSE envelopes against disposable
PostgreSQL, including shared quota, 100 concurrent exact retries across three
service instances, proof rejection, revocation, reset, product binding and
transaction rollback. Follow the repository test database and serialization
requirements. [V3 integration tests](../tests/auth_v3_e2e.rs) · [Verification guide](../ARCHITECTURE.md#verification-guide)

Keep issuance disabled after restoring older database state until operators
reconcile epochs, revocations and replay state against an independent recovery
source. Legacy SQL rows and v1/v2 success responses retain raw credentials
for coexistence. The v3 verifier and result tables retain HMAC verifiers
and encrypted results. [Backups and recovery](../ARCHITECTURE.md#backups-and-recovery)

## OpenBao runtime provider

The dedicated issuer requires `AUTH_V3_PROVIDER=openbao`,
`AUTH_V3_ISSUANCE_ENABLED=true`, `AUTH_V3_CONFIG_FILE`,
`AUTH_V3_OPENBAO_URL` and `DATABASE_URL`. Mount the deployment trust bundle at
`/etc/koentji/trust.json`. Keep `AUTH_V3_PROVIDER=disabled` and
`AUTH_V3_ISSUANCE_ENABLED=false` on the production web deployment.
[Trust, signing and renewal](../ARCHITECTURE.md#trust-signing-and-renewal)

The strict JSON configuration contains public root trust, a root-signed manifest,
its minimum epoch, signing key name/version and key ID, the current encryption
key ID, wrapped encryption keys, wrapped pepper and stable pepper version,
the HTTPS OpenBao URL and explicit CA file, Kubernetes auth mount/role and
projected JWT file, and the Transit mount and separate wrapping-key names.
Keep the offline root, private keys, plaintext pepper and credentials out of
this file. The infra operator helper prepares it without putting credentials
in command arguments or output. [OpenBaoConfig schema](../src/infrastructure/crypto/openbao_provider.rs)

Startup authenticates through Kubernetes auth, validates the non-exportable
Transit key metadata, and verifies an actual signature from the pinned signing
key version against the manifest. It unwraps the separate P-256 recipient key
and credential pepper into Koentji memory and validates the recipient's public
key. Signing stays in OpenBao. Decryption and pepper use occur in software in
Koentji. Zeroing selected temporary buffers can leave copies in process memory.
[Provider cryptographic limits](auth-v3-crypto-profile.md#local-provider-and-production-gates)

The client trusts only the explicit CA, requires HTTPS/TLS 1.2 or newer, and
disables proxies, redirects and automatic transport retries. Each HTTP call is
bounded to 600 ms with a 300 ms connection limit. The surrounding v3 provider
operation has a two-second limit. Tokens are short-lived (at most 900
seconds), renewed early, and replaced with a fresh projected-JWT login after a
denial. The projected JWT is read from one bounded regular-file descriptor so
an atomic Kubernetes volume update cannot mix generations. Unverified JWT
claims serve as rejection bounds. OpenBao authenticates with TokenReview.

An OpenBao signing failure returns a generic HTTP 503 and rolls back the
transaction. A running process can still decrypt requests with its loaded
recipient key. The dedicated issuer pins deployment trust at startup. It polls
the projected configuration file at five-second intervals, backs off to thirty
seconds after errors, and validates and promotes each new generation before
using it for requests. Routine manifest renewal preserves the pepper identity
and wrapped keys. Pepper replacement requires a separate verifier migration.

The separate `auth-v3-manifest` binary supports `init-root` and `sign` operations
with file paths only. It creates private root files with mode 0600, refuses
overwrites, validates manifests, and never prints key material. Run it in a
controlled Rust 1.91 build environment and keep the private root offline.

## Running the isolated file-provider trial

The web binary supports the `experimental-file` provider for isolated testing.
It uses exportable software keys and requires `COOKIE_SECURE=false`. Use a
disposable database and a loopback listener.

From the repository root, generate a local configuration as the user who will
run the server. Use Rust 1.91 and the local development prerequisites.
[Local development setup](../README.md#local-development)

```sh
mkdir -p tmp/auth-v3
cargo run --locked --features ssr --bin auth-v3-trial-config \
  -- tmp/auth-v3/trial.json
```

The command creates a mode-0600 runtime file and a public test trust file at
`tmp/auth-v3/trial.json.trust.json`. It refuses to overwrite either file and
discards the root private key after signing the manifest. Keep the runtime
file local and outside version control.

Start the web app with the local administrator settings and a
`DATABASE_URL` pointing to the disposable database. Use `cargo leptos serve`
to build the dashboard assets needed for creating a test license.

```sh
AUTH_V3_PROVIDER=experimental-file \
AUTH_V3_ISSUANCE_ENABLED=true \
AUTH_V3_CONFIG_FILE=tmp/auth-v3/trial.json \
COOKIE_SECURE=false \
LEPTOS_SITE_ADDR=127.0.0.1:3000 \
cargo leptos serve
```

For an API-only test with a pre-seeded license, use
`cargo run --locked --features ssr --bin koentji` with the same variables.

Startup verifies the root signature, protocol/product/issuer, manifest epoch,
validity, role separation, online public/private key consistency, key IDs, key
active periods, and pepper format. A database high-water mark pins the root and
manifest hash at each accepted epoch. Older epochs, a different manifest at the
same epoch, and a different root are rejected. Signing and decryption also
check the loaded manifest and key active periods on every operation.

Generated manifests expire after one hour. Each generation creates a new root
and pepper, so use a fresh disposable database for each new trial identity.
Managed renewal uses the OpenBao operator workflow.

Set `AUTH_V3_PROVIDER=disabled` and `AUTH_V3_ISSUANCE_ENABLED=false` to disable
v3 in the web binary. Restart local trial instances to load configuration
changes. An older database restore can also restore its issuance fence.

`tests/auth_v3_live_http.rs` launches the actual Koentji binary and generator,
verifies the signed manifest from public trust, and exercises activation,
renewal, exact retries, both legacy routes, and a signed revocation denial over
real HTTP sockets. It uses only the disposable Rust test database and removes
its temporary keys and process on completion.

## Dependency security and remaining release gates

Run the full, unfiltered dependency audit for each release. The validation
record preserves the remediation and advisory results for each tested revision.
[Verification guide](../ARCHITECTURE.md#verification-guide) · [Validation record](auth-v3-validation.md)
