package client

import (
	"bytes"
	"crypto/hkdf"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"regexp"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/AtomsPHP/atoms/go/internal/catalog"
)

// Keys contains the purpose-specific keys derived from a shared root.
type Keys struct {
	bearer           string
	callback, ticket []byte
}

func (Keys) String() string   { return "client.Keys" }
func (Keys) GoString() string { return "client.Keys" }

// BearerToken returns the derived authorization credential for Worker requests.
func (k Keys) BearerToken() string { return k.bearer }

func DeriveKeys(root string) (Keys, error) {
	text := strings.Trim(root, " \t\r\n\v\f")
	decoded, err := base64.StdEncoding.Strict().DecodeString(text)
	if err != nil || len(decoded) != 32 || base64.StdEncoding.EncodeToString(decoded) != text {
		return Keys{}, errors.New(catalog.Message("ATOMS-E105"))
	}
	derive := func(label string) []byte {
		key, err := hkdf.Key(sha256.New, decoded, nil, label, 32)
		if err != nil {
			panic(err)
		}
		return key
	}
	return Keys{base64.StdEncoding.EncodeToString(derive("atoms/bearer/v1")), derive("atoms/callback/v1"), derive("atoms/ws-ticket/v1")}, nil
}

func (k Keys) VerifyCallback(timestamp, nonce, signature string, body []byte) bool {
	if strings.ContainsAny(timestamp+nonce+signature, "\r\n") {
		return false
	}
	sig, err := base64.StdEncoding.Strict().DecodeString(signature)
	if err != nil || len(k.callback) != sha256.Size || len(sig) != sha256.Size {
		return false
	}
	mac := hmac.New(sha256.New, k.callback)
	mac.Write([]byte("v1\n" + timestamp + "\n" + nonce + "\n"))
	mac.Write(body)
	return hmac.Equal(mac.Sum(nil), sig)
}

type Ticket struct {
	Value     string
	ExpiresAt int64
}

func (c *Client) Ticket(atom, id string, claims map[string]string, ttl time.Duration) (Ticket, error) {
	if ttl == 0 {
		ttl = c.ticketTTL
	}
	var nonce [16]byte
	rand.Read(nonce[:])
	return c.keys.sign(atom, id, claims, time.Now().UnixMilli(), ttl, nonce)
}

var atomName = regexp.MustCompile("^[A-Za-z_][A-Za-z_0-9]*$")

func (k Keys) sign(atom, id string, claims map[string]string, now int64, ttl time.Duration, nonce [16]byte) (Ticket, error) {
	invalid := func(reason string) (Ticket, error) {
		return Ticket{}, errors.New(catalog.Message("ATOMS-E068", "type", atom, "id", id, "reason", reason))
	}
	if !atomName.MatchString(atom) || id == "" || !utf8.ValidString(id) {
		return invalid("Invalid Atom type or ID")
	}
	if ttl.Milliseconds() <= 0 {
		return invalid("Lifetime must be positive")
	}
	size := 0
	for key, val := range claims {
		if key == "channels" || key == "ticket" || !utf8.ValidString(key) || !utf8.ValidString(val) {
			return invalid("Invalid claim")
		}
		size += len(key) + len(val)
	}
	if len(claims) > 16 || size > 2048 {
		return invalid("Claims exceed ticket limits")
	}
	if claims == nil {
		claims = map[string]string{}
	}
	exp := now + ttl.Milliseconds()
	payload := struct {
		Type    string            `json:"t"`
		ID      string            `json:"i"`
		Expires int64             `json:"exp"`
		Nonce   string            `json:"jti"`
		Claims  map[string]string `json:"claims"`
	}{atom, id, exp, hex.EncodeToString(nonce[:]), claims}
	var buf bytes.Buffer
	e := json.NewEncoder(&buf)
	e.SetEscapeHTML(false)
	if err := e.Encode(payload); err != nil {
		return invalid("Invalid payload")
	}
	part := base64.RawURLEncoding.EncodeToString(bytes.TrimSuffix(buf.Bytes(), []byte("\n")))
	mac := hmac.New(sha256.New, k.ticket)
	mac.Write([]byte("v1\n" + part))
	value := "v1." + part + "." + base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
	if len(value) > 8192 {
		return invalid("Ticket exceeds 8192 bytes")
	}
	return Ticket{value, exp}, nil
}
