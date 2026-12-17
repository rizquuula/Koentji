# Auth v3 cryptographic profile

This profile describes the server trial and its interoperability checks. It does
not establish production readiness, complete the addon integration, or approve a
KMS. The runtime must remain opt-in until the protocol, key provider, persistence,
and operational gates have passed review.

## Library selection

The trial pins `josekit = "=0.10.4"` for JOSE operations and uses its OpenSSL
backend. It supports the candidate suite without application implementations of
ECDH, AES key wrap, AES-GCM, or ECDSA signature encoding. Version 0.10.4 was
published on 22 November 2026. The 0.11 line changes backend features and is
outside this trial's dependency review. Neither version declares a minimum Rust
version, so compatibility must be demonstrated with the repository's Rust 1.91
builder. [Published package](https://crates.io/crates/josekit/0.10.4),
[versioned implementation](https://github.com/hidekatsu-izuno/josekit-rs/tree/v0.10.4).

The independent Go fixture harness pins `github.com/go-jose/go-jose/v4 v4.1.9`
and requires Go 1.24 or later. It uses compact parsing APIs with explicit
algorithm lists. This version includes fixes from the recent JWE/JWK and JSON
parser advisory series; earlier 4.1 releases must not be substituted to avoid a
toolchain update. The harness is isolated in `tests/interop/auth_v3` and changes
no addon dependencies. [Go release history](https://github.com/go-jose/go-jose/releases),
[Go API](https://pkg.go.dev/github.com/go-jose/go-jose/v4),
[Go security advisories](https://github.com/go-jose/go-jose/security).

`josekit` publishes no security advisories in its repository at the time of this
review. This observation is not evidence of an audit or an absence of defects.
Review the resolved lockfile, OpenSSL package, and RustSec database before each
candidate release. [Project security page](https://github.com/hidekatsu-izuno/josekit-rs/security).

## Wire profile

| Component | Accepted value |
| --- | --- |
| Serialization | JOSE compact only; three JWS or five JWE segments |
| JWS algorithm | `ES256` with a P-256 key |
| JWS protected members | Exactly `alg`, `typ`, `kid` |
| JWE key management | `ECDH-ES+A256KW` with a separate P-256 recipient key |
| JWE content encryption | `A256GCM` |
| JWE protected members | Exactly `alg`, `enc`, `typ`, `cty`, `kid`, `epk` |
| JWE content type | `JWT`, indicating an inner compact JWS |
| Public JWK members | Exactly `crv`, `kty`, `x`, `y`; `EC`, `P-256`, canonical 32-byte coordinates |
| Thumbprint | RFC 7638: SHA-256 over canonical `crv`, `kty`, `x`, `y`, unpadded base64url |
| Envelope size | At most 32,768 bytes, independently at each layer |
| Protected header size | At most 4,096 decoded bytes |
| JSON depth / values | At most 16 levels and 1,024 values |

Each role has a distinct expected `typ`. Callers supply both the exact type and
the exact expected key ID. A key ID is at most 128 ASCII letters, digits, hyphens,
underscores, or colons; a type is at most 64 visible ASCII characters. A matching
header alone conveys no trust. The caller selects keys from a trusted configured
set and validates signed protocol claims after signature verification.

All compact segments use canonical, unpadded base64url. A signature is exactly
64 bytes. Wrapped content keys, IVs, and authentication tags are respectively
40, 12, and 16 bytes for this profile. These bounds are format checks; josekit
performs the cryptographic operations and authenticates the ciphertext.

The wrapper rejects duplicate object members recursively, including escaped
spellings of the same name. It rejects trailing data, unexpected protected
members, private or extended public JWKs, unsupported curves and invalid public
points. It accepts no `zip`, `crit`, `b64`, `jku`, `x5u`, or embedded verification
key. No remote verification-key fetch or alternate algorithm path exists in
this module. The JWE `epk` is the narrowly allowed library-generated ephemeral
public key; it is never an authority for signatures.

The duplicate checks are application policy because josekit's JSON entry points
deserialize maps that can otherwise overwrite duplicate names. Parsing an
untrusted header is allowed only to locate an already trusted key; it cannot
establish an algorithm, origin, permission, or issuer identity.

## Sign, then encrypt

The sender signs the claims, then encrypts the compact JWS to the intended
recipient. The receiver checks the JWE profile, decrypts, checks the inner JWS
profile, verifies its signature against the authorized sender key, and finally
validates all protocol claims and current database state. Decryption success
alone cannot authorize a request: anyone can encrypt to a public key. The
negative corpus includes an attacker-signed message encrypted to the legitimate
recipient and confirms that its signature is rejected.

Server verification keys must come from the bundled root and an authenticated
manifest, not a JWK embedded in a response. Initial activation may read the
proposed installation public keys before verification, but that proof grants
enrollment authority only when combined with the valid license credential and
an eligible license slot. Separate signing and encryption keys must be enforced
by the enrollment service, including thumbprint comparison.

Protocol validation remains a caller responsibility: protocol version, issuer,
audience, operation, product, logical method and path, nonce, challenge and
request IDs, installation identity, authorization epoch, lease expiry, and
features. Valid cryptography from another context must still be refused.
These context requirements follow the JOSE validation guidance; their concrete
values are this application's protocol contract.
[RFC 8725](https://www.rfc-editor.org/rfc/rfc8725),
[RFC 7516](https://www.rfc-editor.org/rfc/rfc7516),
[RFC 7638](https://www.rfc-editor.org/rfc/rfc7638).

## Test evidence and reproduction

`tests/auth_v3_crypto.rs` exercises nested round trips, fresh encryption output,
wrong keys and recipients, ciphertext/tag/signature mutation, wrong types and
key IDs, algorithm confusion, forbidden headers, duplicate claims with a valid
signature, nested duplicate JSON, malformed compact inputs, resource bounds,
private JWK rejection, and invalid points. Its static Go fixture includes the
independently computed RFC 7638 thumbprint.

Executed on 2 December 2026: all nine Rust crypto tests passed in
`rust:1.91-bookworm`. Go verified its emitted fixture, Rust verified and
decrypted that fixture, and Go independently verified a newly emitted Rust
fixture, including its thumbprint. The live server check below additionally
verifies the complete HTTP contract through an independent Go consumer.

The committed fixture contains **test-only private keys**. They were generated
for interoperability and confer no runtime trust. Never reuse them in a runtime
configuration, manifest, or release.

From the workspace root, run the Rust suite in the required builder:

```sh
docker run --rm -v "$PWD":/app -w /app rust:1.91-bookworm \
  cargo test --locked --features ssr --test auth_v3_crypto
```

The Go fixture can be regenerated and verified independently:

```sh
cd tests/interop/auth_v3
go run . emit > ../../fixtures/auth_v3/go-jose-v4.1.9.json
go run . verify < ../../fixtures/auth_v3/go-jose-v4.1.9.json
```

For the opposite direction, create the ignored local output directory, ask the
Rust fixture test to emit disposable keys and a nested envelope, and have Go
verify the result:

```sh
mkdir -p .plans
docker run --rm -v "$PWD":/app -w /app \
  -e KOENTJI_AUTH_V3_INTEROP_OUTPUT=/app/.plans/auth-v3-rust-vector.json \
  rust:1.91-bookworm cargo test --locked --features ssr \
  --test auth_v3_crypto verifies_go_to_rust_fixture_and_can_emit_rust_to_go_fixture
cd tests/interop/auth_v3
go run . verify < ../../../.plans/auth-v3-rust-vector.json
```

Ordinary Rust test runs do not write fixtures. The optional output path is an
explicit interoperability-test mechanism, and it must never point at a real key
file. Signatures and encryption use fresh library randomness, so regenerating a
fixture is expected to change its key and token bytes.

### Independent Go consumer against the running server

The same isolated Go module also contains a `live` command that exercises the
complete HTTP protocol against the running Rust server. First start the
experimental provider with a disposable PostgreSQL database, generate its
public `.trust.json`, and issue a fresh synthetic license row. Use no customer
credential or production endpoint for this check.

From the workspace root:

```sh
cd tests/interop/auth_v3
KOENTJI_V3_TEST_URL=http://127.0.0.1:3000 \
KOENTJI_V3_TEST_TRUST=../../../.plans/auth-v3-trial.json.trust.json \
KOENTJI_V3_TEST_PRODUCT=store-addon \
KOENTJI_V3_TEST_LICENSE=klab_synthetic_interop_fixture \
KOENTJI_V3_TEST_DEVICE=synthetic-interop-device \
go run . live
```

`KOENTJI_V3_TEST_PRODUCT` defaults to `retailplay-addon`. Use a concrete ID
even if the verified manifest authorizes all add-ons with `*`. The client
checks the exact ID in each signed challenge, enrollment and lease.
[Product scope and rollout](auth-v3-server.md#add-on-ids-and-rollout)

`KOENTJI_V3_TEST_URL` defaults to `http://127.0.0.1:3000`. Plain HTTP requires
both a loopback hostname/address and an actual loopback connection; HTTPS uses
normal certificate and hostname verification with TLS 1.2 or later. The optional
device variable provides an existing legacy binding when the fixture needs
disambiguation. The public trust file must be marked `test_only`.

The consumer refuses redirects, HTTP content encoding, oversized responses,
duplicate JSON, and unexpected JOSE protected fields. It verifies the root-signed
manifest, minimum epoch, distinct key roles and active periods; obtains a fresh
nonce-bound challenge; generates separate P-256 installation keys; signs and
encrypts activation; decrypts and verifies the enrollment and nested first
lease; renews using the registered identity and a fresh challenge without the
raw credential; and retries the identical encrypted renewal, requiring the
original ciphertext. It checks issuer, audience, operation, product, request and
challenge correlation, key thumbprints, opaque identities, authorization epoch,
entitlement shape, and conservative signed deadlines throughout.

Successful output contains only `PASS` summaries. It never prints credentials,
tokens, plaintext leases, or private keys. Each invocation generates new client
keys only in memory, so use a fresh fixture row for another invocation or perform
the audited operator reset first. This harness has no keystore, pending-request
storage, persisted manifest high-water mark, or restart recovery. It verifies
server interoperability and must not be shipped as an addon client.

Executed on 2 December 2026 against the actual `linux/amd64` Docker release
image (`fb849a6baf1e`, abbreviated image ID), a loopback listener, and a disposable
PostgreSQL database: all four live stages passed. Go verified the manifest,
activated a fresh synthetic fixture, verified the encrypted enrollment and first
lease, renewed without resending its credential, and obtained the byte-identical
persisted response on an exact retry. No addon code or customer state was used.

## Local provider and production gates

The implemented `openbao` provider keeps ES256 signing in Transit and uses the
explicitly accepted wrapped-software exception for P-256 decryption and the
credential pepper. These values are unwrapped into Koentji memory; this does not
make decryption non-exportable. Native OpenBao ECDH uses HKDF, whereas this JOSE
profile requires Concat KDF, so those operations are not interchangeable. The
runtime configuration carries public trust and wrapped ciphertexts only, and
the offline root remains outside runtime pods. See
[the server guide](auth-v3-server.md#openbao-runtime-provider) and
[the validation record](auth-v3-validation.md) for implementation boundaries and
the checks actually completed. This provider does not remove the gates below.

A software provider can make the worktree trial reviewable using separate,
explicitly supplied test signing and decryption keys. Runtime configuration must
be disabled by default, fail startup on invalid enabled configuration, and
prevent accidental production enablement. Do not create a server trust root at
runtime or ship an offline root private key in the process. An experimental
provider is exportable software key storage and makes no non-exportability
claim. The application must never log plaintext payloads, private JWKs, or
library diagnostics that include inputs.

Before production, demonstrate:

1. The provider supports separate ES256 signing and P-256 ECDH/key-unwrapping
   operations through a reviewed integration. A conventional signing-only KMS
   is insufficient for the decryption role.
2. Public root distribution, root-signed manifests, expiry, monotonic manifest
   epochs, key overlap, emergency retirement, and a trusted root recovery path
   work with the actual client.
3. The selected provider enforces workload identity, least privilege, bounded
   operation time, secret-access auditing, and the documented export policy.
4. Cross-language negative vectors, input fuzzing, dependency/advisory checks,
   signer failure rollback, replay/idempotency races, three-instance revocation
   ordering, and failover/restore fencing pass.
5. Actual addon storage and restart behavior preserve identity while cold
   startup still requires online validation and lease deadlines cannot extend
   through wall-clock rollback or delayed responses.
6. An independent security review closes critical and high findings before a
   staged canary with the supported rollback floor.

Static recipient ECDH does **not** provide historical forward secrecy. A later
recipient private-key compromise can expose previously recorded envelopes.
Per-request ephemeral response keys, authenticated by the installation signing
key, could reduce exposure for server responses, but add pending-key persistence
and retry/recovery complexity. They need their own interoperability, crash, and
retention tests and are not silently enabled by this trial. Server-bound
activation confidentiality requires separate analysis because its recipient key
is the server's longer-lived decryption key.
