// Independent interoperability harness. Every emitted key is disposable test
// material; this program is not an addon client or a production key provider.
package main

import (
	"bytes"
	"crypto"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"

	jose "github.com/go-jose/go-jose/v4"
)

const jwsType = "koentji-v3-test+jws"
const jweType = "koentji-v3-test+jwe"
const signKID = "test-sign"
const encKID = "test-enc"

type fixture struct {
	TestOnly          bool            `json:"test_only"`
	SigningPrivate    jose.JSONWebKey `json:"signing_private"`
	SigningPublic     jose.JSONWebKey `json:"signing_public"`
	EncryptionPrivate jose.JSONWebKey `json:"encryption_private"`
	EncryptionPublic  jose.JSONWebKey `json:"encryption_public"`
	SigningThumbprint string          `json:"signing_thumbprint"`
	Payload           json.RawMessage `json:"payload"`
	JWS               string          `json:"jws"`
	JWE               string          `json:"jwe"`
}

func generate() (fixture, error) {
	signing, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return fixture{}, err
	}
	encryption, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return fixture{}, err
	}
	f := fixture{
		TestOnly:          true,
		SigningPrivate:    jose.JSONWebKey{Key: signing},
		EncryptionPrivate: jose.JSONWebKey{Key: encryption},
		Payload:           json.RawMessage(`{"v":3,"operation":"interop","producer":"go-jose-v4.1.9"}`),
	}
	f.SigningPublic = f.SigningPrivate.Public()
	f.EncryptionPublic = f.EncryptionPrivate.Public()
	thumb, err := f.SigningPublic.Thumbprint(crypto.SHA256)
	if err != nil {
		return fixture{}, err
	}
	f.SigningThumbprint = base64.RawURLEncoding.EncodeToString(thumb)
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.ES256, Key: signing},
		(&jose.SignerOptions{}).WithType(jose.ContentType(jwsType)).WithHeader("kid", signKID))
	if err != nil {
		return fixture{}, err
	}
	object, err := signer.Sign(f.Payload)
	if err != nil {
		return fixture{}, err
	}
	f.JWS, err = object.CompactSerialize()
	if err != nil {
		return fixture{}, err
	}
	encrypter, err := jose.NewEncrypter(jose.A256GCM,
		jose.Recipient{Algorithm: jose.ECDH_ES_A256KW, Key: &encryption.PublicKey},
		(&jose.EncrypterOptions{}).WithType(jose.ContentType(jweType)).WithContentType("JWT").WithHeader("kid", encKID))
	if err != nil {
		return fixture{}, err
	}
	encrypted, err := encrypter.Encrypt([]byte(f.JWS))
	if err != nil {
		return fixture{}, err
	}
	f.JWE, err = encrypted.CompactSerialize()
	return f, err
}

func verify(f fixture) error {
	if !f.TestOnly {
		return errors.New("fixture must be marked test_only")
	}
	thumb, err := f.SigningPublic.Thumbprint(crypto.SHA256)
	if err != nil {
		return err
	}
	if base64.RawURLEncoding.EncodeToString(thumb) != f.SigningThumbprint {
		return errors.New("thumbprint mismatch")
	}
	object, err := jose.ParseSignedCompact(f.JWS, []jose.SignatureAlgorithm{jose.ES256})
	if err != nil {
		return err
	}
	if len(object.Signatures) != 1 || object.Signatures[0].Protected.KeyID != signKID ||
		object.Signatures[0].Protected.ExtraHeaders["typ"] != jwsType {
		return errors.New("JWS context mismatch")
	}
	payload, err := object.Verify(f.SigningPublic.Key)
	if err != nil {
		return err
	}
	var got, want any
	if err := json.Unmarshal(payload, &got); err != nil {
		return err
	}
	if err := json.Unmarshal(f.Payload, &want); err != nil {
		return err
	}
	a, _ := json.Marshal(got)
	b, _ := json.Marshal(want)
	if !bytes.Equal(a, b) {
		return errors.New("payload mismatch")
	}
	encrypted, err := jose.ParseEncryptedCompact(f.JWE,
		[]jose.KeyAlgorithm{jose.ECDH_ES_A256KW}, []jose.ContentEncryption{jose.A256GCM})
	if err != nil {
		return err
	}
	if encrypted.Header.KeyID != encKID || encrypted.Header.ExtraHeaders["typ"] != jweType ||
		encrypted.Header.ExtraHeaders["cty"] != "JWT" {
		return errors.New("JWE context mismatch")
	}
	inner, err := encrypted.Decrypt(f.EncryptionPrivate.Key)
	if err != nil {
		return err
	}
	if string(inner) != f.JWS {
		return errors.New("nested JWS mismatch")
	}
	return nil
}

func run() error {
	if len(os.Args) != 2 {
		return errors.New("usage: go run . emit|verify|live")
	}
	switch os.Args[1] {
	case "live":
		return runLive()
	case "emit":
		f, err := generate()
		if err != nil {
			return err
		}
		if err := verify(f); err != nil {
			return err
		}
		encoder := json.NewEncoder(os.Stdout)
		encoder.SetIndent("", "  ")
		return encoder.Encode(f)
	case "verify":
		var f fixture
		decoder := json.NewDecoder(io.LimitReader(os.Stdin, 32769))
		decoder.DisallowUnknownFields()
		if err := decoder.Decode(&f); err != nil {
			return err
		}
		if err := verify(f); err != nil {
			return err
		}
		fmt.Println("PASS: Go verified the signature, decrypted the nested JWE, and matched the RFC 7638 thumbprint.")
		return nil
	default:
		return errors.New("usage: go run . emit|verify|live")
	}
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
