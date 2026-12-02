# Koentji end-to-end tests

Playwright suite covering the Leptos dashboard UI, session auth, and the shared public `POST /v1/auth` and `POST /v2/auth` contracts.

## One-time setup

```bash
make test-e2e-install
cd end2end && npx playwright install --with-deps webkit && cd ..
```

The Make target installs the npm dependencies and Chromium; the second command adds WebKit for the cross-browser smoke project. You also need a running PostgreSQL on `127.0.0.1:5432` with the `koentji` superuser (the dev `docker-compose` DB works fine — the suite creates its own `koentjilab_test` database).

## Running locally

```bash
make test-e2e                  # full suite, cold-starts cargo leptos serve on :3001
cd end2end && npm run test:ui  # interactive Playwright UI
cd end2end && npx playwright test tests/auth/login.spec.ts --headed
```

The suite starts its own server on port **3001** so a `make dev` on port 3000 is unaffected.

### Environment overrides

Anything in `fixtures/env.ts` can be overridden. Useful ones:

| Var | Default | Purpose |
|---|---|---|
| `E2E_HOST` | `127.0.0.1` | Test server hostname; use its Docker DNS name in an external runner |
| `E2E_PORT` | `3001` | Port the test server binds to |
| `E2E_AUTH_PATH` | `/v1/auth` | Legacy API endpoint; accepts only `/v1/auth` or `/v2/auth` |
| `E2E_EXTERNAL_SERVER` | `false` | Set exactly `true` to reuse an already running server and its applied migrations |
| `E2E_DATABASE_URL` | `postgres://koentji:koentji@127.0.0.1:5432/koentjilab_test` | Test DB URL |
| `E2E_DB_HOST` / `E2E_DB_PORT` / `E2E_DB_NAME` | `127.0.0.1` / `5432` / `koentjilab_test` | Database maintenance connection and fixture database; keep these consistent with a custom DB URL |
| `E2E_CLICKHOUSE_URL` | `http://koentji:koentji@127.0.0.1:8123/koentji` | Disposable ClickHouse database used by analytics roundtrip tests |
| `E2E_ADMIN_USERNAME` / `E2E_ADMIN_PASSWORD` | `e2eadmin` / `e2eadmin` | Admin creds (passed to the test server as `ADMIN_USERNAME`/`ADMIN_PASSWORD`) |

### Run the same API contracts against both aliases

From `end2end`, run the two invocations sequentially:

```sh
E2E_AUTH_PATH=/v1/auth npx playwright test --project=api
E2E_AUTH_PATH=/v2/auth npx playwright test --project=api
```

Every actual authentication request in `tests/api` uses the exported `AUTH_PATH`.
Both invocations preserve the same success, error, quota, sentinel, envelope,
request-ID, and ClickHouse assertions. Historical spec filenames and test titles
still refer to v1; `E2E_AUTH_PATH` selects the endpoint that receives the requests.
Other values fail configuration immediately. The dashboard tests retain their
existing v1 calls.

### Reuse a packaged server

Set `E2E_EXTERNAL_SERVER=true` when an isolated packaged server is already
running, has applied its database migrations, and uses the same fixture
database and admin credentials as the test runner. In this mode the harness
does not invoke Cargo or launch a web server. It still creates the fixture
database if missing, truncates/reseeds its key rows, logs in through the real
admin browser flow, and saves the authenticated storage state. Each invocation
therefore needs a disposable database and runs sequentially against that state.

The lockfile currently pins Playwright **1.59.1**. Use the matching official
`mcr.microsoft.com/playwright:v1.59.1-noble` image; its browser binaries must
match the installed npm package. The image supplies browsers and operating
system dependencies; `npm ci` supplies the project's npm dependencies.
[Official Docker guidance](https://playwright.dev/docs/docker).

For example, from the workspace root, with the app, PostgreSQL, and ClickHouse
already available on the Docker network `koentji-e2e` under the names below:

```sh
docker run --rm --init --ipc=host --network container:koentji-e2e-app \
  -v "$PWD":/app \
  -v koentji-e2e-node-modules:/app/end2end/node_modules \
  -w /app/end2end \
  -e E2E_EXTERNAL_SERVER=true \
  -e E2E_HOST=127.0.0.1 -e E2E_PORT=3000 \
  -e E2E_DB_HOST=koentji-e2e-db -e E2E_DB_NAME=koentji_api_regression \
  -e E2E_CLICKHOUSE_URL=http://koentji:koentji@koentji-e2e-clickhouse:8123/koentji \
  -e E2E_ADMIN_USERNAME=e2eadmin -e E2E_ADMIN_PASSWORD=e2eadmin \
  mcr.microsoft.com/playwright:v1.59.1-noble \
  /bin/bash -lc 'npm ci && npx tsc --noEmit && E2E_AUTH_PATH=/v1/auth npx playwright test --project=api && E2E_AUTH_PATH=/v2/auth npx playwright test --project=api'
```

The example uses synthetic local credentials and assumes PostgreSQL's default
fixture user/password `koentji` and port `5432`. Set the corresponding
`E2E_DB_USER`, `E2E_DB_PASSWORD`, and `E2E_DB_PORT` overrides when the disposable
stack differs. The packaged app must use `COOKIE_SECURE=false` for this HTTP
test flow so the real browser can retain its admin session.

Sharing the app container's network namespace makes the browser reach the app
through loopback. This also provides the browser's trusted local context for
clipboard tests; an ordinary Docker hostname over HTTP does not. The app must
already be attached to the network containing PostgreSQL and ClickHouse.
Use the same runner setup with `--project=chromium --project=chromium-guest
--project=webkit-smoke --retries=0` to exercise the UI projects.

## How it works

1. `global-setup.ts` creates `koentjilab_test` (if missing), runs migrations via `cargo run --features ssr -- run-migrations`, seeds baseline rows, then logs in as admin and saves `storage/admin.json`.
2. Playwright's `webServer` config launches `cargo leptos serve` with the test env and waits for `http://127.0.0.1:3001` to respond.
3. Projects:
   - **chromium** — authenticated dashboard tests (reuses `storage/admin.json`).
   - **chromium-guest** — logged-out tests (`tests/auth/**`, `tests/smoke/**`).
   - **api** — `tests/api/**`, no browser, uses the Playwright `request` fixture.
   - **webkit-smoke** — `@smoke` tag only, WebKit engine, catches browser-specific hydration bugs.

## Adding a test

- **UI test touching the DB**: import from `fixtures/db.ts`, seed inside `beforeEach`/`beforeAll`, clean up in the matching `after` hook.
- **API test**: use the `request` fixture and import `AUTH_PATH` from `fixtures/env` so both legacy routes receive the same assertions.
- **Hydration / console-error check**: copy the `assertCleanHydration` helper in `tests/smoke/hydration.spec.ts`.

## Troubleshooting

- **Server never becomes ready**: first run can take 3+ minutes to compile Leptos in dev mode. The `webServer` timeout is 240s; raise it in `playwright.config.ts` if you're on a cold cache.
- **DB errors on global-setup**: ensure PostgreSQL is running and the `koentji` role can `CREATE DATABASE`. `make docker-up-db` starts the dev container with the right perms.
- **Port 3001 already in use**: set `E2E_PORT=3010` (or anything free).
- **Stale storageState**: delete `end2end/storage/admin.json` and re-run; `global-setup.ts` will rebuild it.
