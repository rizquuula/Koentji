<h1 align="center">
  <img src="public/koentji.svg" width="36" height="36" alt="" align="absmiddle">
  Koentji
</h1>

<p align="center">
  A self-hosted Rust service for API keys, device binding and subscription quotas.
</p>

<p align="center">
  <strong><a href="https://koentji-demo.reliablehull64.chatgpt.site/">Live demo</a></strong> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#public-api">Public API</a> ·
  <a href="#environment">Configuration</a> ·
  <a href="#testing">Testing</a> ·
  <a href="ARCHITECTURE.md">Architecture</a> ·
  <a href="#contributing">Contributing</a> ·
  <a href="LICENSE">MIT license</a>
</p>

[![Dashboard showing key status, daily key creation and upcoming expirations][dashboard]][dashboard]

| API keys | Analytics |
| :--- | :--- |
| [![Enterprise keys with device bindings, enrollment status and remaining quota][keys]][keys] | [![Hourly traffic chart comparing allowed and denied requests over seven days][analytics]][analytics] |
| Check device bindings and remaining quota. | Track requests, denial rates and p95 latency. |

[dashboard]: docs/screenshots/dashboard.png
[keys]: docs/screenshots/api-keys.png
[analytics]: docs/screenshots/analytics.png

## Quick start

Open the [live demo](https://koentji-demo.reliablehull64.chatgpt.site/) to explore the dashboard
with fictional keys and simulated traffic. No sign-in or setup is required.
For a working API,
[start PostgreSQL](#start-postgresql-for-local-development) and run the web
app [in Docker](#with-docker-recommended) or [on your host](#local-development).

### Try the UI with sample data

In the demo, select **View keys** under **Expiring Soon** to see which keys
expire in the next 90 days. Changes stay in the current tab. **Mock · Reset**
restores the 36 sample keys. Use only fictional data.

To run the same preview locally, install Docker, Node.js and npm. The first
build needs internet access.

```sh
make mock
```

Open the [local dashboard](http://127.0.0.1:17431/dashboard). Both previews
run entirely in the browser, so
**API Docs** opens the [DTO reference](http://127.0.0.1:17431/quickstart?view=dto).

| Preview task | Command |
| --- | --- |
| Reuse the cached bundle offline | `make mock-serve` |
| Serve the cached bundle on another port | `MOCK_PORT=17432 make mock-serve` |
| Rebuild after editing the source and start the preview | `make mock` |
| Force a rebuild without starting the preview | `make mock-build` |

### Start PostgreSQL for local development

Use a clean checkout and local test credentials. The Docker and live-reload
paths below share this database. Run these commands once from the project root.

```sh
test -f .env || cp .env.example .env
docker network create koentji-dev
docker run -d --name koentji-dev-db --network koentji-dev --network-alias db \
  -p 127.0.0.1:5432:5432 -v koentji-dev-data:/var/lib/postgresql/data \
  -e POSTGRES_USER=koentji -e POSTGRES_PASSWORD=koentji \
  -e POSTGRES_DB=koentjilab postgres:16-alpine
docker exec koentji-dev-db pg_isready -h 127.0.0.1 -U koentji -d koentjilab
```

Repeat the last command until PostgreSQL reports `accepting connections`.
On later runs, start the existing container with `docker start koentji-dev-db`.

> **Fresh database setup**
> Let Koentji apply [migrations](migrations/) and record them in
> `schema_migrations`. The current [Compose file](docker-compose.yml) mounts
> the same SQL files into PostgreSQL's initialization directory. On an empty
> volume this can make startup fail with a duplicate column. The commands
> above avoid that mount. Preserve any existing database before troubleshooting.

### With Docker (recommended)

Build the web image from this checkout. Inside the Docker network PostgreSQL
is reachable at `db`. The example environment uses `localhost` for host builds.

```sh
docker build -t koentji:local .
docker run --rm --name koentji-dev-web --network koentji-dev \
  -p 127.0.0.1:3000:3000 --env-file .env \
  -e DATABASE_URL=postgres://koentji:koentji@db:5432/koentjilab koentji:local
```

Open [Sign in](http://127.0.0.1:3000/login) with the local admin credentials
in `.env`. Check [readiness](http://127.0.0.1:3000/readyz) if startup stalls.
The default local server returns HTTP 503 for valid v3 requests. Analytics
requires a separate ClickHouse instance reachable from the web container.

### Local development

For live reload, use the same PostgreSQL container and run the app on the
host. Install Rust 1.91, `cargo-leptos`, Node.js, npm and the OpenSSL
development libraries. Stop the Docker web app first to free port 3000.

```sh
rustup target add wasm32-unknown-unknown
npm ci
make tailwind
make dev
```

The web server applies pending migrations on startup. To apply just the
PostgreSQL migrations, run `make migrate` with the intended `DATABASE_URL`.

### Manage keys

On [API Keys](http://127.0.0.1:3000/keys), the badge shows the last successful
API version. Older rows show **v3** for an active enrollment or **v1/v2**
until the next recorded grant. [Reset Device](ARCHITECTURE.md#key-changes-and-history)
clears both device bindings and preserves quota. **Hide revoked** saves the
signed-in admin's preference on the server.

## Public API

All three versions draw from the same quota for a given key. The web app
serves the v1/v2 JSON API. A separate production service issues signed,
encrypted v3 leases.

| Version | How clients authenticate | Quota on success |
| --- | --- | --- |
| [v1](http://127.0.0.1:3000/quickstart?version=v1) | API key and device ID | Deducts the requested usage |
| [v2](http://127.0.0.1:3000/quickstart?version=v2) | Compatibility alias of v1 | Same balance and rules as v1 |
| [v3](http://127.0.0.1:3000/quickstart?version=v3) | Enrolled installation and signed challenge | One shared unit per new renewal |

Open [Swagger UI](http://127.0.0.1:3000/docs/) or the [OpenAPI schema](http://127.0.0.1:3000/api-docs/openapi.json).
The [v1](http://127.0.0.1:3000/quickstart?version=v1&view=dto),
[v2](http://127.0.0.1:3000/quickstart?version=v2&view=dto) and
[v3](http://127.0.0.1:3000/quickstart?version=v3&view=dto) DTO pages list
field types and offer **Copy TypeScript**.

### `POST /v1/auth` and `POST /v2/auth`

Send an existing key and the caller's device ID as JSON.

```json
{
  "auth_key": "YOUR_KEY",
  "auth_device": "DEVICE_ID",
  "rate_limit_usage": 1
}
```

Positive fractional usage is valid. Missing or nonpositive usage costs one
unit. The ledger retains fractions and the response rounds
`rate_limit_remaining` up to an integer. Both versions keep the same response
fields and bilingual errors.

| HTTP status | Meaning |
| --- | --- |
| 200 | Authorized, with subscription and remaining quota |
| 400 or 413 | Invalid JSON or content type, or the request body exceeds the limit |
| 401 | Unknown, revoked or expired key, device mismatch or ended trial |
| 429 | Insufficient quota |
| 500 | Backend failure |

### Auth v3 production pilot

Start with the [add-on guide](docs/addon-v3-integration.md) and the
[production Quickstart](https://koentji.lorongdimensi.com/quickstart?version=v3).
Distribute the [public trust bundle](docs/auth-v3-production-trust.json)
through a trusted release channel. Verify `GET /v3/keys` before enrollment.
Production accepts valid add-on IDs under a signed wildcard. Send your
concrete ID in each request.

Obtain a fresh challenge at `POST /v3/challenge` using JSON. Send compact
JOSE messages to `POST /v3/activate` and `POST /v3/auth`. Each license row
supports one active installation. Leases last at most five minutes.
Challenges, enrollment, recovery, failures and exact retries are free.
HTTP 429 can mean service throttling or insufficient renewal quota.

Enrolled keys remain eligible for v1/v2. Never downgrade automatically after
a failed v3 call. See the [server contract](docs/auth-v3-server.md) and
[cryptographic profile](docs/auth-v3-crypto-profile.md) for verification,
retry and recovery rules.

## Environment

[.env.example](.env.example) contains development values. Keep production
credentials out of the repository. The web binary reads the following settings.

| Variable | Behavior |
| --- | --- |
| `DATABASE_URL` | Required PostgreSQL connection string for the web server and migration runner. |
| `COOKIE_SECURE` | Defaults to `true`. The sample sets it to `false` for local HTTP. |
| `SECRET_KEY` | Use a random session key of at least 64 bytes. Secure mode requires it. |
| `ADMIN_USERNAME` | Defaults to `admin`. |
| `ADMIN_PASSWORD_HASH` | Argon2id PHC hash. Required in secure mode and takes precedence over plaintext. |
| `ADMIN_PASSWORD` | Plaintext fallback for local development only. |
| `CLICKHOUSE_URL` | Optional analytics URL containing the user, password and database. `CLICKHOUSE_PASSWORD` configures the bundled ClickHouse service. |
| `AUTH_CACHE_TTL_SECONDS` | Defaults to 900. PostgreSQL decides authorization. |
| `WORKERS` | Defaults to four Actix workers. |

### Private membership listener

The web binary can run a separate listener for a trusted service that verifies
email ownership. It is disabled by default. Keep its port out of public ingress
and restrict network access to the caller. Use separate credentials for each
environment. Both web startup and `run-migrations` check the connected database
before applying migrations when the listener is configured.

| Variable | Setting |
| --- | --- |
| `KOENTJI_MEMBERSHIP_SANDBOX` | Set to `true` only on a disposable instance whose database name ends in `_sandbox` or `_test`. Keep production database and TLS settings empty in this mode. |
| `KOENTJI_MEMBERSHIP_PRODUCTION_DATABASE` | To opt into production, set the exact database name, leave sandbox mode off and keep `COOKIE_SECURE=true`. Test and sandbox suffixes are rejected. |
| `KOENTJI_MEMBERSHIP_TLS_CERT` | Production requires a PEM certificate chain file path. The certificate must cover the private hostname used by the caller. |
| `KOENTJI_MEMBERSHIP_TLS_KEY` | Mount the matching unencrypted PEM private key file with restricted permissions and set its path here. Restart the server after rotation. |
| `KOENTJI_MEMBERSHIP_ADDR` | Bind a private address such as `127.0.0.1:3010`. |
| `KOENTJI_MEMBERSHIP_TOKEN` | Generate a dedicated random token with `openssl rand -hex 32`. Keep it on the two servers only. The minimum is 32 printable ASCII characters without spaces. |
| `KOENTJI_MEMBERSHIP_APPS` | Map each app slug to a distinct active subscription type dedicated to that app, for example `{"otoping":"otoping_monthly"}`. Only production accepts an explicit `{}`, which returns empty lists and rejects every grant. |

Use HTTPS in production and verify the server certificate against the expected
CA and hostname. Sandbox HTTP requires loopback or a private TLS tunnel. Send
JSON by POST with `Authorization: Bearer <service-token>` and exactly one
`X-Koentji-Membership-Mode` header set to `production` or `sandbox`. An invalid
token returns HTTP 401. A missing, duplicate or mismatched mode returns HTTP
403. Derive the email from the caller's verified identity. Leave device IDs,
credentials and unrelated fields out of both request bodies.

- `/internal/v1/memberships/list` accepts `{"email":"member@example.org"}`.
  The response contains `apps` eligible for a grant and `memberships` with
  `app`, `status` and `expires_at` (UTC or null). States are `active`, `expired`
  and `revoked`. Missing and inactive mappings are omitted.
- `/internal/v1/memberships/grant` accepts
  `{"email":"member@example.org","app":"otoping","months":3,"operation_id":"example-01"}`.
  Use a unique opaque ID for each grant and repeat it for retries. The response
  is the original membership result for that operation. Reusing an ID for a
  different request returns HTTP 409. Expiration advances by 1, 3, 6 or 12 UTC
  calendar months from the later of the current time and existing expiration.

Matching uses the normalized email and subscription type, with the legacy name
as a fallback only for records without a type ID. A new grant creates an
unclaimed key with the subscription defaults. **An operator must deliver that key
separately** using the existing secure process. The API never returns it.
Renewal preserves bindings and quota. Ambiguous, revoked-only and permanent
licenses are excluded from `apps` and return HTTP 409 on grant. An operator must
resolve those cases. Review existing keys before enabling a mapping. A shared
subscription tier could renew an unrelated app for the same email. The mapping
does not change how existing clients authenticate or enforce product scope.

Run `cargo test --features ssr --test memberships -- --test-threads=1` with
`KOENTJI_TEST_MAINTENANCE_URL` pointing to a disposable PostgreSQL server.
The tests run a real loopback listener and reset the shared test database.

## Makefile

Run `make help` for the target list. Use `make dev` for live reload,
`make build` for a release build and `make version` to inspect the package
version. For an admin hash, the underlying helper also accepts a password
on standard input with `cargo run --features ssr --bin hash-admin-password`.

## Testing

Use a disposable PostgreSQL instance. The Rust harness creates
`koentji_rs_test` and resets shared tables. Set `KOENTJI_TEST_MAINTENANCE_URL`
to the maintenance database if you use a different host or port.

- `make check` runs formatting, Clippy and the serial Rust tests.
- The [Docker test setup](docs/auth-v3-validation.md#reproduction) runs the Rust suite against isolated PostgreSQL.
- `make test-e2e` runs the browser and API suite after [end-to-end setup](end2end/README.md).
- The [verification guide](ARCHITECTURE.md#verification-guide) maps changes to regression tests.

## Contributing

Found a bug or have an idea? [Open an issue](https://github.com/rizquuula/Koentji/issues/new)
with a reproducible example or a description of your use case. The
[contributor guide](CONTRIBUTING.md) covers setup, testing and pull requests.
For suspected vulnerabilities, follow the [private reporting instructions](SECURITY.md).

## Architecture

### Production use

Koentji runs in production as two services. The web app handles the dashboard
and device-bound API keys. The v3 issuer renews short-lived leases for
[add-ons](docs/addon-v3-integration.md). Both use the same PostgreSQL
license records, so a revocation applies across all three API versions.

The [deployment record](docs/auth-v3-validation.md) documents migration
checks, client compatibility and rollback tests for the
[v0.8.0 web release](https://github.com/rizquuula/Koentji/releases/tag/v0.8.0).

### Stack

Actix Web serves the Leptos UI with server-side rendering, WebAssembly
hydration and Tailwind CSS. SQLx connects to PostgreSQL for license and
quota decisions. Moka caches snapshots. ClickHouse stores optional analytics.

### Repository layout

The [code map](ARCHITECTURE.md#bounded-contexts-and-code-boundaries) links
the HTTP handlers, use cases and domain policies. The [UI](src/ui/) shares
components between the live app and [mock preview](src/mock/). PostgreSQL
and [ClickHouse migrations](clickhouse/migrations/) are embedded separately.

See the [production topology](ARCHITECTURE.md#production-topology),
[deployment procedure](ARCHITECTURE.md#build-and-release) and
[agent guide](AGENTS.md).
