# Koentji architecture

Koentji serves two authentication protocols and an administrative UI on
[koentji.lorongdimensi.com](https://koentji.lorongdimensi.com/).
**The protocols share license state but run in separate deployments.** A UI
release can roll out independently of v3. A change to the shared license
schema or revocation policy needs verification across all three API versions.

[Topology](#production-topology) · [Code map](#bounded-contexts-and-code-boundaries) · [Web app](#web-application) · [Operations](#operations) · [Release](#build-and-release) · [Tests](#verification-guide)

## Production topology

As of 18 December 2026, Traefik selects the backend by path in the RKE2
`koentji` namespace. The more specific `/v3` prefix takes precedence over `/`.

```text
koentji.lorongdimensi.com
  └─ Traefik
      ├─ /v3           → koentji-v3 × 3 → PostgreSQL primary
      │                                → OpenBao runtime keys
      └─ / and /pkg    → koentji × 3    → PostgreSQL primary
                                       → ClickHouse (optional analytics)
```

| Workload | Deployed source | Responsibility | SQLx pool limit per pod |
| --- | --- | --- | --- |
| [`koentji`](src/main.rs) | `v0.8.0` at `7b16b7239419` | Public pages, admin UI, Leptos server functions, v1/v2, API docs and migrations | 20 |
| [`koentji-v3`](src/bin/koentji-v3.rs) | `auth-v3-ed8a154f32f5` | Manifest, challenges, activation, recovery and lease renewal | 3 |

Each Deployment targets one replica per node in steady state and rolls with
`maxSurge: 1` and `maxUnavailable: 0`. Both connect to `koentjilab` on the
CloudNativePG PostgreSQL 18 cluster `database/main` through
`main-rw.database.svc.cluster.local`.

The main binary registers v3 routes for the shared API surface. Production
keeps **`AUTH_V3_PROVIDER=disabled` and `AUTH_V3_ISSUANCE_ENABLED=false`**
on that Deployment. The dedicated backend uses `AUTH_V3_PROVIDER=openbao`
and `AUTH_V3_ISSUANCE_ENABLED=true`. It issues all v3 leases. Removing
the `koentji-auth-v3` Ingress sends valid v3 requests to the disabled
handler, which returns 503. Clients must choose their protocol explicitly.

See the [AMM manifests](https://github.com/rizquuula/amm-infra/tree/main/manifests/koentji)
for image digests and routing rules. The [deployment record](docs/auth-v3-validation.md)
lists release checks and rollback results by date.

## Bounded contexts and code boundaries

| Context | Entry point | Where decisions live |
| --- | --- | --- |
| Legacy authentication | [Actix HTTP adapter](src/interface/http/auth_endpoint.rs) | [`AuthenticateApiKey`](src/application/authenticate_api_key.rs) coordinates the repository and cache. [`IssuedKey::authorize`](src/domain/authentication/issued_key.rs) evaluates policy without I/O. |
| Key management | [Leptos key service](src/server/key_service.rs) | [Application commands](src/application/) implement individual lifecycle operations. The composite edit still uses SQL directly. |
| Admin access | [Login and logout](src/auth.rs) | [Admin domain](src/domain/admin_access/) checks credentials and login attempts. [Session middleware](src/admin_session.rs) handles cookies. |
| Installation authentication | [v3 server](src/auth_v3/mod.rs) | `V3Server` coordinates the JOSE protocol, SQL transactions and `V3KeyProvider`. |
| Reporting | [Server functions](src/server/) | Dashboard queries use PostgreSQL. Analytics combines ClickHouse aggregates with PostgreSQL metadata. |

Keep Actix parsing and response types at the HTTP boundary. Legacy use cases
depend on [domain ports](src/domain/authentication/) for persistence, cache
invalidation, history and telemetry. Wire their [adapters](src/infrastructure/)
at startup. The v3 server and administrative read queries use SQLx directly,
so changes there also need integration tests against PostgreSQL.

## Legacy authentication and quota

`POST /v1/auth` and `POST /v2/auth` share `run_auth_request`. The v2 route
is a compatibility alias. Both preserve the same success envelope and
bilingual denial messages. See the [request example and HTTP status codes](README.md#public-api)
and [OpenAPI document](https://koentji.lorongdimensi.com/api-docs/openapi.json).

1. The adapter reads `auth_key`, `auth_device` and optional `rate_limit_usage`.
   Missing or nonpositive usage defaults to one unit. Positive fractional
   usage is valid.
2. The [PostgreSQL repository](src/infrastructure/postgres/issued_key_repository.rs)
   locks the matching `authentication_keys` row. It checks time after the
   lock is acquired, using the later of request time and database time.
3. The domain checks revocation, then expiry, then available quota. An elapsed
   window refills from the configured allowance using `rate_limit_updated_at`.
   Spending exactly the remaining balance succeeds. The transaction persists
   fractional usage, while the response rounds `rate_limit_remaining` up to
   an integer.
4. If the pair is unknown, either endpoint can claim an existing unbound
   row with `device_id = '-'`. A successful claim triggers a fresh authorization
   transaction. Another operation could have revoked or reassigned the row
   in between. A claim never creates a license.

The unique constraint covers `(key, device_id)`. Several rows can share a
credential. Administrative updates and quota debits lock the same row.
After a revocation commits, every replica rejects new requests, even with
a stale Moka entry. The process-local cache cannot authorize a request.
Successful requests also avoid restoring a stale snapshot after eviction.

## Auth v3 production pilot

The production pilot is opt-in. Deploying the server does not enroll
customers. Add-ons receive the [public trust bundle](docs/auth-v3-production-trust.json)
through their own trusted release channel. They verify the manifest against
that root and minimum epoch before disclosing a credential.

Production accepts all valid add-on IDs through the signed `*` scope introduced
at epoch 8. Clients always send a concrete ID. A license row can have one
active installation. Switching add-ons requires a reset and fresh keys.

| Step | Contract |
| --- | --- |
| `GET /v3/keys` | Fetch the root-signed compact JWS manifest containing the online public keys. |
| `POST /v3/challenge` | Obtain a signed challenge bound to the product, operation and client nonce. It expires within 60 seconds. |
| `POST /v3/activate` | Present an existing credential and separate installation signing and encryption keys. Enrollment returns an identity and first lease. Recovery with the same keys and a fresh challenge returns a receipt requiring a new auth call. |
| `POST /v3/auth` | Prove possession of the registered signing key without resending the license. The server returns a signed lease encrypted to the installation. |

Activation and renewal use an installation-signed JWS inside a JWE. The server
commits challenge consumption, the encrypted result and required security
history together with the corresponding state change. For ten minutes, an
exact retry for the same license and request ID returns the original ciphertext
and deadline. Changing the signed bytes under that ID conflicts. Retrying
cannot extend a lease.

### Compatibility and revocation

- [Migration 012](migrations/012_auth_v3_installation_product.sql) binds each
  installation to one product. The signed manifest can authorize an exact ID
  or all add-ons with `*`. Challenges and signed results always carry the
  concrete ID in both `product` and `aud`.
- A license row supports one active v3 installation. [Migration 010](migrations/010_auth_protocol_coexistence.sql)
  keeps `protocol_floor` at 1. Enrollment leaves eligible v1/v2 access and
  the balance intact. Each new successful `/v3/auth` renewal consumes one unit
  from that row using the same quota ledger and database lock as v1/v2.
  The charge commits with the encrypted result. Challenges, recovery and
  exact retries are free. Public request limits apply separately.
- A first legacy claim of the unbound device preserves the installation.
  The legacy writer marks this claim inside the transaction so the database
  can distinguish it from an explicit reassignment, which retires the
  installation. Older writers that omit this marker can retire an installation
  during first use.
- `V3Server::reset_installation` is an operator integration point for v3
  only. It has no public HTTP route. A reset advances the license authorization
  epoch and requires fresh installation keys for re-enrollment.
- Revocation blocks new authorizations across all versions. An offline lease
  remains usable until its signed deadline, at most five minutes from issuance
  and never beyond the license expiry.

The [server contract](docs/auth-v3-server.md), [crypto profile](docs/auth-v3-crypto-profile.md)
and [add-on guide](docs/addon-v3-integration.md) define the wire format and
client verification rules.

### Trust, signing and renewal

| Component | Role |
| --- | --- |
| Runtime OpenBao in `openbao` | Three voters use Shamir unseal and provide Transit operations. The v3 workload authenticates with a projected Kubernetes identity. Transit signs online messages and unwraps the request decryption key and verifier pepper for use in process memory. |
| `koentji-signer` in `koentji` | An isolated, single-voter OpenBao instance holds the non-exportable manifest signing key. It uses wg50 Transit for automatic unseal. Only this signer depends on wg50 for unseal. |
| `koentji-manifest-renewal` | A Kubernetes CronJob checks every ten minutes. At eleven hours or less remaining, it signs the next epoch with 23 hours of forward validity and ten minutes of overlap. It conditionally updates `koentji-v3-live` against the previous version. |

The [v3 binary](src/bin/koentji-v3.rs) loads the public trust pin at startup
and checks the projected configuration every five seconds in normal operation.
It validates a replacement, checks the input again and promotes the new
binding in PostgreSQL before swapping the in-memory provider.

[Migration 011](migrations/011_auth_v3_runtime_binding.sql) extends
`auth_v3_manifest_epoch` with a persistent issuance switch and pepper identity.
The registry binds the root thumbprint, manifest epoch and hash, and pepper
version and commitment. Every guarded transaction, including a manifest read,
holds a shared lock through commit. Promotion waits for those transactions.
A lagging replica can return 503 on v3 until it sees the new generation.
Restarting a pod cannot reopen disabled issuance or replace the bound pepper.

## Administration and persistence

### Admin access

Production uses a single administrator with an Argon2id password hash.
[Login](src/auth.rs) checks both username and password. The per-process
`LoginAttemptLedger` tracks five failures per IP in a five-minute sliding
window. It uses `X-Real-IP` with a socket-peer fallback. A locked attempt
returns `Ok(false)`. This limit is local to a replica and independent of
the legacy API's 429 response.

The encrypted, authenticated `koentjilab_session` cookie is `HttpOnly`,
`SameSite=Lax`, scoped to `/` and controlled by `COOKIE_SECURE` (on in
production). Writes set a 24-hour browser lifetime. Reads do not extend it.
Logout clears the browser cookie. Stateless sessions have no server-side
record that could invalidate a previously copied cookie.

### Key changes and history

[Protected server functions](src/server/mod.rs) call `require_admin()`.
Creation, revocation, restoration and quota reset dispatch to `IssueKey`,
`RevokeKey`, `UnrevokeKey` and `ResetRateLimit` respectively. The composite
`update_key` function edits the row directly. Successful changes invalidate
local cache entries, including both device bindings on reassignment. A
repeated revoke preserves the first `deleted_at` timestamp.

On **API Keys**, the badge before each key shows the last version that
granted access on that license row. A successful v1/v2 login, first v3
enrollment or fresh v3 renewal records the version in its transaction.
Denied requests, exact retries, recovery receipts and administrative resets
preserve the recorded version. Until the first recorded login, an active
enrollment displays **v3** and the legacy fallback displays **v1/v2**.

Apply [migration 013](migrations/013_last_auth_version.sql) before upgrading
either writer. The dedicated issuer checks the new column at startup.
Older binaries tolerate the column but leave it unchanged during rollback.

**V3 Device** shows the active installation ID when enrolled.
**Reset** means an earlier installation was retired. **Not enrolled** means
the license has no v3 enrollment history. The legacy **Device ID** can
remain **Unclaimed** while v3 is enrolled.

**Reset Device** [resets both bindings](src/server/device_reset.rs) in one
transaction. It checks the displayed bindings under the license lock, sets
the v1/v2 device to `-`, retires the active v3 installation even when the
legacy device was already unclaimed, and records the authenticated admin.
If another row with the same credential already occupies the unclaimed slot,
the reset fails without changing either binding. The next eligible v1/v2
device can claim the key. V3 requires fresh installation keys. Quota,
subscription, expiration and revocation status stay unchanged.

| PostgreSQL state | Consistency rule |
| --- | --- |
| `authentication_keys`, `subscription_types`, `rate_limit_intervals` | License rows carry device, lifecycle and quota state. Subscription and interval tables supply shared configuration. |
| `admin_key_preferences` | The session username identifies the saved Hide revoked setting. A missing row defaults to showing all keys. |
| `security_audit_log` | [Lifecycle triggers](migrations/007_security_audit_log.sql) and v3 security events commit with their mutations. A failed required insert rolls back the transaction. An operation marker distinguishes a manual quota reset from routine consumption. |
| `audit_log` | Application commands can publish optional dashboard history through `AuditEventPort` after a successful operation. Failure here does not undo the change. |
| `auth_v3_license_state`, `auth_v3_installations` | The verifier, per-license authorization epoch and installation keys belong to one license row. This epoch is independent of the global manifest epoch. |
| `auth_v3_challenges`, `auth_v3_results`, `auth_v3_limits` | Replicas share challenge consumption, retry responses and abuse counters. |
| `auth_v3_manifest_epoch` | All v3 replicas must agree with the accepted provider identity and issuance state. |

[`build.rs`](build.rs) embeds [PostgreSQL migrations](migrations/) and
[ClickHouse DDL](clickhouse/migrations/) separately. At startup the main
binary applies pending PostgreSQL migrations under a transaction-scoped
advisory lock. Schema changes and migration ledger entries commit together.
Lock waits are capped at five seconds and statements at sixty seconds,
preserving stricter limits. The dedicated v3 binary runs no migrations.

## Web application

[`App`](src/app.rs) defines the Leptos routes. Actix serves HTML on the
initial request and the WebAssembly bundle hydrates it in the browser.

| Surface | Routes and data |
| --- | --- |
| Public site | `/`, `/quickstart`, `/about`, `/terms` and `/privacy` |
| API reference | `/docs/` and `/api-docs/openapi.json` share [legacy](src/auth_contracts.rs) and [v3](src/v3_contracts.rs) schemas with the offline reference. HTTP handlers enforce the contracts. |
| Administration | `/login`, `/dashboard`, `/keys`, `/subscriptions`, `/limits-interval` and `/analytics` use Leptos server functions. |

The [shell](src/ui/shell/) and [shared controls](src/ui/design/) use
[Tailwind](tailwind.config.js) and [CSS custom properties](style/common.css).
[Appearance preferences](public/js/appearance.js) use `data-theme` for light
and dark modes. The browser keeps theme and navigation preferences in
`localStorage`. The [keys page](src/ui/keys/page.rs) keeps search, page,
subscription and status in URL parameters so navigation preserves filters.
**Hide revoked** is saved per admin username in PostgreSQL by the
[key service](src/server/key_service.rs) using [migration 014](migrations/014_admin_key_preferences.sql).
It defaults to off. Selecting **Revoked** temporarily overrides the preference.
Clearing filters restores the saved view.
The [shared modal](src/ui/design/modal.rs) manages keyboard focus, Escape
and focus restoration so individual pages can reuse the same behavior.

Production serves content-hashed CSS, JavaScript and Wasm under `/pkg`
with immutable caching. The HTML shell uses the build's `hash.txt`. Scripts
under `/assets/js` get separate build-time query versions. Roll out the
shell and its matching assets together.

### Analytics

The legacy HTTP adapter emits [`AuthEvent`](src/domain/authentication/auth_event.rs)
without waiting for ClickHouse. The [sink](src/infrastructure/clickhouse/auth_event_sink.rs)
queues up to 10,000 events. A batch closes at 1,000 events or one second
after the first event. The sink writes `key:<id>` and `device:<id>` from the license row ID, or `unknown`
when unresolved. New events omit the raw credential and caller's device
string. This change does not rewrite older rows. [`auth_events`](clickhouse/migrations/0001_auth_events.sql)
has a 90-day TTL. Queue saturation or a failed write can leave gaps.

The [analytics service](src/server/analytics_service.rs) combines traffic,
denials, latency percentiles and quota usage with PostgreSQL metadata.
Leptos resources deliver these aggregates to the browser. Chart.js draws the
[dashboard](public/js/charts.js) and [analytics](public/js/analytics_charts.js)
canvases. Empty traffic buckets show zero while missing latency stays a gap.
Analytics auto-refresh starts off and skips hidden tabs when enabled.

### Standalone preview

[Compile-time service selection](src/lib.rs) gives `make mock` a standalone
client-rendered Wasm build with [fictional data](src/mock/) in per-tab
`sessionStorage`. `make mock-serve` serves an existing bundle with Node.
The preview needs no live API or database. SSR and hydration builds always
select real services, even when the mock feature is also enabled.

## Operations

### Health and observability

| Signal | Main deployment | Dedicated v3 deployment |
| --- | --- | --- |
| Liveness | `/healthz` without a database query | `/healthz` without a database query |
| Kubernetes readiness | `/readyz` runs `SELECT 1` with a two-second timeout | `/v3/keys` exercises the active provider and SQL binding. The binary also exposes an internal `/readyz`. |
| Request visibility | [Access middleware](src/infrastructure/telemetry/) emits structured `http_access` logs and echoes `X-Request-Id`. It accepts 1–128 printable ASCII bytes or generates a UUIDv7. | Traefik supplies HTTP metrics. The dedicated binary does not install the main access-log or request-ID middleware. |

The [six Prometheus rules](https://github.com/rizquuula/amm-infra/blob/main/manifests/monitoring/koentji-v3-alerts.yaml)
watch renewal and backup freshness, signer readiness, wg50 client certificate
expiry, available v3 replicas and repeated v3 server errors. These signals
come from cluster and ingress metrics. Neither binary exposes `/metrics`.

### Backups and recovery

- The daily PostgreSQL dump stays on a node-local PVC on `kube-a` for seven
  days. Losing that volume can also lose those dumps.
- Separate hourly jobs verify and encrypt OpenBao Raft snapshots with age,
  upload them to Cloudflare R2 and check the downloaded ciphertext. These
  snapshots exclude PostgreSQL, Kubernetes Secrets and file audit logs.
- The workloads still consume Kubernetes configuration and Secrets, including
  the database connection from `koentji-env`. Keep private material out of
  source control, local workspaces and logs. Recovery also depends on access
  to the runtime Shamir material, wg50 and the backup decryption key.

After a restore, reconcile the accepted manifest epoch and license state
before resuming issuance. Follow the [OpenBao runbook](https://github.com/rizquuula/amm-infra/blob/main/docs/machine/procedural/openbao.md)
and [v3 renewal and recovery procedure](https://github.com/rizquuula/amm-infra/blob/main/docs/machine/procedural/koentji-v3-renewal.md).
For a v3 image rollback, restore the previous verified backend digest.
To disable v3 entirely, remove the dedicated Ingress and stop only
`koentji-v3`. Preserve the registry, installation state, signer storage and
accepted configuration. Verify v1 and v2 independently.

### Build and release

[GitHub Actions](.github/workflows/) has no branch or tag push triggers.
Test and Lint run when a pull request targeting `main` opens or reopens.
Later revisions need manual runs. Build, E2E and Release are manual only.

The web binary owns [schema migrations](migrations/). Before promoting the
issuer, verify [product binding](docs/auth-v3-server.md#upgrading-an-issuer-that-predates-product-binding)
and [version tracking](migrations/013_last_auth_version.sql) are in place.
The web app also needs [migration 014](migrations/014_admin_key_preferences.sql)
to save **Hide revoked**. Preserve the schema and saved state on rollback.

- For an approved web release, match the crate version and lockfile to the
   `v*.*.*` tag. Set `TAG` to the pushed tag and run
   `gh workflow run release.yml --ref "$TAG"`.
   [Release](.github/workflows/release.yml) builds the [main image](Dockerfile)
   for Linux amd64, publishes the tag and `latest` using the `CR_PAT` repository
   secret, and creates a GitHub Release.
- Build the dedicated backend separately from a clean tree using
   [`Dockerfile.v3`](Dockerfile.v3) and `auth-v3-<source>`. Both builds use
   the private `ghcr.io/rizquuula/infra-ghcr-io-rizquuula-koentji` package.
   Never publish releases to the historical public `ghcr.io/rizquuula/koentji` package.
- Image publication and deployment are separate steps. Pin the verified
   Linux amd64 child digest in the relevant AMM manifest. Preserve
   `ghcr-regcred` for private pulls. Follow the [AMM release runbook](https://github.com/rizquuula/amm-infra/blob/main/docs/machine/procedural/koentji-release.md)
   for cutover, verification and rollback. The old `10-postgres.yaml`
   StatefulSet is obsolete. Apply only reviewed files.

## Verification guide

Use [`make check`](Makefile) for formatting, Clippy and Rust tests.
The [database harness](tests/common/db.rs) resets shared tables. Use a
disposable PostgreSQL database and keep the serial execution configured by
`make test-rust`. The [Docker instructions](docs/auth-v3-validation.md#reproduction)
isolate the Rust suite. Follow the [browser and API setup](end2end/README.md)
before running `make test-e2e` separately.

The [unfiltered dependency audit](.github/workflows/lint.yml) is a separate
check. Keep the complete lockfile scan enabled without ignores. The [validation
record](docs/auth-v3-validation.md#dependency-remediation-evidence-at-5559dc7)
documents the retained Windows advisory RUSTSEC-2026-0443 for `actix-files`
0.6.10. Report the failed audit separately from the Linux Docker build.

| Change | Regression coverage |
| --- | --- |
| Legacy policy, binding or quota | [Cross-replica revocation](tests/auth_revocation_consistency.rs), [concurrent consumers](tests/postgres_issued_key_repository.rs), [quota arithmetic](tests/rate_limit_atomic.rs) |
| Admin commands and sessions | [Lifecycle commands](tests/key_management_use_cases.rs), [transactional audit](tests/security_audit_log.rs), [cookies](tests/admin_session.rs), [key list preferences](tests/key_list_preferences.rs) |
| Schema or coexistence | [Atomic migrations](tests/migration_atomicity.rs), [lock bounds](tests/migration_runner_bounds.rs), [protocol coexistence](tests/auth_protocol_coexistence_migration.rs) |
| V3 trust and protocol | [Runtime binding](tests/auth_v3_runtime_binding.rs), [OpenBao provider](tests/auth_v3_openbao_provider.rs), [protocol tests](tests/auth_v3_e2e.rs), [live HTTP](tests/auth_v3_live_http.rs), [independent Go client](tests/interop/auth_v3/) |
| Telemetry and readiness | [Redaction](tests/auth_telemetry_redaction.rs), [ClickHouse sink](tests/clickhouse_sink_smoke.rs), [health endpoints](tests/health_endpoints.rs) |
