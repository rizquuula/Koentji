# Koentji

API key management dashboard and authentication service. Issues, manages, and revokes API keys with subscription tiers and configurable rate limits. External applications authenticate their users through the compatible legacy endpoints `POST /v1/auth` and `POST /v2/auth`. The opt-in v3 pilot authenticates installations using signed challenges and encrypted leases.

The main Rust binary serves the admin dashboard (Leptos SSR + WASM hydration) and legacy authentication APIs. Production runs v3 on a dedicated Rust backend.

## Stack

- **Backend**: Rust · Actix-Web · SQLx
- **Frontend**: [Leptos](https://leptos.dev) (SSR + WASM) · TailwindCSS
- **Database**: PostgreSQL (migrations embedded via `build.rs`)
- **Analytics store**: ClickHouse (migrations embedded via `build.rs`)
- **Auth snapshots**: advisory Moka cache; authorization always checks current PostgreSQL state

## Quick start

### Try the UI with sample data

Run `make mock` and open [the local dashboard](http://127.0.0.1:17431/dashboard).
The preview opens directly with 36 fictional keys. You can also visit [the landing page](http://127.0.0.1:17431/)
or [the sign-in screen](http://127.0.0.1:17431/login) with its prefilled sample account.
The mock redirects `/docs/` to the [DTO reference](http://127.0.0.1:17431/quickstart?view=dto).
Its examples are read-only and require no authentication service.

- Try key creation, editing, revocation, quota resets, subscription tiers and rate limits.
  Changes survive reloads in the current tab. Choose **Mock · Reset** in the toolbar
  to restore the sample workspace. Use fictional data only.
- The real Leptos screens run in the browser. Analytics uses simulated traffic.
  API Docs opens Quickstart because the preview has no live API or Swagger server.
- The first build needs Node.js, npm, Docker and internet access for build tools.
  It skips `.env`, PostgreSQL, ClickHouse and the application server. No real credentials are needed.
- After the build, `make mock-serve` or `node tmp/mock/serve.mjs` serves the cached files
  offline using Node alone. To use another port, run `MOCK_PORT=17432 make mock-serve`.
  Press Ctrl+C to stop. Use `make mock` after source changes or `make mock-build` to force a rebuild.

The `mock` Cargo feature selects browser-local data only in a standalone client build.
Server and hydration builds always use the regular services.

### With Docker (recommended)

```bash
cp .env.example .env          # adjust values as needed
make docker-up                # starts app + db
```

### Local development

```bash
cp .env.example .env
make docker-up-db             # just the DB
make migrate                  # run pending SQL migrations
make dev                      # cargo leptos watch + tailwind
```

Open <http://localhost:3000>.

## Public API

Open the DTO reference for [v1](http://localhost:3000/quickstart?version=v1&view=dto), [v2](http://localhost:3000/quickstart?version=v2&view=dto), or [v3](http://localhost:3000/quickstart?version=v3&view=dto). Each version lists field types, required and nullable values, and nested models. **Copy TypeScript** copies all interfaces for that version. The same models appear in `components.schemas` at [the local OpenAPI endpoint](http://localhost:3000/api-docs/openapi.json).

V3 types describe decoded claims and JOSE headers. Use a JSON body for the challenge and compact JOSE strings for activation, recovery, and renewal. The manifest request has no body.

| Quickstart on the local server | Authentication | Successful result | Business quota |
| --- | --- | --- | --- |
| [v1](http://localhost:3000/quickstart?version=v1) | Key and device ID as JSON | License details and remaining quota | Deducts usage |
| [v2](http://localhost:3000/quickstart?version=v2) | Compatibility alias of v1 | Same JSON as v1 | Shares the v1 balance |
| [v3](http://localhost:3000/quickstart?version=v3) | Enrolled installation and signed challenge | Signed, encrypted lease valid for at most five minutes | One shared unit per successful renewal |

V1 and v2 are supported in production. The opt-in v3 pilot is live at <https://koentji.lorongdimensi.com>. Self-hosted instances need a configured provider and enabled issuance for v3.

### `POST /v1/auth` and `POST /v2/auth`

```json
{
  "auth_key": "YOUR_KEY",
  "auth_device": "DEVICE_ID",
  "rate_limit_usage": 1
}
```

`rate_limit_usage` accepts positive numbers, including fractions. Omitting it or sending a nonpositive number counts as one unit. The server rounds `rate_limit_remaining` up to an integer. Every request also emits a per-request analytics event to ClickHouse. The response envelope is frozen for compatibility.

| Status | Meaning                                                  |
|--------|----------------------------------------------------------|
| 200    | Key valid; envelope reports subscription + remaining quota |
| 401    | Unknown, revoked or expired key, device mismatch, or ended trial |
| 429    | Rate limit exceeded                                      |

`/v2/auth` is a compatibility alias using the same request, quota policy, response fields, and error messages. Eligible licenses retain both legacy paths after v3 enrollment, with their existing device binding, expiry, revocation and quota checks.

### Auth v3 production pilot

Start with the [add-on integration guide](docs/addon-v3-integration.md) for first sign-in, automatic refresh, restart recovery and pilot checks. Production uses a [signed manifest](docs/auth-v3-server.md#add-on-ids-and-rollout) with `*` to accept all valid add-on IDs. Use your own concrete ID in requests. See the [web Quickstart](https://koentji.lorongdimensi.com/quickstart?version=v3) and [v3 DTOs](https://koentji.lorongdimensi.com/quickstart?version=v3&view=dto). Each license row supports one active v3 installation. Switching add-ons requires an operator reset and fresh keys. Distribute the [production public trust bundle](docs/auth-v3-production-trust.json) through your trusted release channel.

Verify the manifest from `GET /v3/keys` and obtain a fresh signed challenge from `POST /v3/challenge` for each operation. Enroll an existing license with `POST /v3/activate`, then use the registered installation key to renew through `POST /v3/auth`. Both operations require signed and encrypted envelopes. A v3 **429** indicates service throttling or insufficient license quota for renewal. Clients must never automatically fall back to v1 or v2 on failure.

See [the server protocol and test guide](docs/auth-v3-server.md) and [the cryptographic profile](docs/auth-v3-crypto-profile.md). V3 uses shared PostgreSQL challenge, retry, and enrollment state and issues signed and encrypted responses. Each new successful `/v3/auth` call deducts one unit from the same balance used by v1 and v2. Challenges, enrollment, recovery, failures and exact retries are free. Add-on migration is a separate step. See [validation results and release limits](docs/auth-v3-validation.md).

New analytics events contain numeric identities and generated labels rather than raw credentials. Legacy success responses and existing database/history rows retain their compatibility requirements.

Interactive OpenAPI docs at <http://localhost:3000/docs/> when the server is running.

## Environment

See [.env.example](.env.example). Required in every environment:

| Variable                | Default         | Purpose                                          |
|-------------------------|-----------------|--------------------------------------------------|
| `DATABASE_URL`          | —               | Postgres DSN                                     |
| `SECRET_KEY`            | —               | Cookie signing key (≥ 64 bytes)                  |
| `ADMIN_USERNAME`        | `admin`         | Dashboard login                                  |
| `ADMIN_PASSWORD_HASH`   | —               | **Use in production.** argon2id PHC string; generate via `make hash-admin-password PASSWORD=...` |
| `ADMIN_PASSWORD`        | `admin`         | Plaintext fallback — dev/e2e only; logs a warning at boot |
| `AUTH_CACHE_TTL_SECONDS`| `900`           | Moka auth-cache TTL                              |
| `COOKIE_SECURE`         | `true`          | Set to `false` only for plain-HTTP local dev     |
| `WORKERS`               | `4`             | Actix worker threads                             |
| `CLICKHOUSE_URL`        | —               | ClickHouse HTTP DSN (e.g. `http://clickhouse:8123/default`) |
| `CLICKHOUSE_PASSWORD`   | —               | ClickHouse password                              |

## Makefile

Every non-trivial command has a target. Run `make` (or `make help`) for the full list. Daily drivers:

| Target                    | What it does                                                                |
|---------------------------|-----------------------------------------------------------------------------|
| `make dev`                | dev server with live reload                                                 |
| `make migrate`            | apply pending SQL migrations                                                |
| `make check`              | `fmt --check` + `clippy -D warnings` + `cargo test` — the safety gate       |
| `make e2e`                | Playwright suite (admin CRUD + `/v1/auth` contract + hydration smoke)       |
| `make hash-admin-password`| print an argon2id hash for `ADMIN_PASSWORD_HASH`                            |
| `make docker-up`          | start the full stack                                                        |
| `make refactor-status`    | show the staged refactor checklist                                          |

## Repository layout

```
src/
├── main.rs              Actix server wiring (use cases live in application/)
├── app.rs               Leptos router
├── auth.rs              Admin login/logout server fns
├── db.rs                Pool + migration runner
├── domain/              Entities, value objects, ports, events — no framework deps
├── application/         Use cases (Authenticate, IssueKey, RevokeKey, …)
├── infrastructure/      Postgres repositories, Moka cache, argon2, telemetry
├── interface/http/      Actix adapters: /v1/auth endpoint, i18n, /healthz, /readyz
├── server/              Leptos server functions (thin adapters to application/)
└── ui/                  Leptos components organised by feature folder
    ├── design/          Tokens + primitives (Button, Input, Modal, DataTable, …)
    ├── shell/           Layout + nav
    ├── keys/ subscriptions/ rate_limits/ dashboard/ admin_access/ analytics/ marketing/
migrations/              SQL migrations (embedded into the binary)
clickhouse/migrations/   ClickHouse migrations (embedded into the binary)
tests/                   Rust integration tests (Postgres-backed harness)
end2end/                 Playwright e2e suite
```

## Testing

```bash
make check   # fmt + clippy + unit/integration tests
make e2e     # Playwright suite against a live server
```

Integration tests share one Postgres DB and coordinate via a single `reset()` helper — the `Makefile` wraps them in `--test-threads=1` so the truncate doesn't race.

## Architecture

See [ARCHITECTURE.md](ARCHITECTURE.md) for the bounded contexts, the `/v1/auth` hot-path flow, and the admin command model. [CLAUDE.md](CLAUDE.md) is the short, code-adjacent guide aimed at coding agents working in this repo.
