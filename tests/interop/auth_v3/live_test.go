package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"testing"
	"time"

	jose "github.com/go-jose/go-jose/v4"
)

func TestLiveManifestProductScope(t *testing.T) {
	newKey := func() (*ecdsa.PrivateKey, json.RawMessage) {
		key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		if err != nil {
			t.Fatal(err)
		}
		public, err := json.Marshal(jose.JSONWebKey{Key: &key.PublicKey})
		if err != nil {
			t.Fatal(err)
		}
		return key, public
	}
	root, rootPublic := newKey()
	_, signingPublic := newKey()
	_, encryptionPublic := newKey()
	trust := liveTrust{TestOnly: true, RootKID: "root", RootPublic: rootPublic, MinimumEpoch: 1}
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.ES256, Key: root},
		(&jose.SignerOptions{}).WithType(manifestType).WithHeader("kid", trust.RootKID))
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().Unix()
	manifest := liveManifest{
		Version: 3, Issuer: "koentji", Epoch: 1, IssuedAt: now - 1, ExpiresAt: now + 300,
		Signing:    []liveManifestKey{{KID: "signing", Public: signingPublic, NotBefore: now - 1, NotAfter: now + 300}},
		Encryption: []liveManifestKey{{KID: "encryption", Public: encryptionPublic, NotBefore: now - 1, NotAfter: now + 300}},
	}

	for _, tc := range []struct {
		name, product, scope string
		wantOK               bool
	}{
		{"default exact", defaultLiveProduct, defaultLiveProduct, true},
		{"custom exact", "Addon_2.0-beta", "Addon_2.0-beta", true},
		{"wildcard", "Addon_2.0-beta", "*", true},
		{"wrong case", "addon_2.0-beta", "Addon_2.0-beta", false},
		{"wrong addon", "AnotherAddon", "Addon_2.0-beta", false},
		{"pattern scope", "Addon_2.0-beta", "Addon_*", false},
		{"wildcard target", "*", "*", false},
		{"empty target", "", "*", false},
		{"invalid first character", "-addon", "*", false},
		{"non-ASCII target", "Adđon", "*", false},
		{"64 bytes", strings.Repeat("a", 64), "*", true},
		{"65 bytes", strings.Repeat("a", 65), "*", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			manifest.Product = tc.scope
			claims, err := json.Marshal(manifest)
			if err != nil {
				t.Fatal(err)
			}
			signed, err := signer.Sign(claims)
			if err != nil {
				t.Fatal(err)
			}
			token, err := signed.CompactSerialize()
			if err != nil {
				t.Fatal(err)
			}
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Method != http.MethodGet || r.URL.Path != "/v3/keys" {
					http.NotFound(w, r)
					return
				}
				w.Header().Set("Content-Type", "application/jose")
				w.Header().Set("Cache-Control", "no-store")
				_, _ = io.WriteString(w, token)
			}))
			defer server.Close()
			client := liveClient{URL: server.URL, HTTP: server.Client(), Product: tc.product}
			if err := client.bootstrap(trust); (err == nil) != tc.wantOK {
				t.Fatalf("bootstrap returned %v, want success %t", err, tc.wantOK)
			}
		})
	}
}

func TestLiveResultProductBinding(t *testing.T) {
	const product = "Addon_2.0-beta"
	const id = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
	now := time.Now()
	key := liveKey{NotBefore: now.Unix() - 1, NotAfter: now.Unix() + 300}
	client := liveClient{Product: product, Manifest: liveManifest{Product: "*", ExpiresAt: key.NotAfter}, SigningThumb: "signing", EncryptionThumb: "encryption"}
	request := liveRequest{ID: id, Challenge: liveChallenge{ID: id, Nonce: id, Operation: "activate"}, Started: now}

	for _, tc := range []struct {
		name, product, audience string
		wantOK                  bool
	}{
		{"exact", product, product, true},
		{"wildcard product", "*", product, false},
		{"wildcard audience", product, "*", false},
		{"wrong product", "OtherAddon", product, false},
		{"wrong audience", product, "OtherAddon", false},
		{"wrong case", "addon_2.0-beta", "addon_2.0-beta", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			claims := map[string]any{
				"v": json.Number("3"), "iss": "koentji", "aud": tc.audience, "product": tc.product,
				"operation": "activate", "request_id": id, "client_nonce": id, "challenge_id": id,
				"license_id": id, "installation_id": id, "signing_key_thumbprint": client.SigningThumb,
				"encryption_key_thumbprint": client.EncryptionThumb, "authorization_epoch": json.Number("1"),
				"iat": json.Number(strconv.FormatInt(now.Unix(), 10)), "exp": json.Number(strconv.FormatInt(now.Unix()+60, 10)),
				"lease": nil,
			}
			if _, _, _, _, err := client.result(claims, key, request, "", "", false); (err == nil) != tc.wantOK {
				t.Fatalf("enrollment validation returned %v, want success %t", err, tc.wantOK)
			}
			delete(claims, "lease")
			claims["lease_id"] = id
			claims["subscription"] = nil
			claims["features"] = []any{}
			if _, _, _, _, err := client.result(claims, key, request, id, id, true); (err == nil) != tc.wantOK {
				t.Fatalf("lease validation returned %v, want success %t", err, tc.wantOK)
			}
		})
	}
}
