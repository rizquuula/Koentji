# Auth v3 cryptographic profile

This profile defines compact JOSE for the opt-in v3 pilot and shows how to
reproduce the independent Rust and Go checks. Use the
[add-on guide](addon-v3-integration.md) for enrollment, lease enforcement and
production trust distribution.

## Library selection

The Rust server pins `josekit = "=0.10.4"` with its OpenSSL backend. The
library handles ECDH, AES key wrap, AES-GCM and ECDSA signature encoding.
Use the repository's Rust 1.91 builder for compatibility checks.
[Rust dependencies](../Cargo.toml) · [josekit 0.10.4](https://crates.io/crates/josekit/0.10.4)

The independent Go harness pins `github.com/go-jose/go-jose/v4 v4.1.9` and
requires Go 1.24 or later. It uses compact parsing APIs with explicit algorithm
lists. [Go module](../tests/interop/auth_v3/go.mod) · [Go security advisories](https://github.com/go-jose/go-jose/security)

Review the resolved lockfile, OpenSSL package and RustSec results before each
release. [Repository verification guide](../ARCHITECTURE.md#verification-guide)

## Wire profile

| Component | Accepted value |
| --- | --- |
| Serialization | JOSE compact with three JWS or five JWE segments |
| JWS algorithm | `ES256` with a P-256 key |
| JWS protected members | Exactly `alg`, `typ`, `kid` |
| JWE key management | `ECDH-ES+A256KW` with a separate P-256 recipient key |
| JWE content encryption | `A256GCM` |
| JWE protected members | Exactly `alg`, `enc`, `typ`, `cty`, `kid`, `epk` |
| JWE content type | `JWT`, indicating an inner compact JWS |
| Public JWK members | Exactly `crv`, `kty`, `x`, `y` with `EC`, `P-256` and canonical 32-byte coordinates |
| Thumbprint | RFC 7638 SHA-256 over canonical `crv`, `kty`, `x`, `y` in unpadded base64url |
| Envelope size | At most 32,768 bytes, independently at each layer |
| Protected header size | At most 4,096 decoded bytes |
| JSON depth / values | At most 16 levels and 1,024 values |

Each role has a distinct expected `typ`. Callers supply both the exact type and
the exact expected key ID. A key ID is at most 128 ASCII letters, digits, hyphens,
underscores or colons. A type is at most 64 visible ASCII characters. The
caller selects keys from its configured trust and validates signed protocol
claims after signature verification.

All compact segments use canonical, unpadded base64url. A signature is exactly
64 bytes. Wrapped content keys, IVs, and authentication tags are respectively
40, 12 and 16 bytes for this profile. The wrapper checks the format, and
josekit performs the cryptographic operations and authenticates the ciphertext.

The wrapper rejects duplicate object members recursively, including escaped
spellings of the same name. It rejects trailing data, unexpected protected
members, private or extended public JWKs, unsupported curves and invalid public
points. It accepts no `zip`, `crit`, `b64`, `jku`, `x5u`, or embedded verification
key. The JWE `epk` is the library-generated ephemeral public key used for
key agreement.

The duplicate checks are application policy because josekit's JSON entry points
deserialize maps that can otherwise overwrite duplicate names. Parsing an
untrusted header can locate an already trusted key.

## Sign, then encrypt

The sender signs the claims, then encrypts the compact JWS to the intended
recipient. The receiver checks the JWE profile, decrypts, checks the inner JWS
profile, verifies its signature against the authorized sender key, and finally
validates the protocol claims. The server also checks current database state.
Anyone can encrypt to a public key, so verify the sender signature before
authorizing a request. The tests confirm that the recipient rejects an
attacker-signed message encrypted to its legitimate public key.

Select server verification keys from the manifest authenticated by the bundled
root. Initial activation may read the proposed installation public keys
before verification, but that proof grants
enrollment authority only when combined with the valid license credential and
an eligible license slot. Separate signing and encryption keys must be enforced
by the enrollment service, including thumbprint comparison.

Validate the protocol version, issuer, audience, operation, product, logical
method and path, nonce, challenge and request IDs, installation identity,
authorization epoch, lease expiry and features where applicable.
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

The committed fixture contains **test-only private keys**. Use it only for
interoperability. Run the Rust suite from the workspace root.

```sh
docker run --rm -v "$PWD":/app -w /app rust:1.91-bookworm \
  cargo test --locked --features ssr --test auth_v3_crypto
```

From the workspace root, verify the committed Go fixture and generate a
disposable copy under the ignored `tmp/` directory.

```sh
mkdir -p tmp/auth-v3
go -C tests/interop/auth_v3 run . verify < tests/fixtures/auth_v3/go-jose-v4.1.9.json
go -C tests/interop/auth_v3 run . emit > tmp/auth-v3/go-vector.json
go -C tests/interop/auth_v3 run . verify < tmp/auth-v3/go-vector.json
```

To check the Rust-to-Go direction, ask the Rust fixture test to emit a
disposable vector and pass it to the Go verifier.

```sh
mkdir -p tmp/auth-v3
docker run --rm -v "$PWD":/app -w /app \
  -e KOENTJI_AUTH_V3_INTEROP_OUTPUT=/app/tmp/auth-v3/rust-vector.json \
  rust:1.91-bookworm cargo test --locked --features ssr \
  --test auth_v3_crypto verifies_go_to_rust_fixture_and_can_emit_rust_to_go_fixture
go -C tests/interop/auth_v3 run . verify < tmp/auth-v3/rust-vector.json
```

Rust fixture output is opt-in through `KOENTJI_AUTH_V3_INTEROP_OUTPUT`.
Point it to a disposable file. Each generation uses fresh randomness, so
keys and tokens change. Historical results and the tested revisions are in
the [validation record](auth-v3-validation.md).

### Independent Go consumer against the running server

The Go module's `live` command checks bootstrap, enrollment, renewal and exact
replay over HTTP. Start the isolated test server with disposable PostgreSQL,
then create a fresh synthetic license in its dashboard. In the command below,
substitute the issued test credential and use its device binding if needed.
[Local file-provider setup](auth-v3-server.md#running-the-isolated-file-provider-trial)

```sh
KOENTJI_V3_TEST_URL=http://127.0.0.1:3000 \
KOENTJI_V3_TEST_TRUST="$PWD/tmp/auth-v3/trial.json.trust.json" \
KOENTJI_V3_TEST_PRODUCT=example-addon \
KOENTJI_V3_TEST_LICENSE=klab_synthetic_interop_fixture \
go -C tests/interop/auth_v3 run . live
```

`KOENTJI_V3_TEST_PRODUCT` defaults to `example-addon`. Use a concrete ID
even if the verified manifest authorizes all add-ons with `*`. The client
checks the exact ID in each signed challenge, enrollment and lease.
[Product scope and rollout](auth-v3-server.md#add-on-ids-and-rollout)

`KOENTJI_V3_TEST_URL` defaults to `http://127.0.0.1:3000`. Plain HTTP requires
both a loopback hostname or address and an actual loopback connection. HTTPS
uses certificate and hostname verification with TLS 1.2 or later. Set
`KOENTJI_V3_TEST_DEVICE` to the existing legacy binding when the fixture needs
disambiguation. The public trust file must be marked `test_only`.

The consumer refuses redirects, HTTP content encoding, oversized responses,
duplicate JSON and unexpected JOSE protected fields. It verifies the manifest,
the nonce-bound challenge, the encrypted enrollment and nested first lease.
It then renews with the saved installation identity and a fresh challenge
and checks that an exact retry returns the original ciphertext. Give the
synthetic row at least one shared quota unit for the renewal.

Successful output contains four `PASS` summaries. Each invocation generates
client keys in memory, so use a fresh fixture row or perform an audited reset
before rerunning. Implement protected storage, persisted trust state and
restart recovery using the add-on guide. [Add-on installation state](addon-v3-integration.md#store-installation-state)

## Local provider and production gates

The production pilot keeps ES256 signing in OpenBao Transit. The provider
unwraps the P-256 decryption key and credential pepper into Koentji memory for
software use. Native OpenBao ECDH derives keys using HKDF. This JOSE profile
requires Concat KDF. Keep private manifest-signing material outside runtime pods.
[OpenBao runtime configuration](auth-v3-server.md#openbao-runtime-provider)

The isolated file provider uses exportable test keys. Keep plaintext payloads,
private JWKs and diagnostics that include their inputs out of logs.
[Local file-provider setup](auth-v3-server.md#running-the-isolated-file-provider-trial)

A later compromise of a recipient's private key can expose previously recorded
envelopes because the profile uses static recipient ECDH. The server recipient
key protects activation requests, and the installation recipient key protects
operation responses.

For broader rollout, verify root distribution and recovery, epoch handling
and key overlap with the actual add-on. Verify provider identity, least
privilege, operation deadlines and access auditing, and close critical and
high findings from independent review before expanding the pilot. The server
guide tracks the deployment and recovery gates.
[Verification and production gates](auth-v3-server.md#verification-and-production-gates)
