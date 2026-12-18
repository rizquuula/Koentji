# Koentji agent guide

One Rust crate serves two production workloads. `koentji` runs Actix, the
Leptos SSR/Wasm dashboard and v1/v2. Only `koentji-v3` issues v3 leases.
See [local setup](README.md#quick-start) and the [code map](ARCHITECTURE.md#bounded-contexts-and-code-boundaries).

## Editing rules

- Keep `src/domain/` free of Actix, Leptos and SQLx. Put policy in the domain,
  coordinate use cases in `src/application/` and implement ports in
  `src/infrastructure/`. Keep HTTP parsing and response types at the boundary.
- Preserve the [v1/v2 contract](ARCHITECTURE.md#legacy-authentication-and-quota),
  including status codes and bilingual errors. Accept fractional usage and
  round remaining quota up to an integer only in the response. Introduce a
  new endpoint version for breaking changes.
- Authorize and debit under the PostgreSQL license row lock. Moka is advisory.
  Spending the exact balance succeeds. A new successful v3 renewal costs one
  shared unit. Enrollment, challenges, recovery and exact retries are free.
  Keep analytics nonblocking and omit raw keys and device IDs from telemetry.
- A legacy claim binds a pre-issued key with `device_id = '-'` and preserves
  v3 enrollment. [Reset Device](src/server/device_reset.rs) clears
  both bindings atomically and preserves quota. Evict old and new cache
  entries on reassignment. Keep required security audits in the transaction.
- Call `require_admin()` in every protected Leptos server function. Derive
  identity from the session. Keep [key preferences](src/server/key_service.rs)
  per admin and filter before counting or paginating. Match UI changes in
  [mock services](src/mock/) and test hydration against the real server.

## Verification

- Use Rust 1.91 with `wasm32-unknown-unknown`, rustfmt and Clippy.
  The Docker builder uses `rust:1.91-bookworm`.
- Point `KOENTJI_TEST_MAINTENANCE_URL` at disposable PostgreSQL. The harness
  resets shared tables. Keep `--test-threads=1` for integration tests.
- Run `make check` for formatting, Clippy and Rust tests. Keep the
  [full dependency audit](ARCHITECTURE.md#verification-guide) visible and unfiltered.
- Use `make mock` for sample data and `make test-e2e` for the separate
  end-to-end suite. Prefer accessible roles and names in UI tests.
- Keep commits focused and use conventional prefixes.

## Releases

- Follow the [release procedure](ARCHITECTURE.md#build-and-release). Pushes
  do not trigger CI. For an approved web release, update `Cargo.toml` and
  `Cargo.lock`, push the version tag and dispatch `release.yml` on that tag.
- Keep `AUTH_V3_PROVIDER=disabled` and `AUTH_V3_ISSUANCE_ENABLED=false` on
  the web Deployment. Build v3 separately from a clean tree with `Dockerfile.v3`.
  Only the web binary runs [migrations](migrations/). Apply required schema
  changes before switching traffic or starting a dependent issuer.
- Publish only to `ghcr.io/rizquuula/infra-ghcr-io-rizquuula-koentji`.
  Use the [AMM manifests](https://github.com/rizquuula/amm-infra/tree/main/manifests/koentji)
  for current image pins. Verify Linux amd64 child digests on all nodes,
  preserve `ghcr-regcred` and keep matching HTML and browser assets together.
  Retain migrations, preferences and signed v3 state on rollback.
