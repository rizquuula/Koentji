# Auth v3 validation and deployment record

**Production on 18 December 2026 (Asia/Jakarta)**

The [web deployment](#saved-key-visibility-on-18-december-2026) runs v0.8.0.
The independent issuer serves v3 from `ed8a154f32f5`. Eligible keys can use
v1, v2 and v3. Each successful new renewal costs one shared quota unit.
See the [production topology](../ARCHITECTURE.md#production-topology)
and [current server contract](auth-v3-server.md) for operating guidance.

| Question | Evidence |
| --- | --- |
| What changed in the web app? | [Saved visibility](#saved-key-visibility-on-18-december-2026) and [API version badges](#api-key-badges-on-18-december-2026) |
| When did renewals start consuming quota? | [Device reset and shared quota](#device-controls-and-shared-quota-on-18-december-2026) |
| When did production start serving v3? | [Pilot activation](#production-pilot-on-14-december-2026) and [add-on scope](#production-release-on-17-december-2026) |
| Which earlier checks still apply? | [Coexistence](#current-coexistence-policy-verified), [dependency audit](#dependency-remediation-evidence-at-5559dc7) and [release limits](#release-limits) |
| How do I repeat the server checks? | [Reproduction](#reproduction) |

Results below describe the named build and date. Historical file names
under `.plans/` refer to local evidence outside the repository.

## Saved key visibility on 18 December 2026

[Koentji v0.8.0](https://github.com/rizquuula/Koentji/releases/tag/v0.8.0)
upgraded only the web Deployment to `7b16b7239419`. The dedicated v3
issuer stayed on `ed8a154f32f5`. The [tagged tests](https://github.com/rizquuula/Koentji/actions/runs/50301265786)
passed, including preference isolation and Rust-to-Go interoperability.
The [release](https://github.com/rizquuula/Koentji/actions/runs/50301260639)
and Docker build passed. The [audit](https://github.com/rizquuula/Koentji/actions/runs/50301270481)
still flagged the Windows advisory RUSTSEC-2026-0443 for actix-files.
The dependency versions stayed unchanged.

On a fresh isolated restore, migration 014 preserved licenses, installations
and the registry. The v0.8.0 image rejected an unauthenticated preference
write and passed repeated saves, status overrides, quota and device reset
checks. The v0.7.0 rollback image retained the saved preference. In a
separate browser fixture, Hide revoked persisted through reload, returned
to page one and left expired keys visible. The dropdown labels fit at 375 px.

All six steady replicas were ready with zero restarts. Public browser assets
matched the tested image byte for byte. All 84 IPv4 rollout probes and final
IPv4 and IPv6 probes passed. Synthetic production checks verified v1/v2/v3
version tracking, shared quota, exact replay and denials before and after
switching back to the permanent web replicas. All test credentials were
retired. Signed epoch 10 matched every issuer, the registry and public HTTPS.

## API key badges on 18 December 2026

[Koentji v0.7.0](https://github.com/rizquuula/Koentji/releases/tag/v0.7.0)
and the independent issuer were built from `ed8a154f32f5`. The
[test workflow](https://github.com/rizquuula/Koentji/actions/runs/50295131325)
passed 363 Rust tests and Rust-to-Go interoperability. The
[release](https://github.com/rizquuula/Koentji/actions/runs/50295126406)
and Docker build passed. The [audit](https://github.com/rizquuula/Koentji/actions/runs/50295137048)
still flagged the Windows advisory RUSTSEC-2026-0443 for actix-files 0.6.10.
Only the application version changed in the lockfile.

A fresh managed backup restored into isolated PostgreSQL 18. Migration 013
left existing keys, installations and the registry unchanged. Both v0.7.0
and v0.6.0 passed administrator session, quota and device checks on the
expanded schema. Reset Device preserved the version and balance. A browser
using the release image and synthetic rows verified the inline badges and
both fallback labels in light and dark themes.

Production applied 013 before either rollout. A synthetic request on the old
issuer failed in transport before enrollment. The repeat passed on schema
013. Both temporary and permanent v0.7.0 replicas passed the same public
exercise. The recorded version followed v1, v2, first v3 enrollment, v2,
fresh v3 renewal and v1. The shared balance went from five to zero. Exact
replay and denied requests preserved the last version and balance. All
synthetic credentials and enrollments were retired.

Each deployment had three ready endpoints on A/D/E with zero restarts.
Epoch 10 matched the signed public response, registry and each issuer.
Four of 160 public probes timed out. Direct replica checks passed and
ingress metrics showed no increase in 5xx responses. A separate version
check passed 15 of 15 times over IPv4 and 14 of 15 over IPv6 from the
release host. All 24 final probes across both address families passed.
The cause of the intermittent timeouts remains unconfirmed.

## Device controls and shared quota on 18 December 2026

[Koentji v0.6.0](https://github.com/rizquuula/Koentji/releases/tag/v0.6.0)
and the independent v3 issuer were built from `2823f2dba898`. Each verified
Linux amd64 image ran on A/D/E with three ready endpoints and zero restarts.
Only the dedicated issuer serves v3. Signed manifest epoch 10 matched the
database, all replicas and public HTTPS. The release kept migration 012.

A fresh backup restored in isolated PostgreSQL 18.7. The v0.6.0 and v0.5.0
images passed admin session, first claim, quota and wrong-device checks.
On v0.6.0 the admin list exposed a synthetic installation ID. Reset Device
cleared both bindings, preserved quota and recorded one audit event.
The public website served the matching browser assets and updated API guide.

A temporary track kept the v3 versions separate during the switch. Production
checks with synthetic licenses confirmed one unit per successful renewal,
byte-identical replay, HTTP 429 at zero, signed binding denial and shared
v1/v2 usage. All test licenses and installations were retired. One health
probe timed out before the web switch. Later probes passed and ingress
metrics showed no increase in server errors.

The [test suite](https://github.com/rizquuula/Koentji/actions/runs/50291734253)
and [release](https://github.com/rizquuula/Koentji/actions/runs/50291730077)
passed. The [lint workflow](https://github.com/rizquuula/Koentji/actions/runs/50291741150)
passed its Docker build and failed its dependency audit on the retained
Windows advisory RUSTSEC-2026-0443 for actix-files 0.6.10. Dependencies
were unchanged from v0.5.0.

The releases recorded below predate [shared renewal quota](auth-v3-server.md#renewal-quota). Their unchanged v3 balances describe those builds.

## Production release on 17 December 2026

[Koentji v0.5.0](https://github.com/rizquuula/Koentji/releases/tag/v0.5.0)
and its separate v3 backend were built from `5b4d36f3bdd0`. Each workload ran
three ready replicas with the expected private Linux amd64 digest. The main
workload kept v3 disabled. The [web guide](https://koentji.lorongdimensi.com/quickstart?version=v3)
and OpenAPI schema use generic examples.

Migration 012 preserved the original product on historical installations.
On an isolated restore, both v0.5.0 and the v0.4.0 UI rollback image passed
administrator session, first claim, device and quota checks. Keep the expanded
schema and the v3 registry when rolling back the UI.

Manifest epoch 8 introduced the signed wildcard scope for all valid add-on IDs.
The public endpoint and all three v3 replicas served identical signed bytes.
The public root and online keys were unchanged. A client must verify the
current signature, scope, epoch and validity window even after a renewal.

A synthetic license enrolled, renewed and returned identical ciphertext on
exact retry. A second add-on received a signed binding denial. After an
operator reset it enrolled with new keys and passed the same renewal checks.
V1 and v2 consumed one unit each before and after enrollment. V3 left the
quota unchanged. Wrong-device, over-quota, expired and revoked legacy requests
were denied. The test license and installations were retired.

The [release tests](https://github.com/rizquuula/Koentji/actions/runs/50006919968)
and Docker build passed. The [dependency audit](https://github.com/rizquuula/Koentji/actions/runs/50006923891)
failed on the retained Windows advisory for `actix-files` 0.6.10
([RUSTSEC-2026-0443](https://rustsec.org/advisories/RUSTSEC-2026-0443.html)).
It also flagged `chrono` and `paste` as unmaintained and the locked 1.0.229
releases of `serde`, `serde_core` and `serde_derive` as yanked.

## Production pilot on 14 December 2026

Only `/v3` routes to the three dedicated `koentji-v3` replicas, one per node.
The legacy pods retained their UIDs, configuration and zero restart counts.
Source `1f9358912092` was built using `Dockerfile.v3`. The private Linux amd64
child digest is `sha256:50c708a6aed1927eaa70aa0664f799fdae5985abf441cea6bf1e1e52ee219fa2`.
No new legacy release or database migration was needed.

The [approved public trust bundle](auth-v3-production-trust.json) supersedes
the expired pre-pilot authority. The separate OpenBao manifest signer uses
wg50 Transit for unseal. The original three voters still serve runtime keys.
Kubernetes checks every ten minutes and renews after about twelve hours.
The first deployed manifest was epoch 2. All three pods, the public endpoint
and a restored SQL registry agreed on its SHA-256
`02ce3969c8ed4c6e5383747f951dc1b4c0d9d3c4c58a80add181515b20c4320d`.
An older replica can return v3-only 503 during projection convergence.

A PostgreSQL 18 rehearsal passed before the live promotion. The first legacy
probe sequence included one database pool timeout on a v2 wrong-device request.
Per-node retests passed. The first v3 enrollment returned 503 and the dedicated
Ingress was removed. A direct v3 request also returned 503 before passing on
retest. The cause of those v3 responses was not established. No deadlines were
relaxed. All replicas subsequently passed signed challenge, activation,
renewal and exact retry checks. After reopening the route, the Go consumer
verified the public enrollment, lease, renewal and identical retry ciphertext.
The same synthetic license retained exact v1/v2 quota before and after enrollment
(100 → 98 → 96). Wrong-device, over-quota, expired and revoked checks passed.
All test credentials and installations were retired. No customer was enrolled.

The pilot rollback plan called for removing the dedicated Ingress and stopping only the v3 backend.
For image rollback or a full shutdown, follow the [current recovery procedure](../ARCHITECTURE.md#backups-and-recovery).
Preserve the SQL registry, license state, signer storage and verified provider generation.

## Production foundation deployed: 7 December 2026

Release `v0.3.0`, source `957878541cf996dbcbae4b8c62ad40c0bb300802`, was deployed
with three Ready replicas, one per node. The
[source Test workflow](https://github.com/rizquuula/Koentji/actions/runs/47832002716)
and [Release workflow](https://github.com/rizquuula/Koentji/actions/runs/47832045043)
passed. The release publishes only to the existing private package
`ghcr.io/rizquuula/infra-ghcr-io-rizquuula-koentji`; the publicly pullable historical
canonical package is unused by the deployed release. Both the app Deployment
and backup CronJob require namespace pull Secret `ghcr-regcred`.

The published Linux/amd64 artifact is identified by:

- Index: `sha256:8e0a3fbd0fa1907c23073b52dd44cdb24336c10ef1fc1068e2e7ea8742e3c9e0`.
- Deployed child: `sha256:b3eab0265a0e36ce26077f1bdf48534213a60126589a76494fa3d3f192ae7076`.
- Configuration: `sha256:e76fc97e391dd95f6948cdbb2a743b543d791c561bc1dba3ed99465722a12176`.

Authenticated child pulls succeeded. Anonymous manifest requests and the
correctly scoped anonymous token request were denied with 401. The actual
published image ran as UID 1001 and returned `0.3.0` from `/version`.

| Release and deployment check | Observed result |
| --- | --- |
| Published-image v1/v2 APIs with real disposable ClickHouse | 37/37 passed on each route |
| Published-image browser regression | 47 authenticated Chromium, 31 guest/authentication Chromium, and 18 WebKit smoke cases passed: 96/96 total |
| Published-image TypeScript and disabled-v3 checks | `tsc --noEmit` passed; all four v3 routes returned 503 with provider/issuance disabled |
| Fresh managed PostgreSQL 18 backup and isolated restore | Passed: gzip integrity, original owner/grants, application-role migrations 007–011, unchanged existing license rows, and synthetic authorization/audit writes |
| Guard-aware rollback on restored schema 011 | Published private `rollback-4d4d4c2` became ready and passed v1/v2, wrong-device and exact-quota checks with v3 disabled |
| Live rollout and legacy authorization | Three Ready replicas, one per node; live synthetic v1/v2 quota, wrong-device, revoked and expired cases passed |
| Post-rollout HTTPS availability probe | 102/102 requests using the Go user agent returned 200 |
| OpenBao foundation and runtime identity | Three voters, TLS and Kubernetes auth established; independent TokenReview and ES256 signing passed with one follower sealed; the same ServiceAccount name in the wrong namespace returned 403; manual unseal recovered all three voters |
| OpenBao bootstrap-root retirement | Revoked bootstrap root returned 403 while scoped operator access continued |
| R2 snapshot and fenced recovery | An earlier encrypted bootstrap snapshot passed the fenced restore; a fresh encrypted R2 snapshot after root revocation was verified, without claiming it was the restored copy |

All 170 published-image Playwright cases passed without retries, flakes or
skips, using disposable PostgreSQL 18.6 and real ClickHouse. Independent Go also
verified the existing Rust JOSE vector. This published-image run used disabled
v3; the real TLS OpenBao packaged protocol evidence below belongs to the prior
candidate with unchanged provider wire code. It does not establish an enabled
production v3 application flow. All regression containers, databases, cookies
and raw browser reports were removed.

The rollback tag preserves the previously tested artifact without changing
`latest`: index `sha256:81b01e1d24031adca1d035fc615cfdfb2e6737915e3b57a8059453f0438d794e`,
Linux/amd64 child
`sha256:2057b77c8f0e19820dc31f25d643feedea96e8491e6dafbdfdbfa23fcf747ab2`.
It contains the runtime-binding and coexistence guards; the historical
`v0.2.18` release remains unsuitable as a complete v1/v2 fallback.

A separate Python-user-agent HTTPS probe received Cloudflare 403 responses.
That edge-policy response is not a valid measure of origin availability and
is excluded from the 102/102 availability result.

At this stage, migration 011 had been applied and production had zero
v3 license-state, installation and manifest-registry rows. Epoch 1 had
been published with both v3 switches off. Manifest renewal and custody
were pending. The restored authority stayed isolated from application
tests. The [14 December pilot](#production-pilot-on-14-december-2026)
subsequently enabled issuance on a separate backend.

The user explicitly skipped administrator MFA for this deployment and accepted
use of the existing R2 credential. MFA is therefore not represented as a
completed control or a pending deployment approval. The existing administrator
session limitations remain recorded under Release limits. OpenBao signing
stays inside Transit; the accepted wrapped-software exception still unwraps the
separate decryption key and pepper into Koentji memory.

Sanitized local release evidence: `.plans/release-v0.3.0-artifacts.json`,
`.plans/release-v0.3.0-packaged-playwright-summary.json`,
`.plans/release-v030-managed-backup-restore.json`,
`.plans/release-v030-live-legacy.json` and
`.plans/release-v030-go-http-health.json`; the excluded Python probe is recorded
in `.plans/release-v030-http-rollout.json`. Operational state and recovery
procedures are recorded in the infra repository's Koentji/OpenBao runbooks and
dated cluster history; protected snapshot contents and credentials are excluded
from this record.

## Pre-deployment OpenBao provider verification: 7 December 2026

The opt-in `openbao` provider is implemented. It preserves the secure-cookie
posture, signs through a pinned non-exportable ES256 Transit key version, and
unwraps the separately wrapped P-256 recipient key and credential pepper into
Koentji memory. This is the user-accepted software-key exception. The runtime
configuration contains public trust and ciphertexts, not plaintext keys, pepper,
JWTs or OpenBao tokens. The offline root tool is a separate file-only binary;
its private root never enters the runtime configuration or application image.

The complete locked SSR suite against disposable PostgreSQL **18.6** on the
required Rust **1.91** image passed: **342 tests, zero failures, one existing live
ClickHouse smoke ignored**. Formatting and Clippy with warnings denied also
passed. Eight TLS provider tests cover explicit CA trust, endpoint restrictions,
metadata/signing-version checks, transient failure, token renewal and fresh
projected-JWT login after renewal denial. Three manifest-tool tests exercise
actual commands, protected files, overwrite refusal, invalid claims and bounded
FIFO rejection. Existing v1/v2/v3, transaction, startup and migration regressions
are included in the full run.

A separate disposable test used the actual Rust service, real TLS OpenBao
**2.7.3** with its Kubernetes auth plugin, PostgreSQL 18.6, and the independent Go
consumer. TokenReview used a local TLS stub; this is not evidence of production
Kubernetes identity or network-policy acceptance. Three fresh-license flows
passed activation, renewal and exact retry, same-row v1/v2 before and after v3,
and unchanged business quota from v3. The later flows covered the token renewal
window and revoked-token login with a rotated projected JWT. Successful
`renew-self` behavior is asserted by deterministic TLS mocks; the real renewal
window test demonstrates continuity without distinguishing renewal from login
fallback. Pausing OpenBao produced a sanitized v3 503 with no auth-state, replay,
challenge, registry or durable-audit mutation, while v1/v2 and readiness remained
available. Known fixture secrets were absent from captured runtime logs.

The new dependencies include restricted-feature `reqwest` 0.13.5. A fresh audit
also identified the newly disclosed `serde_json` advisories RUSTSEC-2026-0649 and
RUSTSEC-2026-0650; updating to **1.0.157** removed both. The full, unfiltered audit
still exits nonzero with the previously accepted Windows-only `actix-files`
advisory and two unmaintained warnings. No new audit ignore was added.

The final Linux/amd64 image built successfully and passed the same three Go
protocol/coexistence flows against real TLS OpenBao while running with its
default UID 1001 and a private read-only identity projection. Provider outage,
revoked-token login, quota, sanitized logs and cleanup checks passed. This run
used the packaged binary/assets only; it did not mount source or a host-built
binary into the app. Image ID:
`sha256:81b01e1d24031adca1d035fc615cfdfb2e6737915e3b57a8059453f0438d794e`.
The same image passed the complete packaged API/browser regression against a
disposable PostgreSQL 18.6 database and real ClickHouse:

| Packaged check | Result |
| --- | --- |
| V1 API, including telemetry | 37/37 passed |
| V2 API, including telemetry | 37/37 passed |
| Chromium administrator | 47/47 passed |
| Chromium guest/authentication | 31/31 passed |
| WebKit smoke | 18/18 passed |
| TypeScript | `tsc --noEmit` passed |

All 170 Playwright tests passed without retries, flakes or skips. The local
browser fixture uses HTTP test cookies; this does not establish production
ingress TLS, administrator MFA or origin policy. Initial projection-copy and
ClickHouse initialization races were corrected in the disposable harness and
their failed attempts preserved separately; no product check was weakened.
The final app, browser runner, ClickHouse, disposable databases and session
storage were removed. The separate OpenBao/TokenReview fixtures and synthetic
credential files were also removed after verification.

The infra helper suite passes 16 tests covering custody, live operator-policy
checks, uncertain initialization outcomes and normal manifest renewal. A bounded
600-second renewal overlap keeps older still-valid leases and challenges
verifiable without extending their signed expiry or retry deadline. Independent
Go and the unchanged Rust manifest validator accepted this overlap; expired,
pre-activation and retired-key cases remained rejected. Isolated real TLS
operator tests also verified revocation of bootstrap root, continued scoped
operator access, cross-role rejection and idempotent repeated revocation.

At the end of this pre-deployment verification, no production Kubernetes
deployment, config publication, migration or v3 activation had occurred. The
user confirmed **three OpenBao voters with external S3 backups**, rather than
adding Garage, and was evaluating Cloudflare R2. The actual bucket/endpoint and
retention had not been configured. A read-only R2 bucket-list request with
existing Cloudflare access returned HTTP 403; that did not establish whether R2
was enabled. Dedicated R2 access details were requested at that stage.
Recovery-key custody, audit export/rotation, actual workload identity,
restore/failover drills and the remaining security/client gates were pending.
The production foundation results above supersede the deployment, R2
destination, workload identity and snapshot-restore status.

Sanitized local evidence: `.plans/openbao-final-checks.log`,
`.plans/openbao-server-e2e.json`,
`.plans/openbao-provider-packaged-e2e.json`,
`.plans/openbao-packaged-playwright-summary.json`, plus
`.plans/openbao-dependency-audit-patched.json`. Fixture credentials and customer
rows are not part of these evidence artifacts.

## Pre-deployment readiness safeguards: 7 December 2026

This historical milestone added operational safeguards while the production
key provider was being implemented. V3 was disabled by default; the experimental
file provider refused secure-cookie production mode. No production deployment,
Secret change or live migration was performed during that milestone.

- Startup validates the secure session configuration and a complete Argon2id v19
  administrator PHC, including decoded salt length and usable parameters, before
  opening the database or committing migrations. A plaintext fallback does not
  rescue an invalid production hash. Process tests verify seven invalid settings
  leave an empty disposable database untouched and never log supplied credentials.
- Embedded migrations retain advisory serialization and batch atomicity. Limits
  are transaction-local, at most five seconds per lock and sixty seconds per
  statement, with stricter existing limits preserved. Failure awaits rollback;
  timeout settings do not leak to later pooled requests. These limits are not a
  whole-batch or network deadline. Pending DDL can queue legacy requests while
  SELECT 1 readiness remains healthy.
- Forward migration 011 adds a provider runtime identity and persistent issuance
  fence. Configured v3 transactions take the manifest registry lock first and
  retain it through signing and commit. A trusted promotion fences already-running
  stale services. Hash/root mismatches and replacement peppers or versions fail
  closed. A populated pre-binding trial database requires a separately reviewed
  adoption procedure; no automatic pepper identity is inferred for it.

Verification against disposable PostgreSQL **18.6**, using the required Rust
**1.91** container: **329 tests passed, zero failed, one existing live ClickHouse
smoke ignored**. New coverage includes five runtime-fencing tests, three real
migration-contention/rollback tests, domain credential cases and a real-process
startup test. Rustfmt and Clippy with warnings denied passed. The previous
packaged API/browser and Go runs below remain recorded evidence from their stated
revisions, not new executions of those suites for this milestone.

An additional read-only logical snapshot of the then-deployed schema 006
was streamed directly into an isolated tmpfs PostgreSQL 18.6 container; customer
rows, credentials, SQL dumps and app logs were not printed or saved as host
artifacts. The actual new migration binary applied 007–011 as the non-superuser
application owner, retaining ownership/grants and leaving existing license rows
unchanged. One local migration execution took 0.541 seconds; this does not predict
production lock/load timing. All restored data and temporary resources were removed.

The released `v0.2.18` image served v1 and its first-claim/audit mutation on the
expanded schema. It has **no `/v2/auth` route**, so it cannot be the complete
rollback artifact once the new alias is part of the release contract. The local
`d06d303` coexistence image passed v1/v2, wrong-device and exact-quota checks on
schema 011 with v3 disabled. Both images predate the new runtime guard and are ineligible as active-v3
rollback targets; that rollback floor needs a guard-aware build.

Infra preparation independently passed Kubernetes client validation. Its backup
failure reproduction confirmed that the previous direct redirect could replace a
same-day final backup with a failed dump. The updated script publishes atomically,
preserves the prior file on failure, removes temporary files and skips retention.
Its pinned private amd64 PostgreSQL client was executed and reports 18.6. These
manifest changes had not been applied at that preparation milestone.

The user selected self-hosted OpenBao HA across three nodes and explicitly
accepted **KMS-wrapped software decryption**. Online signing will remain inside
OpenBao; the separate decryption private key is unwrapped in Koentji memory. This
is the plan's software-key exception, not a non-exportability claim. Local OpenBao
2.7.3 tests established ES256 and small three-node Raft operation, but its native
ECDH derivation uses HKDF and is incompatible with the current JOSE Concat KDF.
The provider therefore must not pretend that endpoint is a JOSE decrypt adapter.
Provider implementation, complete TLS/auth/audit sizing and deployment gates
were pending at that milestone. The later provider evidence and production
foundation deployment are recorded above.

Sanitized local evidence is under ignored `.plans/production-*.log`,
`.plans/production-restore-rehearsal.json` and
`.plans/openbao-2.7.3-runtime-findings.json`.

## Current coexistence policy: verified

The tests in this section ran on 3 December 2026 UTC. They verified access
across versions before [renewal charges](auth-v3-server.md#renewal-quota)
and the combined dashboard reset were introduced.

V3 enrollment preserves legacy credential access. Legacy calls still enforce
device binding, license revocation, expiry, and business quota. V3 requests
retain their JOSE proof, challenge, replay, provider, and lease controls, but
installation proof is not a requirement for every authorization of the license
while its raw credential remains accepted by v1/v2. Clients do not automatically
downgrade after a failed v3 call.

Forward migration 010 changes the compatibility metadata `protocol_floor` to 1
without removing identities, epochs, or verifiers. A first legacy claim of an
enrolled `-` sentinel preserves its v3 installation and keys; an explicit
operator device reassignment still retires the v3 installation.
The installation reset used in this trial affected only v3.
The current [Reset Device action](../ARCHITECTURE.md#key-changes-and-history)
clears both bindings. License revocation blocks new grants on every
protocol. The raw-credential rotation guard remains in force.

A pending activation retry or recovery with the old `legacy_device: "-"` may
resolve only a unique active enrollment, using the valid credential and both
original registered key thumbprints. It cannot add a slot or replace keys;
explicit real-device mappings keep their existing matching rules.

| Updated-policy check | Result |
| --- | --- |
| Forward migration preserves existing v3 state while enabling the same row on v1/v2 | Passed: upgrade from the actual pre-010 schema with enrolled data, three concurrent migration runners, unchanged identities/verifiers/epochs/installations/challenges/immutable results, floor 1/default 1, and intact quota |
| V1/v2 quota, device binding, revocation, and expiry checks after v3 enrollment | Passed through real Actix routes and the actual server process; quota decrements remain exact and wrong device/revoked/expired rows remain denied |
| V3 renewal/proof/replay/provider controls with legacy access retained | Passed: strict proof, replay, challenge, provider/audit rollback, and 100 concurrent exact requests across three service objects. The independent Go consumer also passed against the rebuilt image |
| First legacy sentinel claim preserves v3 identity; explicit reassignment retires it | Passed: first claim advances epoch and retains active keys; marker resets on the same pooled connection; unmarked admin changes retire v3 with both an absent and empty marker |
| Pending activation retry/recovery resolves a stale sentinel only to the original unique active binding | Passed before/after result cleanup with shared credentials and distinct installations; ambiguous shared registered key pairs return 409 without consuming the challenge or changing state |
| V3-only operator reset and license-row revocation across all protocols | Passed: reset retains eligible legacy access and permanently retires old v3 keys; license revocation rejects all protocols |
| Complete Rust, HTTP/browser, formatting, and lint regressions for the policy update | 319 full-suite Rust tests passed, zero failures, one otherwise ignored ClickHouse smoke explicitly run and passed. Current packaged API suites passed 37/37 on each legacy route with retries disabled, including actual Chromium admin login. Rust 1.91 fmt/Clippy, TypeScript, release Docker build and comparison/plan Chromium+WebKit desktop/mobile checks passed |

The previous passing runs below remain historical; the checks above were run
against the updated coexistence implementation. The new v3 route suite contains
16 tests, including five added state-transition/negative cases.

The coexistence-stage local image was `koentji:coexistence-candidate`, image ID
`sha256:57580f4b216914f45f4dde37aac4da7b56115fcc846944a8b1c863f8a770d068`;
its build records image configuration
`sha256:303e620efb8a2fb00c580d1d21809709ed2b0288db5211512e3d334088805d23`.
The non-root runtime applied migration 010 and became healthy. One synthetic
bound row completed this exact sequence: v1/v2 success (remaining 999/998),
independent Go v3 activation/renewal/exact retry, then v1/v2 success
(remaining 997/996). V3 retained one active installation and floor 1; it did not
debit business quota. Sampled fixture credentials were absent from captured logs.

During the API run, an arbitrary random fractional telemetry cost rounded by
one Float64 step during JSON parsing and failed the test's exact correlation
predicate. The fixture now uses short, exactly representable binary fractions;
assertions and timeouts are unchanged, and both complete endpoint suites passed.
Current evidence is saved under ignored `.plans/coexistence-*.log`.
The temporary app/browser/ClickHouse containers, dedicated packaged-test database,
private configuration/key volume, and browser session state were removed after
verification. The existing
96-case full application browser run remains the historical 5559dc7 result;
this update reran the API suites' real browser login and the changed reference
HTML/plan in both browser engines.

That stage identified a rollout requirement: pods predating the first-claim
marker could retire v3 installations through the updated trigger after migration
010 enabled floor 1. Coordinated upgrade/maintenance, or a separately designed
safe staged rollout, was required before relying on initial-claim coexistence.
At that milestone, the worktree change had not deployed to production or
applied migration 010 to a live database. The later
v0.3.0 deployment includes migrations 010 and 011.

## Dependency remediation evidence at `5559dc7`

This stage completed before the coexistence policy changed. It validated the
previous per-row v3-exclusive behavior. Its dependency graph and recorded audit
results remain relevant, but its protocol-floor assertions must not be used as
evidence that enrolled rows now work through every version.

Stable Leptos 0.8 and the Rust 1.91 builder are retained; `Cargo.toml` now
explicitly declares Rust 1.91. The resolved lockfile includes Actix Web 4.20.0,
Actix HTTP 3.22.2, `cookie` 0.18.3, Utoipa 6.0.0, vendored Swagger UI 10.0.2,
ZIP 9.9.0, and zstd 0.14.5 / zstd-safe 8.4.0 / zstd-sys 2.2.0. The replaced
`actix-session` dependency and optional older cookie/HTTP2 paths are absent.
The application-owned admin session uses the maintained cookie private jar;
its encrypted-cookie compatibility and real login/logout behavior passed that stage's regression checks.

SQLx stays on 0.8.6, with PostgreSQL runtime/derives and direct PostgreSQL
chrono, UUID, and JSON codec features. This removes unused MySQL, SQLite,
`libsqlite3-sys`, RSA, and optional TLS/QUIC lockfile paths. The previous RSA and
h2 audit ignores are removed. The full audit remains enabled without platform
filtering or new exceptions.

| Recorded check at `5559dc7` | Result |
| --- | --- |
| Full RustSec lockfile scan without ignores | **Failed: one vulnerability and two unmaintained warnings**, from `.plans/dependency-audit-resolved.json` |
| Linux-target audit diagnostic, without ignores | `cargo audit --no-fetch --target-os linux --json` exited 0 with zero vulnerabilities and two warnings; this filtered diagnostic does not replace the failing full inventory scan |
| Rust 1.91 SSR/session/HTTP regression suite | 313 passed, zero failed, one ignored live ClickHouse test; includes seven new encrypted-session compatibility/security tests and actual-server v1/v2/v3 HTTP coverage |
| Live ClickHouse sink smoke | One additional test passed against disposable ClickHouse 25.8.33.6; credentials and database use the application URL parser, and telemetry contains opaque labels |
| Identical Playwright API contracts against v1 and v2, including ClickHouse | 37/37 passed on `/v1/auth`, then 37/37 on `/v2/auth`, with retries disabled. Runtime access logs confirm requests reached each selected route, including 200/401/429 outcomes |
| Actual admin browser login/logout and protected routes | All 96 UI checks passed: 47 authenticated Chromium, 31 guest Chromium, and 18 WebKit smoke tests; includes login/logout, cookie removal, lockout, protected routes, key CRUD, clipboard, and clean hydration |
| V3 protocol/adversarial/Go interoperability regressions | Rust protocol, 11 adversarial/state tests, nine strict JOSE/interop tests, and actual-process HTTP trial passed; Go independently verified a newly emitted Rust signature/JWE/thumbprint. The Go consumer against the remediated packaged image also passed trusted bootstrap, encrypted activation, credential-free renewal, and byte-identical persisted retry |
| Formatting, Clippy, and hydrate build | Rust 1.91 formatting and full all-features/tests Clippy with warnings denied passed; changed ClickHouse smoke test also passed targeted Clippy. TypeScript check passed. Release hydrate JS/WASM build also passed |
| Audit workflow lint | `actionlint .github/workflows/lint.yml` passed after removing the obsolete ignores |
| Rebuilt packaged image and runtime checks | `linux/amd64` image `koentji:dependency-candidate` built on Rust 1.91, ran as non-root `koentji`, and reported healthy. Health/readiness/version probes, OpenAPI 3.1.0, vendored Swagger rendering both legacy routes, and encoded v3-body rejection with 415 passed. Sampled legacy/v3 fixture credentials were absent from captured runtime logs |

The remaining vulnerability is `actix-files` 0.6.10,
[RUSTSEC-2026-0443](https://rustsec.org/advisories/RUSTSEC-2026-0443.html).
The advisory covers hidden-file disclosure through Windows 8.3 short-name
aliases, lists only `windows` in `affected.os`, and identifies `actix-files
>=0.7.4` as patched. The Linux Docker/RKE2 deployment is outside this specific
advisory's affected OS. That applicability assessment does **not** make the
complete lockfile scan pass. Retaining the stable Leptos 0.8 integration is an
explicit decision to retain this residual dependency; Windows deployment is
not covered by the Linux assessment.

Two unmaintained warnings remain visible:
[`chrono` 0.4.45 / RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)
and [`paste` 1.0.15 / RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436.html).
Neither warning is claimed as remediated. Compared with the earlier report of
35 vulnerabilities after its exceptions, the full scan at `5559dc7` reported
one without any ignores. The audit still failed.

The remediated local image ID is
`sha256:4e0bb7b40c356b970b097056b76e77b3c4dac78060c462bc5b6f65f8bf253b1f`;
the build records image configuration
`sha256:a992ada9b07552509e88bb24ad90b0e8f19ef2e9da02580119bc573b530e4ee3`.
It was not published or deployed. Tests used disposable PostgreSQL 16 and
ClickHouse 25.8.33.6, synthetic credentials, and separate temporary v3 keys.
The temporary app/browser/ClickHouse containers, dedicated fixture database,
private-key files/volume, and browser session state were removed after testing.

Dependency-remediation evidence is saved under ignored `.plans/dependency-*.log` and
`.plans/dependency-audit-*.json`. Regression setup corrected two pre-existing
ClickHouse helper defects: missing URL credentials/database in the Rust smoke
client and same-name string aliases affecting numeric predicates in the
Playwright query. API assertions remain unchanged. The analytics timer test
now checks the existing Off default and selects a live cadence before requiring
an unattended refresh. Browser tests use the app container's network namespace
and loopback so clipboard APIs receive a trusted local context.

## Historical server-trial evidence

The original trial on branch `codex/auth-v3-security` started at
`07f65c7c217a`. The server baseline was `1ea6b76`. The remediation build
`5559dc7` and its comparison reference `b18f622` predate the coexistence
policy verified on 3 December.

| Historical check at `1ea6b76` | Recorded result |
| --- | --- |
| Rust 1.91 SSR suite, disposable PostgreSQL 16 | 306 passed, zero failed, one ignored ClickHouse integration smoke test |
| Actual Koentji process over HTTP | Bootstrap, activation, renewal, exact retry, signed revocation denial, legacy coexistence, trust-pin startup rejection, and startup issuance fence passed |
| V3 adversarial/state suite | 11 tests passed, including 100 concurrent identical requests across three service instances, retired-key reset protection, quota invariants, audit/provider rollback, protocol floors, and encoded-body rejection |
| Strict JOSE and interoperability corpus | Nine tests passed; independent Go to Rust and Rust to Go verification/decryption/thumbprints passed |
| Experimental runtime provider | Three tests passed, including inconsistent private/public key rejection, expired/wrong-root manifests, epoch minimum, and root-private-key exclusion |
| Formatting | `cargo fmt --check` passed |
| Clippy | `cargo clippy --locked -j 2 --all-features --tests -- -D warnings` passed |
| Workflow | `actionlint .github/workflows/test.yml` passed |
| Docker | Final `linux/amd64` image built, started as its non-root runtime user, and reported ready |
| Packaged legacy/encoding behavior | `/v1/auth` and `/v2/auth` returned 200 for an unmigrated fixture; HTTP-encoded v3 input returned 415 |
| Packaged runtime log scan | Neither synthetic legacy nor v3 license credential appeared in captured logs |
| Independent Go consumer against packaged image | Passed: trusted bootstrap, protected activation/enrollment, credential-free renewal, and byte-identical persisted retry |
| Historical RustSec audit | Failed with 35 findings after the two inherited RSA/h2 exceptions; matched the original baseline lockfile at that time |

These historical checks predate the dependency and admin-session changes above
and verified the earlier v3-exclusive policy. Neither historical stage proves
the new same-row coexistence behavior.
The earlier complete Rust suite ran after the emulated image build finished. Running
its timed stress checks while the cross-platform compiler competed for local
resources produced fail-closed 503 responses; timeouts were not relaxed.
The minute-budget test accounts for a real minute rollover and still requires
shared accounting across three service objects. Migration cleanup uses a unique
disposable database and forces only its own test sessions to close.

The historical local image used the tag `koentji:auth-v3-candidate`, with image configuration
SHA-256 `fb849a6baf1ea9f7ca69cff051d5a8a27bb16fd4deeb248c11df7989e3e8f780`.
It was not published or deployed. Runtime tests used disposable databases,
synthetic license credentials, separate temporary online keys, and a public
test trust file. The offline root private key was not loaded by the server.

## Reproduction

For the current checkout, use the [verification guide](../ARCHITECTURE.md#verification-guide)
and [browser suite setup](../end2end/README.md). To repeat the Rust server
tests in Docker, start a disposable PostgreSQL instance from the repository
root. The harness creates its own test databases and resets their tables.

```sh
docker network create koentji-auth-v3-test
docker run -d --rm --name koentji-auth-v3-postgres --network koentji-auth-v3-test \
  -e POSTGRES_USER=koentji -e POSTGRES_PASSWORD=koentji postgres:16-alpine
docker exec koentji-auth-v3-postgres pg_isready -h 127.0.0.1 -U koentji -d postgres
```

Repeat the last command until PostgreSQL accepts connections, then run
the suite. The optional ClickHouse smoke test requires a separate disposable
ClickHouse instance.

```sh
docker run --rm --network koentji-auth-v3-test \
  -e KOENTJI_TEST_MAINTENANCE_URL=postgres://koentji:koentji@koentji-auth-v3-postgres:5432/postgres \
  -v "$PWD":/app -v koentji-auth-v3-cargo:/usr/local/cargo \
  -v koentji-auth-v3-target:/app/target -w /app rust:1.91-bookworm \
  cargo test --locked -j 2 --features ssr -- --test-threads=1
```

Remove the disposable server and network after the run. The two named
build volumes remain available for subsequent builds.

```sh
docker stop koentji-auth-v3-postgres
docker network rm koentji-auth-v3-test
```

See the [isolated provider trial](auth-v3-server.md#running-the-isolated-file-provider-trial)
and [independent Go client](auth-v3-crypto-profile.md#independent-go-consumer-against-the-running-server)
for protocol checks. To build the web image locally for Linux amd64, run
`docker buildx build --platform linux/amd64 --load -t koentji:local .`.

## Release limits

- **Dependencies.** The full audit still reports the retained Windows
  `actix-files` advisory. See the [remediation evidence](#dependency-remediation-evidence-at-5559dc7)
  for the original audit and warnings. Earlier browser test counts apply
  only to their recorded revisions.
- **Production coverage.** The pilot verified issuance and scheduled manifest
  renewal. Its results do not establish every failover, key rotation, ingress
  limit or add-on's local storage and lease behavior. Client rollout and
  verification are separate [integration steps](addon-v3-integration.md).
- **Administration.** The deployment did not add administrator MFA, origin
  checks or reauthentication. [Stateless cookies](../ARCHITECTURE.md#admin-access)
  have no server-side session lifetime or revocation of copied cookies.
  Historical credentials and analytics labels were left untouched.
- **Local trials.** The experimental file provider defaults to disabled and
  is refused with secure cookies. For production issuance and recovery use
  the [dedicated issuer procedure](../ARCHITECTURE.md#backups-and-recovery).
