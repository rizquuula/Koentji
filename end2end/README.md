# Koentji end-to-end tests

The Playwright suite covers the Leptos dashboard, admin sign-in and session
handling, browser hydration, and the shared legacy authentication contract
served by `POST /v1/auth` and `POST /v2/auth`.

## Run locally

Use Node.js and npm, Rust 1.91 with the `wasm32-unknown-unknown` target, and
`cargo-leptos`. From the repository root, install the application and test
dependencies, including Chromium and WebKit.

```sh
npm ci
make tailwind
npm --prefix end2end ci
npm --prefix end2end run install:browsers
```

**Use disposable PostgreSQL and ClickHouse databases.** Setup truncates
`authentication_keys` with `RESTART IDENTITY CASCADE` and reseeds test keys.
Authentication requests also generate analytics events. Run suites
sequentially against the fixture databases.

The commands below use the default Compose settings. Free ports 5432 and
8123 first, including stopping the [development database](../README.md#start-postgresql-for-local-development)
if it occupies 5432. Keep `ADMIN_PASSWORD_HASH` empty in the test environment
and local `.env` so the fixture password works.

Create `koentjilab_test` once, before the first run. [Playwright starts the
server before global setup](https://github.com/microsoft/playwright/blob/v1.59.1/packages/playwright/src/runner/tasks.ts#L93-L102),
and the server connects to PostgreSQL during startup. This separate database
lets Koentji apply its own migrations.

```sh
docker compose --profile clickhouse up -d --wait db clickhouse
docker compose exec db createdb -U koentji koentjilab_test
make test-e2e
```

The default test server address is `http://127.0.0.1:3001`. Outside CI,
Playwright can reuse a server already listening there. If the port is
occupied, choose a free one with `E2E_PORT=3010 make test-e2e` to launch
`cargo leptos serve` with the fixture settings. For an interactive run or a
single spec, run from `end2end/`.

```sh
npm run test:ui
npx playwright test tests/auth/login.spec.ts --headed
```

### Run both legacy auth routes

Run these commands sequentially from `end2end/`. The API project sends
authentication requests through `AUTH_PATH`, regardless of any v1 names in
spec files or test titles. Dashboard tests that call the public API use v1.

```sh
E2E_AUTH_PATH=/v1/auth npx playwright test --project=api
E2E_AUTH_PATH=/v2/auth npx playwright test --project=api
```

## Environment variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `E2E_HOST` / `E2E_PORT` | `127.0.0.1` / `3001` | Test server address |
| `E2E_AUTH_PATH` | `/v1/auth` | Selects `/v1/auth` or `/v2/auth` for API specs |
| `E2E_EXTERNAL_SERVER` | `false` | Set to `true` to use a running test server with migrations applied |
| `E2E_DB_HOST` / `E2E_DB_PORT` / `E2E_DB_NAME` | `127.0.0.1` / `5432` / `koentjilab_test` | PostgreSQL host, port, and fixture database |
| `E2E_DB_USER` / `E2E_DB_PASSWORD` | `koentji` / `koentji` | PostgreSQL credentials used for setup and the default URL |
| `E2E_DATABASE_URL` | Built from the `E2E_DB_*` settings | Explicit PostgreSQL URL for the app and fixtures. Keep the separate `E2E_DB_*` maintenance settings pointed at the same server and database. |
| `E2E_CLICKHOUSE_URL` | `http://koentji:koentji@127.0.0.1:8123/koentji` | ClickHouse URL for the app and analytics assertions |
| `E2E_ADMIN_USERNAME` / `E2E_ADMIN_PASSWORD` | `e2eadmin` / `e2eadmin` | Credentials for the browser login |

See [the runner's environment configuration](fixtures/env.ts) for all defaults,
including the synthetic session secret.

## Test a packaged server

Set `E2E_EXTERNAL_SERVER=true` to skip Cargo, local server startup, and the
harness's migration command. Start the isolated packaged app with migrations
applied, the same fixture databases and admin credentials as the runner,
`AUTH_CACHE_TTL_SECONDS=2`, and `COOKIE_SECURE=false` for local HTTP. Setup still
resets key rows and signs in through Chromium, even for `--project=api`.

This example assumes a running app container named `koentji-e2e-app` listening
on port 3000 and attached to the same Docker network as
`koentji-e2e-db` and `koentji-e2e-clickhouse`. Run from the repository root.
Sharing the app's network namespace lets Chromium use loopback for clipboard
tests. Match the [Playwright image](https://playwright.dev/docs/docker)
tag to the [npm lockfile](package-lock.json).

```sh
docker run --rm --init --ipc=host --network container:koentji-e2e-app \
  -v "$PWD":/app \
  -v koentji-e2e-node-modules:/app/end2end/node_modules \
  -w /app/end2end \
  -e E2E_EXTERNAL_SERVER=true -e E2E_PORT=3000 \
  -e E2E_DB_HOST=koentji-e2e-db -e E2E_DB_NAME=koentji_api_regression \
  -e E2E_CLICKHOUSE_URL=http://koentji:koentji@koentji-e2e-clickhouse:8123/koentji \
  mcr.microsoft.com/playwright:v1.59.1-noble \
  /bin/sh -c 'npm ci &&
    E2E_AUTH_PATH=/v1/auth npx playwright test --project=api &&
    E2E_AUTH_PATH=/v2/auth npx playwright test --project=api'
```

To test the dashboard in the same runner, use `npx playwright test
--project=chromium --project=chromium-guest --project=webkit-smoke`.

## Projects and fixtures

[Global setup](global-setup.ts) runs PostgreSQL migrations in local mode,
replaces the baseline key rows, and saves the admin session to
`end2end/storage/admin.json` on each run. The [Playwright configuration](playwright.config.ts)
runs one worker across these projects.

| Project | Coverage |
| --- | --- |
| `chromium` | Authenticated dashboard with saved admin state |
| `chromium-guest` | Sign-in, signed-out access, and smoke tests |
| `api` | HTTP checks in `tests/api/` through the request fixture |
| `webkit-smoke` | Tests in `tests/smoke/` tagged `@smoke` |

Use [PostgreSQL fixture helpers](fixtures/db.ts) to seed and clean up rows in
test hooks. Import `AUTH_PATH` from [the environment fixture](fixtures/env.ts)
for new legacy API tests. For browser errors and hydration checks, follow the
[existing smoke tests](tests/smoke/hydration.spec.ts).
