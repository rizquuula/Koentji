# Koentji — Architecture

This document is the deep dive. For a quickstart see [README.md](README.md); for the code-adjacent agent guide see [CLAUDE.md](CLAUDE.md).

---

## 1 · The two surfaces

Koentji is one Rust binary serving two surfaces from one Actix-Web process:

| Surface                  | Consumer          | Shape                                                              |
|--------------------------|-------------------|--------------------------------------------------------------------|
| `POST /v1/auth`          | external apps     | Stable JSON envelope (200/401/429) — **byte-identical and frozen**; `rate_limit_usage` accepted as `f64`, `rate_limit_remaining` returned as integer (ceil shim); emits `AuthEvent` per request |
| Admin dashboard          | one privileged admin | Leptos SSR + WASM hydration; session-cookie auth; includes `/analytics` page |

They share one Postgres schema, one in-process Moka cache, one ClickHouse analytics store, and the same domain model. Nothing on the admin surface is allowed to destabilise the `/v1/auth` envelope.

---

## 2 · Layering

Dependencies point inward. **`domain/` knows nothing about frameworks.**

```
┌──────────────────────────────────────────────────────────────┐
│  interface/                                                  │
│   http/  (Actix handlers: /v1/auth, /healthz, /readyz)       │
│   leptos (src/app.rs, src/auth.rs, src/server/*)             │
└──────────────┬───────────────────────────────────────────────┘
               │ parse → use case → render
               ▼
┌──────────────────────────────────────────────────────────────┐
│  application/                                                │
│   AuthenticateApiKey · IssueKey · RevokeKey · ReassignDevice │
│   ResetRateLimit · ExtendExpiration                          │
└──────────────┬───────────────────────────────────────────────┘
               │ orchestrates
               ▼
┌──────────────────────────────────────────────────────────────┐
│  domain/                                                     │
│   authentication/  — AuthKey, DeviceId, IssuedKey,           │
│                      AuthDecision, DenialReason, events      │
│                      + IssuedKeyRepository port              │
│                      + AuthCachePort port                    │
│                      + AuditEventPort port                   │
│                      + AuthEventSink port                    │
│   admin_access/    — AdminCredentials, ConstantTime,         │
│                      LoginAttemptLedger                      │
└──────────────▲───────────────────────────────────────────────┘
               │ implements
┌──────────────┴───────────────────────────────────────────────┐
│  infrastructure/                                             │
│   postgres/    — IssuedKeyRepository, AuditEventRepository   │
│   clickhouse/  — ClickHouseAuthEventSink                     │
│   cache/       — MokaAuthCache                               │
│   hashing/     — Argon2Hasher                                │
│   telemetry/   — RequestId middleware, AccessLog JSON emitter│
└──────────────────────────────────────────────────────────────┘
```

### What the rule actually rules out

| You may not …                                         | Do this instead                               |
|-------------------------------------------------------|-----------------------------------------------|
| `#[derive(sqlx::FromRow)]` on a domain entity         | Private `…Row` DTO in `infrastructure/postgres/` that hydrates a domain aggregate |
| Import `actix_web` from `application/`                | Keep Actix in `interface/http/` — use cases take primitives and ports |
| Call `sqlx::query!` from `application/`               | Define a port method in `domain/`, impl in `infrastructure/` |
| Reach for a global `OnceLock<AuthCache>`              | Construct at wiring time, inject as `Arc<dyn AuthCachePort>` |

Every one of these was a real finding in the pre-refactor audit (see `.claude-refactor/` for the staged remediation log).

---

## 3 · Bounded contexts

```
┌──────────────────────────────┐   ┌──────────────────────────────┐
│ Authentication               │   │ Key Management               │
│  (hot path: /v1/auth)        │   │  (admin dashboard)           │
│                              │   │                              │
│  • AuthKey, DeviceId         │   │  • IssueKey                  │
│  • IssuedKey (aggregate)     │◄──│  • RevokeKey                 │
│  • AuthDecision              │   │  • ReassignDevice            │
│  • DenialReason              │   │  • ResetRateLimit            │
│  • RateLimitAmount/Usage/…   │   │  • ExtendExpiration          │
└──────────────┬───────────────┘   └──────────────┬───────────────┘
               │                                  │
               ▼                                  ▼
         ┌─────────────────────────────────────────────┐
         │  Shared SQL substrate                       │
         │  authentication_keys · audit_log            │
         └─────────────────────────────────────────────┘

┌──────────────────────────────┐
│ Admin Access                 │
│  • AdminCredentials          │
│    (argon2id PHC ‖ plaintext)│
│  • ConstantTime compare      │
│  • LoginAttemptLedger        │
│    (in-process sliding window)│
└──────────────────────────────┘
```

**Why three contexts, not one.** Authentication is a hot, stateless, pure-ish decision system with stability guarantees that dominate every other concern. Key management is a state-mutating admin interface that has to cooperate with Authentication's cache but shouldn't dictate its shape. Admin Access is a self-contained gate into the dashboard with its own lifecycle (lockout, hashing). Folding any two into one makes every commit in one context risk destabilising the other.

---

## 4 · Legacy authentication — `POST /v1/auth` and `POST /v2/auth`

Both routes use the same adapter and preserve the legacy success envelope and bilingual denial messages. The v2 alias exposes the behavior previously merged into v1.

```text
HTTP adapter: parse input and normalize usage
  -> AuthenticateApiKey
  -> repository transaction: lock current authentication_keys row
       -> retain legacy access after v3 enrollment
       -> read current database time after acquiring the lock
       -> IssuedKey::authorize: revocation, expiry, then quota
       -> update quota and commit, or return a typed denial
  -> frozen success/denial envelope + best-effort numeric analytics
```

An unknown pair may bind an admin-issued unclaimed row (`device_id='-'`). Binding serializes against v3 enrollment and admin writes; the application then repeats authoritative authorization. It never creates a license. Concurrent same-device claims resolve the same binding.

`IssuedKey::authorize` remains a pure function. The repository calls it using the locked database state and the later of supplied request time and current database time. Waiting behind a writer cannot extend a credential's expiry. Success responses contain the current entitlement and expiry from that transaction.

**Cache boundary.** Authentication does not read or repopulate Moka snapshots. Stale cached approvals and denials therefore cannot override committed policy on another pod. Existing lifecycle invalidations remain for advisory consumers; cross-process eviction is not a correctness requirement.

**Fractional quota.** `rate_limit_usage` accepts `f64`; non-finite/non-positive input normalizes to `1.0`. The stored remaining amount stays fractional, while the response uses the existing integer ceiling. The final slot is consumable, and elapsed windows refill using the current interval policy.

**Analytics.** `AuthEvent` contains numeric row identity, usage, remaining, outcome, and latency. ClickHouse derives non-secret labels (`key:<id>` and `device:<id>`); denials without a resolved identity use `unknown`. Request credentials and device strings are absent from the event type. Existing ClickHouse rows and legacy response credentials are not deleted or rewritten.

## 5 · Authorization and quota ordering

The primary database transaction locks the matching license row before checking policy and updating quota. Lifecycle UPDATEs acquire the same lock, so authorization serialized after a committed revoke or expiry change cannot approve using old state. V3 enrollment preserves legacy authentication on the same eligible bound row. The transaction returns typed unknown/revoked/expired/quota denials instead of interpreting every failed update as 429.

The original `consume_rate_limit` helper delegates to this repository path and retains its older two-outcome interface for compatibility. It cannot bypass revocation, expiry, or business quota checks.

`tests/auth_revocation_consistency.rs` exercises the HTTP handler with three independent pools and caches, policy restoration, stale snapshot reinsertion, reassignment, and a verified database lock wait. `tests/postgres_issued_key_repository.rs` covers concurrent consumers and first-use binding.

Migrations acquire a transaction-scoped advisory lock before inspecting or changing the schema. Schema changes and migration-ledger records commit together, allowing concurrent replica startup without duplicate application or partial migration batches.

---

## 6 · Admin verb flow

```
┌───────────────────────────────┐
│ Leptos server fn              │
│  (src/server/key_service.rs)  │
└──────────────┬────────────────┘
               │ parse DTO → AuthKey, DeviceId, SubscriptionName, …
               ▼
┌───────────────────────────────┐
│ application/<verb>.rs         │
│  IssueKey / RevokeKey /       │
│  ReassignDevice / …           │
└──────────────┬────────────────┘
               │ orchestrates these three ports:
               ▼
      ┌───────────────────────┐
      │ IssuedKeyRepository   │  ← Postgres; atomic verb SQL
      │ AuthCachePort         │  ← Moka; evict on success
      │ AuditEventPort        │  ← Postgres `audit_log`; fire-and-forget
      └───────────────────────┘
```

**Invariants.**

- **Successful lifecycle verbs evict advisory cache entries.** Authentication always validates current primary-database state, so a missed or racing eviction cannot preserve authorization.
- **`ReassignDevice` evicts two entries:** `(key, prev_device)` and `(key, new_device)`. The database binding determines whether either device may authenticate.
- **`RevokeKey` is idempotent.** A second revoke preserves the original timestamp via `COALESCE(deleted_at, NOW())`.
- **Unknown ids don't touch the cache.** Verbs short-circuit so nobody pays for a useless invalidation.
- **Security history is atomic.** The allowlisted `security_audit_log` trigger records key lifecycle changes in the same transaction. A failed security audit insert rolls back the mutation. Explicit quota resets use a transaction-local operation marker; ordinary consumes do not generate lifecycle events.
- **Dashboard history and analytics remain best effort.** `AuditEventPort` writes optional `audit_log` history after the operation, and ClickHouse receives non-blocking analytics. Neither replaces transactional security history. Actor metadata records its source and database role; the existing global admin model does not establish individual MFA identity.

---

## 7 · Admin access

Single-admin model, hardened:

```
Login request
      │
      ▼
┌─────────────────────────────┐     LockoutPolicy { max = 5, window = 5 min }
│ LoginAttemptLedger::check() │───► LockedOut → 429 + Retry-After
└──────────────┬──────────────┘
               │ Allowed
               ▼
┌──────────────────────────────────────────────────────────┐
│ AdminCredentials (loaded from env, precedence below)     │
│   1. ADMIN_PASSWORD_HASH — argon2id PHC (production)     │
│   2. ADMIN_PASSWORD      — plaintext (dev/e2e only)      │
│                                                          │
│ Always-runs verification (bitwise-AND of both checks)    │
│   user_ok = constant_time_eq(username, env_username)     │
│   pw_ok   = creds.verify(password)                       │
│   if user_ok & pw_ok { … }                               │
│                                                          │
│ Wrong-user and wrong-password are now timing-indistinguishable. │
└──────────────────────────────────────────────────────────┘
```

`LoginAttemptLedger` is a `Mutex<HashMap<IpString, VecDeque<DateTime<Utc>>>>`. Prune semantics: a failure whose age equals the window is aged out (open interval at the far edge), so an attacker who waits exactly `window` always sees a fresh slot. On success the IP clears.

Session cookie `Secure` attribute is driven by `COOKIE_SECURE` (default `true`; e2e sets `false` so Playwright's plain-HTTP driver keeps its session).

`admin_session::AdminSessionMiddleware` stores the admin session through
`cookie` 0.18.3's authenticated private cookie jar. It replaces the old
`actix-session` dependency while retaining the `koentjilab_session` name and
JSON session payload. The cookie is `HttpOnly`, `SameSite=Lax`, scoped to `/`,
and has a 24-hour browser `Max-Age` refreshed on writes rather than reads.
Invalid, duplicate, or oversized cookie input does not authenticate a session;
serialization failures fail closed. This remains stateless cookie storage:
logout removes the browser cookie but cannot revoke a copied cookie, and
browser `Max-Age` does not establish a server-enforced session lifetime.
Server-side revocation, session lifetime, individual actor identity, and MFA
remain separate control-plane work.

---

## 8 · Data model

### `authentication_keys`

The hot-path row. Columns: `id`, `key`, `device_id`, `username`, `email`, `subscription_type_id`, `rate_limit_daily`, `rate_limit_remaining`, `rate_limit_interval_id`, `rate_limit_window_start`, `expired_at`, `deleted_at`, `created_at`, `updated_at`.

- `UNIQUE(key, device_id)` — migration 004. This is also the hot-path index (Postgres treats a unique btree and a plain btree identically for equality lookups, so a separate composite index is duplication).
- `device_id = '-'` is the **unclaimed sentinel**: a key pre-issued but not yet bound to a device. First `/v1/auth` call with that key adopts the sentinel row for the caller's real device.

### `subscription_types`

Plan catalog: `id`, `name`, `display_name`, `rate_limit_amount`, `rate_limit_interval_id`, `is_active`.

### `rate_limit_intervals`

Named windows: `id`, `name`, `display_name`, `duration_seconds`, `is_active`. Rate-limit reset is driven by these intervals, not a fixed daily clock.

### `audit_log`

Append-only stream of domain events. Columns: `id`, `event_type` (`KeyIssued`, `KeyRevoked`, `DeviceReassigned`, `RateLimitReset`, `KeyExpirationExtended`), `aggregate_id`, `actor`, `payload JSONB`, `occurred_at`.

Indexes: `idx_audit_log_occurred_at` (recent-first scrolling) and a partial `idx_audit_log_aggregate` on `(aggregate_id, occurred_at DESC) WHERE aggregate_id IS NOT NULL` (per-key history).

JSONB payload so the schema can evolve without another migration.

### ClickHouse — `auth_events`

Migrations in `clickhouse/migrations/` run at server start via `clickhouse_db.rs`. Schema:

```sql
CREATE TABLE IF NOT EXISTS auth_events (
  ts              DateTime64(3, 'UTC'),
  auth_key_id     Int64,
  auth_key        String,
  device_id       String,
  usage           Float64,
  remaining_after Float64,
  decision        Enum8('allowed' = 1, 'denied' = 2),
  denial_reason   LowCardinality(String),
  latency_us      UInt32
) ENGINE = MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (auth_key_id, ts)
TTL toDateTime(ts) + INTERVAL 90 DAY;
```

Append-only. Written by `ClickHouseAuthEventSink` via a bounded mpsc channel (cap 10 000) with a background task that flushes batches of up to 1 000 events or every 1 s. Drops on overflow — never blocks the hot path. `NoopAuthEventSink` is used for tests and optional boot paths.

---

## 8b · Analytics read model

The `/analytics` admin page reads aggregated data from ClickHouse via Leptos server functions in `src/server/analytics_service.rs`. It renders two charts server-side using `plotters` (SVG output):

- **Requests-per-second timeseries** — bucket width depends on range: 1 m (24 h), 15 m (7 d), 1 h (30 d).
- **Allow vs. deny totals** — counts per decision over the selected range.

Charts are rendered as SVG strings in the server function and sent to the client as raw HTML. The page follows the same `Resource` + range signal pattern as the dashboard. Admin session gate reuses the `admin_session::Session` `username` check.

---

## 9 · Frontend architecture

The admin dashboard is Leptos SSR + WASM hydration. Feature-folder layout:

```
src/ui/
├── design/      tokens + primitives (Button, Input, Select, DataTable, Modal, …)
├── shell/       Layout + nav
├── keys/        page + KeyForm + KeyRow + KeyTable
├── subscriptions/  page + form
├── rate_limits/    page + form
├── dashboard/      page + charts + date range picker + stats cards
├── analytics/      page + plotters SVG charts (RPS timeseries + allow/deny totals)
├── admin_access/   login page
└── marketing/      landing/about/terms/privacy/quickstart
```

### Design system

Semantic Tailwind tokens in `tailwind.config.js`:

- `colors.brand.*` — primary action blue ladder
- `colors.surface.*` — neutral backgrounds + borders
- `colors.ink.*` — text tiers (heading / body / muted / disabled)
- `colors.feedback.*` — danger / warning / success + `-ink` variants
- `borderRadius.control` / `card`
- `boxShadow.raised` / `overlay`
- `transitionDuration.quick` / `settled`
- `animate-slide-in` (for toast)

**No magic Tailwind values in component files.** If a component needs a new colour, add a token.

### Primitives

`Button` (Primary/Secondary/Danger/Ghost × width), `Input` (text-like, binds an `RwSignal<String>`, reactive `readonly`), `Select` (binds + caller composes `<option>`), `Surface` (Raised/Overlay × padding), `Stack` (Tight/Normal/Loose vertical gap with every literal class spelled out so Tailwind's JIT picks them up), `Badge` (Neutral/Brand/Success/Warning/Danger), `PageHeader`, `DataTable` (header `<th>` row gets `scope="col"` automatically), `Modal` + `ConfirmModal` (focus trap, ESC, `role="dialog"` / `role="alertdialog"`, focus restore).

### State

- **URL query params** for filters that should be shareable/back-button-safe (`KeysPage` reflects `search`, `page`, `subscription`, `status` via `leptos_router::query_signal`). `None` means "default."
- **Resource** (Leptos async signal) for server-fetched data.
- **Debounced writes** (`StoredValue<Option<TimeoutHandle>>`) cancel the pending timer before re-scheduling, so five keystrokes collapse to one fetch.

### Accessibility

- `role="dialog"` / `role="alertdialog"` on modals, `aria-modal="true"`, `aria-label` from the title, focus trap for Tab + Shift+Tab, ESC closes and restores focus to the element that opened the dialog.
- `<label for="…">` → `<input id="…">` on every form field.
- `<th scope="col">` on every table header.
- Icon-only buttons carry `aria-label`; their inner `<svg>` is `aria-hidden="true"`.
- Toast container is `role="status" aria-live="polite"`; error toasts override to `role="alert"`.

---

## 10 · Observability

| Surface              | How                                                                                  |
|----------------------|--------------------------------------------------------------------------------------|
| Access log           | `infrastructure/telemetry/access_log.rs` — one single-line JSON per request, emitted on target `http_access` (ts, method, path, status, bytes, duration_ms, referer, user_agent, request_id) |
| Request correlation  | `RequestIdMiddleware` accepts a trusted inbound `X-Request-Id` or mints a UUID v7 (time-sortable). Printable-ASCII / ≤128 bytes, else rejected (log-injection guard). Id surfaces in the access log and mirrors back in the response header. |
| Domain events        | `AuditEventPort` publishes past-tense events to `audit_log` as JSONB                 |
| Health probes        | `/healthz` liveness (no DB touch — must not fail on a transient outage); `/readyz` readiness (runs `SELECT 1` with a 2s timeout against the pool) |
| Graceful shutdown    | SIGTERM traps, Actix drains in-flight, `PgPool::close` runs afterwards               |

No Prometheus yet (7.3 was marked optional and deferred — see §12).

---

## 11 · Testing strategy

Three layers, each with a job the others can't do.

```
┌──────────────────────────────────────────────────────────────┐
│ Pure domain tests                                            │
│   IssuedKey::authorize ledger/clock/denial-priority tests    │
│   AdminCredentials / ConstantTime / LoginAttemptLedger       │
│   Value object validation                                    │
│                                                              │
│   No DB, no async runtime. Fastest feedback.                 │
└──────────────────────────────────────────────────────────────┘
                         ▼  invariants → adapters hold them
┌──────────────────────────────────────────────────────────────┐
│ Postgres integration tests (tests/postgres_*.rs)             │
│   Issued/Revoke/Reassign/Reset/Extend verb SQL               │
│   Atomic consume_quota under 20 concurrent spawns            │
│   Audit-event round-trip + closed-pool fire-and-forget       │
│   UNIQUE(key, device_id) rejection                           │
│                                                              │
│   Serialised: `cargo test -- --test-threads=1` (shared DB +  │
│   one `reset()` helper).                                     │
└──────────────────────────────────────────────────────────────┘
                         ▼  + wiring + UI
┌──────────────────────────────────────────────────────────────┐
│ Playwright end-to-end (end2end/)                             │
│   chromium: admin CRUD flows                                 │
│   api:      /v1/auth success + error + free-trial + reset    │
│   chromium-guest: login/logout/guest redirects               │
│   webkit-smoke: hydration + public pages                     │
│                                                              │
│   77 tests. Pins the envelope and the admin flows.           │
└──────────────────────────────────────────────────────────────┘
```

**What each layer protects.** Pure domain tests pin logic invariants — they don't break when the DB changes shape. Postgres integration tests pin the contract between a domain port and its SQL — they're the only layer that catches "my UPDATE should lock the row but doesn't." Playwright pins the *wire* — envelope stability, hydration, admin flow ergonomics. Removing any one layer leaves a gap that the other two can't close.

**Test naming in domain vocabulary.** `authorizes_an_active_under_quota_key`, `revoking_an_already_revoked_key_preserves_the_original_timestamp` — not `test_happy_path`.

**Tests speak the a11y/role contract, not Tailwind.** `page.getByRole('alertdialog', { name: '…' }).getByRole('button', { name: … })` stays green across token renames.

---

## 12 · Out of scope / deferred

| Ref  | Deferred                                                                               | Why                                                                 |
|------|----------------------------------------------------------------------------------------|---------------------------------------------------------------------|
| 7.3  | `/metrics` Prometheus endpoint                                                          | No consuming stack yet. Add when a second caller appears.           |
| N1   | Multi-user admin RBAC                                                                   | Single-admin is hardened; multi-user needs a table + role model.    |
| N2   | Breaking changes to the `/v1/auth` envelope (typed `reason_code`, etc.)                | Prohibited on the frozen envelope; needs a new versioned endpoint.  |
| N3   | Migration off Leptos SSR/WASM                                                           | —                                                                   |
| N4   | Distributed auth cache / distributed login-attempt ledger / shared audit pipeline       | Needed for multi-replica; not in scope for single-replica.          |
| N5   | FE⇄BE contract-test server                                                              | Unnecessary for a single-repo single-author surface.                |
| N6   | External-dependency mock surroundings server                                            | Koentji has no external dependencies to mock.                       |
| N7   | Full admin-dashboard i18n                                                               | `/v1/auth` is bilingual; admin surface is not a current priority.   |

---

## 13 · How this doc is meant to be used

- **Reading code for the first time?** Start here, then jump to the file you were aiming for.
- **About to change the `/v1/auth` envelope?** Stop. Read §4–§5. The wire shape is frozen — a breaking change needs a new versioned endpoint, not a reshape in place. (Widening the request `rate_limit_usage` to `f64` was safe; the integer `rate_limit_remaining` response is not negotiable.)
- **Adding a new admin verb?** Follow §6 — port method in `domain/`, impl in `infrastructure/postgres/`, use case in `application/`, thin Leptos server fn in `src/server/`.
- **Adding a new UI primitive or token?** §9. Don't sprinkle raw Tailwind colours in feature code.
- **Debugging a rate-limit race or quota leak?** §5.


## Auth v3 server trial

The additive v3 server, request contracts, experimental-provider limitations, and API test instructions are described in [Auth v3 server](docs/auth-v3-server.md). The strict cryptographic profile and bidirectional interoperability fixture instructions are in [Auth v3 cryptography](docs/auth-v3-crypto-profile.md).

V3 enrollment adds a registered installation without disabling v1/v2 on the same eligible bound row. Migration 010 sets the retained compatibility floor metadata to 1 and preserves existing identities, epochs, verifiers and replay results. A marked legacy first claim of an unclaimed sentinel preserves v3 keys; an ordinary operator reassignment still retires the installation. Installation reset affects v3 only; revoke the license row to disable all protocols. Legacy credential authentication remains an accepted path by policy. No addon or customer migration occurs as a side effect of adding these server routes. Runtime v3 configuration is opt-in and must fail closed when unavailable.
