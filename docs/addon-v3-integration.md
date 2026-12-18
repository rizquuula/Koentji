# Integrate a Koentji v3 add-on

Use this guide to enroll an installation, check its license online at startup, and enforce short leases while the add-on runs. Choose a stable, case-sensitive product ID for your add-on. Use 1–64 ASCII characters starting with a letter or digit, followed by letters, digits, dots, underscores or hyphens. Replace `example-addon` in the example with your ID. Confirm the subscription-to-capability mapping before wiring protected features. Each existing license row supports one active v3 installation. Give independent test installations separate license rows.

Use an opaque public ID if your project name is private. The challenge request
sends this ID in JSON, and anyone holding a signed challenge can read its
claims. Keep internal project names out of examples, fixtures and public logs.

## Choose an endpoint and pin its public root

The opt-in production pilot runs at `https://koentji.lorongdimensi.com`. Use an approved pilot license and pin the production root public JWK, `root_kid`, and `minimum_manifest_epoch` from the trusted release channel before enrollment. Fetch the manifest over HTTPS and verify it against that pin. [Production trust bundle](auth-v3-production-trust.json) · [Production checks](auth-v3-validation.md#production-release-on-17-december-2026)

For development and automated tests, use a disposable database, a fresh synthetic license row, and matching test trust. A shared test environment should use HTTPS and distribute its pin through a trusted configuration channel. Reserve test-only trust and plain HTTP for isolated loopback testing. [Local file-provider setup](auth-v3-server.md#running-the-isolated-file-provider-trial)

| Item | Lifetime and purpose |
| --- | --- |
| Root-signed manifest | Publishes server signing and encryption keys. The operational renewal profile sets expiry 23 hours ahead. The protocol caps the signed window at 24 hours, and the local generator makes one-hour manifests. Read the signed `iat` and `exp` and per-key windows. |
| User license | An operator-issued credential for an existing row. The row's subscription expiry, when set, is an independent policy deadline. Ask for the raw key at enrollment and when same-key recovery requires it. |
| Challenge | A single-operation, nonce-bound proof of server context valid for up to 60 seconds. Obtain a fresh one for each new operation. |
| Lease | Authorizes an enrolled installation until the earlier of issuance plus 300 seconds and the license's subscription expiry, rounded down to Unix seconds. A recovery receipt expires within 60 seconds and requires a new authorization request. |

## Store installation state

- Generate two distinct P-256 key pairs once, for signing and response decryption. Keep private keys in platform-protected storage where possible and reuse them across restarts. Save key references before the first activation request. Export only public JWKs.
- Save the configured add-on ID, verified opaque `license_id`, `installation_id`, and highest accepted `authorization_epoch` for that installation. Save the highest verified manifest epoch and manifest fingerprint per configured trust identity, including across restarts. Update these records atomically after verification.
- Keep the active lease and its monotonic deadline in memory. Begin each cold start with protected features locked and get a fresh online lease using the saved identity. If the installation identity is missing but the original keys remain, recover it using the flow below.
- Keep the raw license only in memory while constructing activation or recovery. Keep request and response bodies, tokens, credentials, private keys, and complete decoded payloads out of logs, telemetry, crash reports, and plaintext storage. For crash-safe exact retries, persist only the encrypted request and minimal correlation metadata in protected storage, then remove it when resolved. An installation recovered after restart still needs fresh online authorization.

## Verify trust and send the request

1. **Bootstrap.** Fetch `GET /v3/keys` with no body. Verify the compact `koentji-v3-manifest+jws` against the pinned root and `root_kid`. The signed manifest’s `product` must equal your configured ID or `*` for all add-ons. Only the manifest may contain the wildcard. Check `v: 3`, `iss: "koentji"`, validity, and `epoch` at least as high as both your configured minimum and stored high-water mark. Reject changed manifest bytes at a previously accepted epoch. Require 1–8 keys per role, unique IDs and thumbprints across both roles and the root, valid public keys, and key windows inside the manifest window.
2. **Refresh.** Check the manifest at startup and refresh before its expiry. You can reuse an explicitly retained, locally verified manifest while its signed validity, key windows, and epoch still allow the operation. Use an application-managed trust record and honor `Cache-Control: no-store` at the HTTP layer. On an unknown `kid`, try one fresh verified fetch, then recheck the token. Enforce the latest accepted epoch and the current key windows for a cached or newly fetched manifest. With expired or invalid trust, stop the exchange and keep protected features locked once any eligible in-memory lease ends.
3. **Request a challenge.** Send strict JSON to `POST /v3/challenge` with `v: 3`, your exact `product` ID, `operation` (`activate`, `recover`, or `auth`), and a new `client_nonce`. Generate the nonce and every new request ID from 32 cryptographically random bytes encoded as unpadded base64url. Verify `koentji-v3-challenge+jws` using an active manifest signing key. Check version, issuer `koentji`, audience and product equal to your ID, operation, returned nonce, challenge ID, and `iat`/`exp`. Use the manifest encryption key selected by the verified `encryption_kid`. Require the challenge lifetime to fit within both key windows and the manifest. Verify the challenge before collecting or disclosing the credential.
4. **Sign, then encrypt.** Build the claims below. Sign with the installation signing key using `ES256`, the operation's exact type, and its RFC 7638 thumbprint as `kid`. Encrypt that compact JWS to the server encryption key using `ECDH-ES+A256KW`, `A256GCM`, `typ: koentji-v3-request+jwe`, `cty: JWT`, and the challenge's `encryption_kid` as `kid`. Send the compact JWE text as the body with `Content-Type: application/jose`.

Use `Content-Type: application/json` for the challenge and `Accept: application/jose` for v3 calls. The example below starts renewal. Generate a fresh value for the placeholder.

```json
{"v":3,"product":"example-addon","operation":"auth","client_nonce":"<32 random bytes as unpadded base64url>"}
```

Refuse redirects and HTTP content encoding and bound bodies to 32 KiB. Use a maintained JOSE library with explicit algorithms and strict handling of claims, protected fields, duplicates, and canonical base64url. [Cryptographic wire profile](auth-v3-crypto-profile.md#wire-profile)

All operation requests include `v`, `product`, `aud: "koentji"`, `operation`, `method: "POST"`, `path`, `request_id`, `client_nonce`, and `challenge_id`. Use the returned challenge ID and original nonce. The request and response audiences differ.

| Operation | Path | Inner request `typ` | Additional claims |
| --- | --- | --- | --- |
| `activate` | `/v3/activate` | `koentji-v3-activate+jws` | `license_key`, `signing_jwk`, `encryption_jwk`, optional `legacy_device` |
| `recover` | `/v3/activate` | `koentji-v3-activate+jws` | The original `license_key` and both original public JWKs, optional `legacy_device` |
| `auth` | `/v3/auth` | `koentji-v3-auth+jws` | `installation_id` only |

Use `legacy_device` only for the existing device binding when a credential matches multiple rows. Koentji rejects ambiguous lookup. Switching add-ons or replacing an active installation requires an operator reset. Reset retires both old keys, so generate a fresh pair for each role afterward. Eligible v1 and v2 access continues under their existing policies. Select the protocol explicitly and never fall back automatically after a v3 failure. [Server rules for enrollment, coexistence, and recovery](auth-v3-server.md#http-contract)

## Verify the response and enforce the lease

Check the response media type, then decrypt `koentji-v3-response+jwe` with your installation encryption key. The response JWE `kid` must equal that key's RFC 7638 thumbprint. Verify the inner JWS with the appropriate active signing key from the verified manifest. Match the inner type to the requested operation and HTTP status.

| Reply | Inner `typ` | Client action after verification |
| --- | --- | --- |
| Activation `200` | `koentji-v3-enrollment+jws` | Save the installation identity and apply the embedded `lease` after checking its claims and their agreement with the enrollment. |
| Renewal `200` | `koentji-v3-lease+jws` | Apply the fresh lease to the enrolled installation. |
| Recovery `200` | `koentji-v3-receipt+jws` | Restore the same identity, require `requires_auth: true`, and obtain an `auth` challenge and lease. |
| Policy denial `401` with `application/jose` | `koentji-v3-denial+jws` | Clear the affected lease and honor the verified reason. Preserve the installation record and epoch for troubleshooting and recovery. |

Require both `aud` and `product` to match your configured add-on ID exactly on every result. Validate `v: 3`, `iss: "koentji"`, operation, request ID, nonce, challenge ID, and signed times. Require a positive authorization epoch and reject an epoch below the stored value for the same installation. Check known installation and license IDs and both key thumbprints on enrollment, lease, and recovery. A denial supplies the installation ID and reason. Verify its recipient and request context, and match the installation ID to the request on renewal. IDs and thumbprints use the canonical 32-byte base64url form. The nested first lease is covered by the enrollment signature and must agree with its identity, context, epoch, `iat`, and `exp`.

The pilot returns `features: [subscription]` when `subscription` is set, or `subscription: null` and `features: []`. Map known labels to approved add-on capabilities and give unknown or empty labels no extra access. Update the full feature set on every accepted lease so a downgrade takes effect immediately.

Use the earlier of the signed absolute expiration and the request's monotonic time budget. Record the **first** send time for each request ID. Check `iat < exp`, the maximum lifetime, current time, and the signing-key and manifest windows. Clock tolerance for `iat` must never add time to `exp`. Use a clock that advances during suspend or require fresh authorization on resume. Apply the following check after signature and claim validation.

```text
receivedAt = monotonicNow()
deadline = min(firstSendAt + seconds(exp - iat),
               receivedAt + seconds(exp - unixTimeNow()))
if deadline <= monotonicNow():
    reject this lease
else:
    apply verified features until deadline
    renew before deadline using a fresh auth challenge
```

Each new successful `POST /v3/auth` costs one unit of the license quota shared with v1 and v2. Challenges, enrollment, recovery and exact retries are free. Renew early, for example after roughly two-thirds of the remaining verified lifetime with jitter. Serialize renewal for each installation. On a transient failure, an existing verified lease may run to its original deadline. At expiry, keep protected actions locked until fresh verification succeeds. Cold starts and verified denials lock immediately. [Response claims and expiry](auth-v3-server.md#responses-and-expiry)

## Handle failures and recover

| Outcome | Client behavior |
| --- | --- |
| Timeout or lost response | Retry the exact same compact request when the outcome is uncertain. The server retains committed results for 10 minutes and replays the original ciphertext and expiry. Never sign again with the same `request_id`. Reusing the response cannot extend its lease. |
| `400`, `413`, or `415` | Check the DTO, canonical JOSE wire format, body limits, and encoding. Stop retrying unchanged invalid requests. |
| Generic JSON `401` | Treat it as an unverifiable operation failure. Preserve the installation state and require valid proof for any future grant. Only a fully verified JOSE denial supplies a signed license decision. |
| `409` | For an already enrolled installation, recover the ID or renew directly. For a stale or consumed challenge, obtain a fresh challenge and use a fresh request ID. Investigate conflicting request bytes or ambiguous license/device lookup before retrying. |
| `429` or `503` | Use bounded backoff with jitter. A `429` can indicate service throttling or insufficient license quota. If renewal returns `License quota exceeded.`, wait for the quota to reset. The existing lease still expires at its original deadline. Limits are 600 challenges and 6,000 operations globally per minute, with 120 challenges and 600 operations per source. Clients can share a source bucket behind ingress. A `503` indicates v3 is unavailable for the current request. |

If exact retry cannot restore a lost enrollment response, obtain a fresh `recover` challenge and send the original public JWKs with the credential re-entered by the user. Verify the recovery receipt, save the returned IDs, and call `/v3/auth` before unlocking. Recovery requires both original private keys. If either key is lost or the installation is retired, coordinate with the operator for a reset or a separate license row. [Retry and reset semantics](auth-v3-server.md#consistency-and-retries)

## Pilot acceptance

- Run the [independent Go HTTP consumer](auth-v3-crypto-profile.md#independent-go-consumer-against-the-running-server) against the isolated test server with a fresh synthetic license. Use a separate row for the actual add-on smoke test. [Go consumer source](../tests/interop/auth_v3/live.go) · [Rust HTTP coverage](../tests/auth_v3_live_http.rs)
- Activate in the add-on, verify the first lease, and confirm renewal omits the credential, device, and public JWKs. Compare allowed features to the pilot mapping and check that a changed subscription removes the old capabilities.
- Restart and verify the same key pair and installation ID are reused. Test an offline cold start, a network outage through lease expiry, a delayed response, and a wall-clock rollback. Protected features must stay locked or stop at their verified deadline.
- Drop a committed enrollment response, retry its exact envelope, and exercise same-key recovery with a fresh challenge. Verify a second key pair cannot take the active slot. Test operator reset and revocation on disposable rows.
- Test expired or rolled-back manifests, wrong nonces, tampered envelopes, and both generic and signed `401` responses. Check logs and crash reports for unexpected credential or token capture. [Adversarial and consistency tests](../tests/auth_v3_e2e.rs)

Use the DTO reference at `/quickstart?version=v3&view=dto` on your Koentji instance for all required and nullable fields and copyable TypeScript interfaces. The [local Quickstart](http://localhost:3000/quickstart?version=v3), [local DTO reference](http://localhost:3000/quickstart?version=v3&view=dto), and [OpenAPI](http://localhost:3000/api-docs/openapi.json) expose the same contract. DTOs describe decoded claims. Activation, recovery, and renewal use compact JOSE strings on the wire.
