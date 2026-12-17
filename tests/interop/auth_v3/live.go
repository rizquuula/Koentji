// A disposable full-protocol Go consumer for an isolated Koentji server.
// It deliberately has no keystore, pending-request persistence, or restart
// recovery and must not be shipped as an addon client.
package main

import (
	"bytes"
	"context"
	"crypto"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"mime"
	"net"
	"net/http"
	"net/url"
	"os"
	"regexp"
	"strings"
	"time"

	jose "github.com/go-jose/go-jose/v4"
)

const liveLimit = 32768
const defaultLiveProduct = "retailplay-addon"
const manifestType = "koentji-v3-manifest+jws"
const challengeType = "koentji-v3-challenge+jws"
const activationType = "koentji-v3-activate+jws"
const authType = "koentji-v3-auth+jws"
const enrollmentType = "koentji-v3-enrollment+jws"
const leaseType = "koentji-v3-lease+jws"
const requestEnvelopeType = "koentji-v3-request+jwe"
const responseEnvelopeType = "koentji-v3-response+jwe"

var liveProductPattern = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$`)

type liveTrust struct {
	TestOnly     bool            `json:"test_only"`
	RootKID      string          `json:"root_kid"`
	RootPublic   json.RawMessage `json:"root_public_jwk"`
	MinimumEpoch int64           `json:"minimum_manifest_epoch"`
}

type liveManifestKey struct {
	KID       string          `json:"kid"`
	Public    json.RawMessage `json:"jwk"`
	NotBefore int64           `json:"not_before"`
	NotAfter  int64           `json:"not_after"`
}

type liveManifest struct {
	Version    int64             `json:"v"`
	Issuer     string            `json:"iss"`
	Product    string            `json:"product"`
	Epoch      int64             `json:"epoch"`
	IssuedAt   int64             `json:"iat"`
	ExpiresAt  int64             `json:"exp"`
	Signing    []liveManifestKey `json:"signing_keys"`
	Encryption []liveManifestKey `json:"encryption_keys"`
}

type liveKey struct {
	KID       string
	Key       jose.JSONWebKey
	NotBefore int64
	NotAfter  int64
}

type liveClient struct {
	URL              string
	HTTP             *http.Client
	Product          string
	Manifest         liveManifest
	Signing          map[string]liveKey
	Encryption       map[string]liveKey
	ClientSigning    *ecdsa.PrivateKey
	ClientEncryption *ecdsa.PrivateKey
	SigningThumb     string
	EncryptionThumb  string
}

type liveChallenge struct {
	ID         string
	Nonce      string
	Operation  string
	Encryption liveKey
	Deadline   time.Time
}

type liveRequest struct {
	ID        string
	Challenge liveChallenge
	Started   time.Time
}

// Reject duplicate object members before a typed decoder or JOSE library can
// overwrite them. The profile bounds input, nesting, and total JSON values.
func liveJSON(raw []byte) (any, error) {
	if len(raw) == 0 || len(raw) > liveLimit {
		return nil, errors.New("JSON size is outside the test profile.")
	}
	d := json.NewDecoder(bytes.NewReader(raw))
	d.UseNumber()
	nodes := 0
	value, err := liveJSONValue(d, 0, &nodes)
	if err != nil {
		return nil, errors.New("Invalid or duplicate JSON in the test profile.")
	}
	if _, err := d.Token(); err != io.EOF {
		return nil, errors.New("Trailing JSON data is forbidden.")
	}
	return value, nil
}

func liveJSONValue(d *json.Decoder, depth int, nodes *int) (any, error) {
	if depth > 16 || *nodes >= 1024 {
		return nil, errors.New("JSON resource limit.")
	}
	*nodes++
	token, err := d.Token()
	if err != nil {
		return nil, err
	}
	if delimiter, ok := token.(json.Delim); ok {
		switch delimiter {
		case '{':
			object := map[string]any{}
			for d.More() {
				member, err := d.Token()
				if err != nil {
					return nil, err
				}
				key, ok := member.(string)
				if !ok {
					return nil, errors.New("Invalid object key.")
				}
				if _, exists := object[key]; exists {
					return nil, errors.New("Duplicate object key.")
				}
				value, err := liveJSONValue(d, depth+1, nodes)
				if err != nil {
					return nil, err
				}
				object[key] = value
			}
			end, err := d.Token()
			if err != nil || end != json.Delim('}') {
				return nil, errors.New("Invalid object.")
			}
			return object, nil
		case '[':
			array := []any{}
			for d.More() {
				value, err := liveJSONValue(d, depth+1, nodes)
				if err != nil {
					return nil, err
				}
				array = append(array, value)
			}
			end, err := d.Token()
			if err != nil || end != json.Delim(']') {
				return nil, errors.New("Invalid array.")
			}
			return array, nil
		default:
			return nil, errors.New("Unexpected JSON delimiter.")
		}
	}
	return token, nil
}

func liveObject(raw []byte) (map[string]any, error) {
	value, err := liveJSON(raw)
	if err != nil {
		return nil, err
	}
	object, ok := value.(map[string]any)
	if !ok {
		return nil, errors.New("A JSON object is required.")
	}
	return object, nil
}

func liveTyped(raw []byte, output any) error {
	if _, err := liveJSON(raw); err != nil {
		return err
	}
	d := json.NewDecoder(bytes.NewReader(raw))
	d.DisallowUnknownFields()
	if err := d.Decode(output); err != nil {
		return errors.New("Unexpected fields or invalid typed JSON.")
	}
	return nil
}

func liveExact(object map[string]any, fields ...string) bool {
	if len(object) != len(fields) {
		return false
	}
	for _, field := range fields {
		if _, ok := object[field]; !ok {
			return false
		}
	}
	return true
}

func liveString(object map[string]any, field string) string {
	value, _ := object[field].(string)
	return value
}

func liveInteger(object map[string]any, field string) (int64, bool) {
	value, ok := object[field].(json.Number)
	if !ok {
		return 0, false
	}
	integer, err := value.Int64()
	return integer, err == nil
}

func liveBase64(encoded string, length int) ([]byte, error) {
	if encoded == "" || len(encoded) > liveLimit {
		return nil, errors.New("Invalid base64url size.")
	}
	raw, err := base64.RawURLEncoding.Strict().DecodeString(encoded)
	if err != nil || base64.RawURLEncoding.EncodeToString(raw) != encoded || (length >= 0 && len(raw) != length) {
		return nil, errors.New("Noncanonical base64url or incorrect field size.")
	}
	return raw, nil
}

func liveNonce(encoded string) bool { _, err := liveBase64(encoded, 32); return err == nil }

func liveID() (string, error) {
	bytes := make([]byte, 32)
	if _, err := rand.Read(bytes); err != nil {
		return "", errors.New("Random identifier generation failed.")
	}
	return base64.RawURLEncoding.EncodeToString(bytes), nil
}

func liveKID(kid string) bool {
	if len(kid) == 0 || len(kid) > 128 {
		return false
	}
	for _, r := range kid {
		if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_' || r == ':') {
			return false
		}
	}
	return true
}

func livePublic(raw []byte) (jose.JSONWebKey, error) {
	object, err := liveObject(raw)
	if err != nil || !liveExact(object, "kty", "crv", "x", "y") || liveString(object, "kty") != "EC" || liveString(object, "crv") != "P-256" {
		return jose.JSONWebKey{}, errors.New("A public P-256 JWK with four exact members is required.")
	}
	for _, name := range []string{"x", "y"} {
		if _, err := liveBase64(liveString(object, name), 32); err != nil {
			return jose.JSONWebKey{}, err
		}
	}
	var key jose.JSONWebKey
	if err := json.Unmarshal(raw, &key); err != nil {
		return key, errors.New("Invalid public JWK.")
	}
	public, ok := key.Key.(*ecdsa.PublicKey)
	if !ok || public.Curve != elliptic.P256() || !public.Curve.IsOnCurve(public.X, public.Y) || !key.IsPublic() || !key.Valid() {
		return key, errors.New("Invalid P-256 public point.")
	}
	return key, nil
}

func liveThumb(key jose.JSONWebKey) (string, error) {
	thumb, err := key.Thumbprint(crypto.SHA256)
	if err != nil {
		return "", errors.New("Public key thumbprint failed.")
	}
	return base64.RawURLEncoding.EncodeToString(thumb), nil
}

func liveHeader(token string, segments int, typ, kid string) (map[string]any, error) {
	if len(token) > liveLimit {
		return nil, errors.New("JOSE envelope exceeds the profile limit.")
	}
	parts := strings.Split(token, ".")
	if len(parts) != segments || !(segments == 3 || segments == 5) {
		return nil, errors.New("Only compact JOSE is accepted.")
	}
	decoded := make([][]byte, segments)
	for i, part := range parts {
		raw, err := liveBase64(part, -1)
		if err != nil {
			return nil, err
		}
		decoded[i] = raw
	}
	if len(decoded[0]) > 4096 || segments == 3 && len(decoded[2]) != 64 ||
		segments == 5 && (len(decoded[1]) != 40 || len(decoded[2]) != 12 || len(decoded[4]) != 16) {
		return nil, errors.New("Invalid JOSE component length.")
	}
	header, err := liveObject(decoded[0])
	if err != nil {
		return nil, err
	}
	if liveString(header, "typ") != typ || !liveKID(liveString(header, "kid")) || kid != "" && liveString(header, "kid") != kid {
		return nil, errors.New("JOSE type or key context mismatch.")
	}
	if segments == 3 {
		if !liveExact(header, "alg", "typ", "kid") || liveString(header, "alg") != "ES256" {
			return nil, errors.New("Unsupported JWS profile.")
		}
	} else {
		if !liveExact(header, "alg", "enc", "typ", "cty", "kid", "epk") || liveString(header, "alg") != "ECDH-ES+A256KW" ||
			liveString(header, "enc") != "A256GCM" || liveString(header, "cty") != "JWT" {
			return nil, errors.New("Unsupported JWE profile.")
		}
		epk, err := json.Marshal(header["epk"])
		if err != nil {
			return nil, errors.New("Invalid ephemeral key.")
		}
		if _, err := livePublic(epk); err != nil {
			return nil, err
		}
	}
	return header, nil
}

func liveVerify(token string, key jose.JSONWebKey, typ, kid string) (map[string]any, error) {
	if _, err := liveHeader(token, 3, typ, kid); err != nil {
		return nil, err
	}
	object, err := jose.ParseSignedCompact(token, []jose.SignatureAlgorithm{jose.ES256})
	if err != nil {
		return nil, errors.New("JWS parsing failed.")
	}
	raw, err := object.Verify(key.Key)
	if err != nil {
		return nil, errors.New("JWS signature verification failed.")
	}
	return liveObject(raw)
}

func liveHTTPClient(base string) (*http.Client, string, error) {
	u, err := url.Parse(base)
	if err != nil || u.Host == "" || u.User != nil || u.RawQuery != "" || u.ForceQuery || u.Fragment != "" || u.Path != "" && u.Path != "/" ||
		!(u.Scheme == "http" || u.Scheme == "https") {
		return nil, "", errors.New("Invalid test server base URL.")
	}
	host := strings.ToLower(u.Hostname())
	loopback := host == "localhost" || net.ParseIP(host) != nil && net.ParseIP(host).IsLoopback()
	if u.Scheme == "http" && !loopback {
		return nil, "", errors.New("Plain HTTP is permitted only for a loopback test server.")
	}
	dialer := &net.Dialer{Timeout: 5 * time.Second}
	transport := &http.Transport{
		DisableCompression: true, TLSHandshakeTimeout: 5 * time.Second, ResponseHeaderTimeout: 5 * time.Second,
		TLSClientConfig: &tls.Config{MinVersion: tls.VersionTLS12},
		DialContext: func(ctx context.Context, network, address string) (net.Conn, error) {
			conn, err := dialer.DialContext(ctx, network, address)
			if err != nil {
				return nil, err
			}
			if u.Scheme == "http" {
				peer, ok := conn.RemoteAddr().(*net.TCPAddr)
				if !ok || !peer.IP.IsLoopback() {
					conn.Close()
					return nil, errors.New("HTTP peer is not loopback.")
				}
			}
			return conn, nil
		},
	}
	client := &http.Client{Transport: transport, Timeout: 10 * time.Second,
		CheckRedirect: func(*http.Request, []*http.Request) error { return errors.New("Redirect refused.") }}
	return client, strings.TrimRight(base, "/"), nil
}

func (c *liveClient) exchange(path string, body []byte, contentType string) ([]byte, time.Time, error) {
	started := time.Now()
	if len(body) > liveLimit {
		return nil, started, errors.New("Test request is too large.")
	}
	method := http.MethodPost
	if body == nil {
		method = http.MethodGet
	}
	request, err := http.NewRequest(method, c.URL+path, bytes.NewReader(body))
	if err != nil {
		return nil, started, errors.New("HTTP request creation failed.")
	}
	request.Header.Set("Accept", "application/jose")
	if body != nil {
		request.Header.Set("Content-Type", contentType)
	}
	response, err := c.HTTP.Do(request)
	if err != nil {
		return nil, started, errors.New("HTTP exchange failed, including any refused redirect.")
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return nil, started, fmt.Errorf("Unexpected test HTTP status: %d.", response.StatusCode)
	}
	media, _, err := mime.ParseMediaType(response.Header.Get("Content-Type"))
	if err != nil || media != "application/jose" || response.Header.Get("Content-Encoding") != "" ||
		!strings.Contains(strings.ToLower(response.Header.Get("Cache-Control")), "no-store") {
		return nil, started, errors.New("Unexpected HTTP response headers.")
	}
	raw, err := io.ReadAll(io.LimitReader(response.Body, liveLimit+1))
	if err != nil || len(raw) == 0 || len(raw) > liveLimit {
		return nil, started, errors.New("Invalid HTTP response size or body.")
	}
	return raw, started, nil
}

func (c *liveClient) bootstrap(trust liveTrust) error {
	if !liveProductPattern.MatchString(c.Product) {
		return errors.New("KOENTJI_V3_TEST_PRODUCT must be a concrete addon ID.")
	}
	root, err := livePublic(trust.RootPublic)
	if err != nil || !trust.TestOnly || trust.MinimumEpoch < 1 || !liveKID(trust.RootKID) {
		return errors.New("Invalid public test trust.")
	}
	raw, _, err := c.exchange("/v3/keys", nil, "")
	if err != nil {
		return err
	}
	claims, err := liveVerify(string(raw), root, manifestType, trust.RootKID)
	if err != nil {
		return err
	}
	encoded, err := json.Marshal(claims)
	if err != nil {
		return errors.New("Manifest claims encoding failed.")
	}
	if err := liveTyped(encoded, &c.Manifest); err != nil {
		return err
	}
	m := c.Manifest
	now := time.Now().Unix()
	if m.Version != 3 || m.Issuer != "koentji" || (m.Product != c.Product && m.Product != "*") || m.Epoch < trust.MinimumEpoch ||
		m.IssuedAt > now || m.IssuedAt < now-86400 || m.ExpiresAt <= now || m.ExpiresAt > m.IssuedAt+86400 ||
		len(m.Signing) == 0 || len(m.Signing) > 8 || len(m.Encryption) == 0 || len(m.Encryption) > 8 {
		return errors.New("Invalid manifest context, epoch or validity.")
	}
	c.Signing = map[string]liveKey{}
	c.Encryption = map[string]liveKey{}
	rootThumb, err := liveThumb(root)
	if err != nil {
		return err
	}
	thumbs := map[string]bool{rootThumb: true}
	ids := map[string]bool{trust.RootKID: true}
	for _, group := range []struct {
		entries []liveManifestKey
		target  map[string]liveKey
	}{{m.Signing, c.Signing}, {m.Encryption, c.Encryption}} {
		for _, entry := range group.entries {
			key, err := livePublic(entry.Public)
			if err != nil {
				return err
			}
			thumb, err := liveThumb(key)
			if err != nil {
				return err
			}
			if !liveKID(entry.KID) || ids[entry.KID] || thumbs[thumb] || entry.NotBefore < m.IssuedAt || entry.NotAfter > m.ExpiresAt || entry.NotAfter <= entry.NotBefore {
				return errors.New("Invalid or reused manifest key role.")
			}
			ids[entry.KID] = true
			thumbs[thumb] = true
			group.target[entry.KID] = liveKey{entry.KID, key, entry.NotBefore, entry.NotAfter}
		}
	}
	return nil
}

func (c *liveClient) online(token, typ string) (map[string]any, liveKey, error) {
	header, err := liveHeader(token, 3, typ, "")
	if err != nil {
		return nil, liveKey{}, err
	}
	key, ok := c.Signing[liveString(header, "kid")]
	now := time.Now().Unix()
	if !ok || now < key.NotBefore || now >= key.NotAfter || now >= c.Manifest.ExpiresAt {
		return nil, key, errors.New("Unknown or inactive online signing key.")
	}
	claims, err := liveVerify(token, key.Key, typ, key.KID)
	return claims, key, err
}

func (c *liveClient) validity(claims map[string]any, key liveKey, start time.Time, maxSeconds int64) (time.Time, error) {
	iat, okIAT := liveInteger(claims, "iat")
	exp, okEXP := liveInteger(claims, "exp")
	now := time.Now().Unix()
	if !okIAT || !okEXP || iat < now-600 || iat > now+5 || exp <= now || exp <= iat || exp > iat+maxSeconds || iat < key.NotBefore || exp > key.NotAfter || exp > c.Manifest.ExpiresAt {
		return time.Time{}, errors.New("Invalid signed issue time or expiry.")
	}
	deadline := start.Add(time.Duration(exp-iat) * time.Second)
	// Subtract elapsed request time through the monotonic anchor, and also
	// respect the signed absolute deadline conservatively on this same-host
	// test runner. Clock tolerance must never add lease time.
	received := time.Now()
	wallDeadline := received.Add(time.Unix(exp, 0).Sub(received))
	if wallDeadline.Before(deadline) {
		deadline = wallDeadline
	}
	if !time.Now().Before(deadline) {
		return time.Time{}, errors.New("Signed monotonic time budget has elapsed.")
	}
	return deadline, nil
}

func (c *liveClient) challenge(operation string) (liveChallenge, error) {
	nonce, err := liveID()
	if err != nil {
		return liveChallenge{}, err
	}
	body, _ := json.Marshal(map[string]any{"v": 3, "product": c.Product, "operation": operation, "client_nonce": nonce})
	raw, start, err := c.exchange("/v3/challenge", body, "application/json")
	if err != nil {
		return liveChallenge{}, err
	}
	claims, signing, err := c.online(string(raw), challengeType)
	if err != nil {
		return liveChallenge{}, err
	}
	v, ok := liveInteger(claims, "v")
	if !liveExact(claims, "v", "iss", "aud", "product", "operation", "challenge_id", "client_nonce", "encryption_kid", "iat", "exp") || !ok || v != 3 ||
		liveString(claims, "iss") != "koentji" || liveString(claims, "aud") != c.Product || liveString(claims, "product") != c.Product ||
		liveString(claims, "operation") != operation || liveString(claims, "client_nonce") != nonce || !liveNonce(liveString(claims, "challenge_id")) {
		return liveChallenge{}, errors.New("Challenge context mismatch.")
	}
	deadline, err := c.validity(claims, signing, start, 60)
	if err != nil {
		return liveChallenge{}, err
	}
	encryption, ok := c.Encryption[liveString(claims, "encryption_kid")]
	iat, _ := liveInteger(claims, "iat")
	exp, _ := liveInteger(claims, "exp")
	if !ok || iat < encryption.NotBefore || exp > encryption.NotAfter {
		return liveChallenge{}, errors.New("Unknown or inactive challenge encryption key.")
	}
	return liveChallenge{liveString(claims, "challenge_id"), nonce, operation, encryption, deadline}, nil
}

func (c *liveClient) envelope(challenge liveChallenge, license, device, installation string) (string, liveRequest, error) {
	id, err := liveID()
	if err != nil {
		return "", liveRequest{}, err
	}
	if !time.Now().Before(challenge.Deadline) {
		return "", liveRequest{}, errors.New("Challenge expired before request construction.")
	}
	path := "/v3/activate"
	typ := activationType
	claims := map[string]any{"v": 3, "product": c.Product, "aud": "koentji", "operation": challenge.Operation, "method": "POST", "request_id": id, "client_nonce": challenge.Nonce, "challenge_id": challenge.ID}
	if challenge.Operation == "auth" {
		path = "/v3/auth"
		typ = authType
		claims["installation_id"] = installation
	} else {
		claims["license_key"] = license
		if device != "" {
			claims["legacy_device"] = device
		}
		claims["signing_jwk"] = jose.JSONWebKey{Key: &c.ClientSigning.PublicKey}
		claims["encryption_jwk"] = jose.JSONWebKey{Key: &c.ClientEncryption.PublicKey}
	}
	claims["path"] = path
	raw, err := json.Marshal(claims)
	if err != nil {
		return "", liveRequest{}, errors.New("Test claims encoding failed.")
	}
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.ES256, Key: c.ClientSigning}, (&jose.SignerOptions{}).WithType(jose.ContentType(typ)).WithHeader("kid", c.SigningThumb))
	if err != nil {
		return "", liveRequest{}, errors.New("Test signer creation failed.")
	}
	signed, err := signer.Sign(raw)
	if err != nil {
		return "", liveRequest{}, errors.New("Test request signing failed.")
	}
	inner, err := signed.CompactSerialize()
	if err != nil {
		return "", liveRequest{}, errors.New("Test request serialization failed.")
	}
	encrypter, err := jose.NewEncrypter(jose.A256GCM, jose.Recipient{Algorithm: jose.ECDH_ES_A256KW, Key: challenge.Encryption.Key.Key},
		(&jose.EncrypterOptions{}).WithType(requestEnvelopeType).WithContentType("JWT").WithHeader("kid", challenge.Encryption.KID))
	if err != nil {
		return "", liveRequest{}, errors.New("Test request encrypter creation failed.")
	}
	encrypted, err := encrypter.Encrypt([]byte(inner))
	if err != nil {
		return "", liveRequest{}, errors.New("Test request encryption failed.")
	}
	envelope, err := encrypted.CompactSerialize()
	if err != nil {
		return "", liveRequest{}, errors.New("Test envelope serialization failed.")
	}
	return envelope, liveRequest{ID: id, Challenge: challenge}, nil
}

func (c *liveClient) response(raw []byte, typ string) (map[string]any, liveKey, error) {
	if _, err := liveHeader(string(raw), 5, responseEnvelopeType, c.EncryptionThumb); err != nil {
		return nil, liveKey{}, err
	}
	encrypted, err := jose.ParseEncryptedCompact(string(raw), []jose.KeyAlgorithm{jose.ECDH_ES_A256KW}, []jose.ContentEncryption{jose.A256GCM})
	if err != nil {
		return nil, liveKey{}, errors.New("Response JWE parsing failed.")
	}
	inner, err := encrypted.Decrypt(c.ClientEncryption)
	if err != nil {
		return nil, liveKey{}, errors.New("Response decryption failed.")
	}
	return c.online(string(inner), typ)
}

func (c *liveClient) result(claims map[string]any, key liveKey, request liveRequest, license, installation string, lease bool) (string, string, int64, time.Time, error) {
	fields := []string{"v", "iss", "aud", "product", "operation", "request_id", "client_nonce", "challenge_id", "license_id", "installation_id", "signing_key_thumbprint", "encryption_key_thumbprint", "authorization_epoch", "iat", "exp"}
	if lease {
		fields = append(fields, "lease_id", "subscription", "features")
	} else {
		fields = append(fields, "lease")
	}
	v, okV := liveInteger(claims, "v")
	epoch, okEpoch := liveInteger(claims, "authorization_epoch")
	if !liveExact(claims, fields...) || !okV || v != 3 || !okEpoch || epoch < 1 || liveString(claims, "iss") != "koentji" || liveString(claims, "aud") != c.Product || liveString(claims, "product") != c.Product ||
		liveString(claims, "operation") != request.Challenge.Operation || liveString(claims, "request_id") != request.ID || liveString(claims, "client_nonce") != request.Challenge.Nonce || liveString(claims, "challenge_id") != request.Challenge.ID ||
		liveString(claims, "signing_key_thumbprint") != c.SigningThumb || liveString(claims, "encryption_key_thumbprint") != c.EncryptionThumb ||
		!liveNonce(liveString(claims, "license_id")) || !liveNonce(liveString(claims, "installation_id")) || license != "" && liveString(claims, "license_id") != license || installation != "" && liveString(claims, "installation_id") != installation {
		return "", "", 0, time.Time{}, errors.New("Enrollment or lease identity/context mismatch.")
	}
	deadline, err := c.validity(claims, key, request.Started, 300)
	if err != nil {
		return "", "", 0, time.Time{}, err
	}
	if lease {
		if !liveNonce(liveString(claims, "lease_id")) {
			return "", "", 0, time.Time{}, errors.New("Invalid lease identity.")
		}
		features, ok := claims["features"].([]any)
		if !ok || len(features) > 64 {
			return "", "", 0, time.Time{}, errors.New("Invalid feature list.")
		}
		subscription, isString := claims["subscription"].(string)
		if isString {
			if len(subscription) == 0 || len(subscription) > 100 || len(features) != 1 || features[0] != subscription {
				return "", "", 0, time.Time{}, errors.New("Unexpected trial entitlement mapping.")
			}
		} else if claims["subscription"] != nil || len(features) != 0 {
			return "", "", 0, time.Time{}, errors.New("Invalid empty entitlement mapping.")
		}
	}
	return liveString(claims, "license_id"), liveString(claims, "installation_id"), epoch, deadline, nil
}

func runLive() error {
	base := os.Getenv("KOENTJI_V3_TEST_URL")
	if base == "" {
		base = "http://127.0.0.1:3000"
	}
	client, base, err := liveHTTPClient(base)
	if err != nil {
		return err
	}
	defer client.CloseIdleConnections()
	path := os.Getenv("KOENTJI_V3_TEST_TRUST")
	license := os.Getenv("KOENTJI_V3_TEST_LICENSE")
	device := os.Getenv("KOENTJI_V3_TEST_DEVICE")
	if path == "" || len(license) == 0 || len(license) > 255 || len(device) > 255 {
		return errors.New("Set public test trust and a synthetic fixture license; optional device must be at most 255 bytes.")
	}
	file, err := os.Open(path)
	if err != nil {
		return errors.New("Cannot open public test trust.")
	}
	trustRaw, err := io.ReadAll(io.LimitReader(file, liveLimit+1))
	file.Close()
	if err != nil {
		return errors.New("Cannot read public test trust.")
	}
	var trust liveTrust
	if err := liveTyped(trustRaw, &trust); err != nil {
		return err
	}
	product, configured := os.LookupEnv("KOENTJI_V3_TEST_PRODUCT")
	if !configured {
		product = defaultLiveProduct
	}
	c := &liveClient{URL: base, HTTP: client, Product: product}
	if err := c.bootstrap(trust); err != nil {
		return err
	}
	fmt.Println("PASS: Go verified the root-signed manifest, key roles, active periods, and minimum epoch.")
	c.ClientSigning, err = ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return errors.New("Client signing key generation failed.")
	}
	c.ClientEncryption, err = ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return errors.New("Client encryption key generation failed.")
	}
	c.SigningThumb, err = liveThumb(jose.JSONWebKey{Key: &c.ClientSigning.PublicKey})
	if err != nil {
		return err
	}
	c.EncryptionThumb, err = liveThumb(jose.JSONWebKey{Key: &c.ClientEncryption.PublicKey})
	if err != nil {
		return err
	}
	if c.SigningThumb == c.EncryptionThumb {
		return errors.New("Client key roles must be distinct.")
	}
	challenge, err := c.challenge("activate")
	if err != nil {
		return err
	}
	envelope, request, err := c.envelope(challenge, license, device, "")
	if err != nil {
		return err
	}
	raw, started, err := c.exchange("/v3/activate", []byte(envelope), "application/jose")
	request.Started = started
	if err != nil {
		return err
	}
	claims, signing, err := c.response(raw, enrollmentType)
	if err != nil {
		return err
	}
	licenseID, installationID, epoch, deadline, err := c.result(claims, signing, request, "", "", false)
	if err != nil {
		return err
	}
	lease, ok := claims["lease"].(map[string]any)
	if !ok {
		return errors.New("Enrollment has no nested lease.")
	}
	_, _, nestedEpoch, nestedDeadline, err := c.result(lease, signing, request, licenseID, installationID, true)
	if err != nil {
		return err
	}
	if nestedEpoch != epoch || claims["iat"] != lease["iat"] || claims["exp"] != lease["exp"] {
		return errors.New("Enrollment and nested lease disagree.")
	}
	// Both validations must pass against the same signed timestamps. Separate
	// wall-to-monotonic conversions can differ slightly on a host; preserve the
	// earlier conservative budget instead of demanding identical clock samples.
	if nestedDeadline.Before(deadline) {
		deadline = nestedDeadline
	}
	if !time.Now().Before(deadline) {
		return errors.New("The first lease expired during enrollment verification.")
	}
	fmt.Println("PASS: Go activated one synthetic credential and verified the encrypted enrollment, identity, keys, entitlement, and bounded first lease.")
	challenge, err = c.challenge("auth")
	if err != nil {
		return err
	}
	envelope, request, err = c.envelope(challenge, "", "", installationID)
	if err != nil {
		return err
	}
	raw, started, err = c.exchange("/v3/auth", []byte(envelope), "application/jose")
	request.Started = started
	if err != nil {
		return err
	}
	claims, signing, err = c.response(raw, leaseType)
	if err != nil {
		return err
	}
	_, _, renewedEpoch, _, err := c.result(claims, signing, request, licenseID, installationID, true)
	if err != nil {
		return err
	}
	if renewedEpoch < epoch {
		return errors.New("Authorization epoch regressed.")
	}
	initialFeatures, _ := json.Marshal(lease["features"])
	renewedFeatures, _ := json.Marshal(claims["features"])
	if !bytes.Equal(initialFeatures, renewedFeatures) || lease["subscription"] != claims["subscription"] {
		return errors.New("The isolated fixture entitlement changed during renewal.")
	}
	fmt.Println("PASS: Go renewed through a fresh verified challenge without resending the raw credential.")
	retried, _, err := c.exchange("/v3/auth", []byte(envelope), "application/jose")
	if err != nil {
		return err
	}
	if !bytes.Equal(raw, retried) {
		return errors.New("Exact retry changed the persisted response.")
	}
	fmt.Println("PASS: An identical encrypted renewal retry returned the exact original ciphertext and deadline.")
	return nil
}
