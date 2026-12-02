# Auth v3 server trial validation

Validation date: 2 December 2026. Baseline: `07f65c7c217a`.
Implementation branch: `codex/auth-v3-security`, isolated from the original
checkout at `/Users/rizquuula/Playground/Koentji-auth-v3`.

This evidence covers the Koentji server trial. Addon migration and production
rollout remain separate work. V1 and the v2 compatibility alias continue to
serve non-enrolled license units; an explicitly enrolled unit remains v3-only.

| Check | Result |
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
| RustSec audit | Failed: 35 findings, identical to the baseline lockfile; zero newly introduced findings and no new exceptions |

The complete Rust suite ran after the emulated image build finished. Running
its timed stress checks while the cross-platform compiler competed for local
resources produced fail-closed 503 responses; timeouts were not relaxed.
The minute-budget test accounts for a real minute rollover and still requires
shared accounting across three service objects. Migration cleanup uses a unique
disposable database and forces only its own test sessions to close.

The final local image is `koentji:auth-v3-candidate`, with image configuration
SHA-256 `fb849a6baf1ea9f7ca69cff051d5a8a27bb16fd4deeb248c11df7989e3e8f780`.
It was not published or deployed. Runtime tests used disposable databases,
synthetic license credentials, separate temporary online keys, and a public
test trust file. The offline root private key was not loaded by the server.

## Reproduction

Use the test harness only with a disposable database. The maintenance URL must
be reachable from the container. The project instructions require the
`rust:1.91-bookworm` builder:

```sh
docker run --rm --network koentji-auth-v3-test \
  -e KOENTJI_TEST_MAINTENANCE_URL=postgres://koentji:koentji@koentji-auth-v3-postgres:5432/postgres \
  -v "$PWD":/app -v koentji-auth-v3-cargo:/usr/local/cargo \
  -v koentji-auth-v3-rustup:/usr/local/rustup \
  -v koentji-auth-v3-target:/app/target -w /app rust:1.91-bookworm \
  cargo test --locked -j 2 --features ssr -- --test-threads=1

docker buildx build --platform linux/amd64 --load -t koentji:auth-v3-candidate .
```

See [server setup and protocol](auth-v3-server.md) and
[cryptographic profile and Go consumer](auth-v3-crypto-profile.md) for trial
configuration and independent interoperability commands. The Rust test harness
creates its own test database; it must not target a production cluster.

## Release limits

The RustSec audit used the repository's existing `RUSTSEC-2023-0071` and
`RUSTSEC-2026-0258` exceptions. A separate audit of the original lockfile against
the same advisory database matched all 35 advisory/package/version tuples.
Framework/TLS/compression/archive dependencies require remediation before
production; this trial adds no audit bypass. The existing npm lockfile also
produced four vulnerability notices during the image build and was unchanged.

The full Playwright UI suite and the ignored ClickHouse integration test were
not run. Captured analytics-event tests, sink-label unit tests, actual HTTP
legacy contracts, and runtime credential-log scans passed. Historical raw
credentials and labels were not rewritten or deleted.

Production still requires a reviewed KMS/key lifecycle, real ingress source
policy and measured limits, admin MFA/origin/reauthentication controls,
operational reset authorization, external restore fencing/reconciliation,
rotation/recovery drills, and the later addon storage/lease enforcement work.
The experimental file provider remains disabled by default and is refused in
the production cookie posture. Its issuance fence and manifest pin apply at
startup; they do not replace coordinated multi-pod incident controls.
