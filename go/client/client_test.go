package client

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"io"
	"math"
	"net/http"
	"net/url"
	"os"
	"strings"
	"testing"
	"time"
)

const vectorRoot = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="

type roundTrip func(*http.Request) (*http.Response, error)

func (f roundTrip) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func configured(t *testing.T, rt roundTrip) *Client {
	t.Helper()
	keys, err := DeriveKeys(vectorRoot)
	if err != nil {
		t.Fatal(err)
	}
	c, err := New(Config{Endpoint: "https://worker.example/prefix/", Keys: keys, Transport: rt, ManifestHash: "abc", Backoff: time.Nanosecond})
	if err != nil {
		t.Fatal(err)
	}
	return c
}
func response(status int, body string) *http.Response {
	return &http.Response{StatusCode: status, Header: http.Header{}, Body: io.NopCloser(strings.NewReader(body))}
}

func TestTicketAndDerivationVectors(t *testing.T) {
	k, err := DeriveKeys(" \r\n" + vectorRoot + "\t")
	if err != nil {
		t.Fatal(err)
	}
	if k.bearer != "Dx6RY9LS43pOQhM4PMdaUWx3lk9mfyiiJZFfJtvl9E0=" || base64.StdEncoding.EncodeToString(k.callback) != "o5hmDR6tAEEoECTVtZm/BT1yzFkGWZYcDXXI/V1cYSM=" {
		t.Fatal("HKDF vector mismatch")
	}
	doc, err := os.ReadFile("../../docs/ws-ticket-protocol.md")
	if err != nil {
		t.Fatal(err)
	}
	var nonce [16]byte
	for i := range nonce {
		nonce[i] = byte(i)
	}
	for id, claims := range map[string]map[string]string{"vector-1": {"client_id": "u-42", "name": "Zoë ✨", "path": "a/b"}, "vector-2": nil} {
		ticket, err := k.sign("Room", id, claims, 1755200000000, time.Minute, nonce)
		if err != nil || !strings.Contains(string(doc), "\n"+ticket.Value+"\n") {
			t.Fatalf("%s: ticket differs from protocol fixture: %v", id, err)
		}
	}
	if _, err := k.sign("Room", "id", map[string]string{"ticket": "x"}, 0, time.Minute, nonce); err == nil {
		t.Fatal("accepted reserved claim")
	}
}
func TestTypedInvokePreservesTraceDTOsAndRetries(t *testing.T) {
	type state struct {
		Count int64 `json:"count"`
	}
	attempts := 0
	c := configured(t, func(r *http.Request) (*http.Response, error) {
		attempts++
		if r.Header.Get("traceparent") != "trace" || r.Header.Get("X-Atoms-Manifest-Hash") != "abc" || r.Header.Get("Authorization") != "Bearer Dx6RY9LS43pOQhM4PMdaUWx3lk9mfyiiJZFfJtvl9E0=" {
			t.Fatal("request headers")
		}
		if r.URL.EscapedPath() != "/prefix/invoke/Room/x%2Fy/add" {
			t.Fatal(r.URL)
		}
		data, err := io.ReadAll(r.Body)
		if err != nil || string(data) != `{"args":[{"count":{"$atoms_int64":"-9223372036854775808"}}]}` {
			t.Fatal(string(data), err)
		}
		switch attempts {
		case 1:
			return nil, io.ErrUnexpectedEOF
		case 2:
			return response(429, `{"error":{"code":"rate_limited"}}`), nil
		}
		return response(200, `{"result":{"count":{"$atoms_int64":"9223372036854775807"}}}`), nil
	}).WithTraceparent("trace")
	got, err := Invoke[state](context.Background(), c, "Room", "x/y", "add", state{math.MinInt64})
	if err != nil || attempts != 3 || got.Count != math.MaxInt64 {
		t.Fatal(got, err, attempts)
	}
	u, err := c.WSURL("Room", "x/y", url.Values{"ticket": {"a+b/c"}})
	if err != nil || u != "wss://worker.example/prefix/ws/Room/x%2Fy?ticket=a%2Bb%2Fc" {
		t.Fatal(u, err)
	}
}

func TestDestroyAndDeadlineAreNeverRetried(t *testing.T) {
	for _, code := range []string{"turn_deadline_exceeded", "capacity_refused", "transport", "destroyed", "malformed"} {
		t.Run(code, func(t *testing.T) {
			calls := 0
			c := configured(t, func(r *http.Request) (*http.Response, error) {
				calls++
				switch code {
				case "transport":
					return nil, io.ErrUnexpectedEOF
				case "destroyed":
					return response(200, `{"destroyed":false}`), nil
				case "malformed":
					return response(200, `{"destroyed":null}`), nil
				}
				return response(503, `{"error":{"code":"`+code+`","message":"later","retryable":true}}`), nil
			})
			var err error
			if code == "turn_deadline_exceeded" {
				_, err = Invoke[int](context.Background(), c, "Room", "i", "go")
			} else {
				_, err = c.Destroy(context.Background(), "Room", "i")
			}
			if calls != 1 {
				t.Fatal(calls)
			}
			if code == "destroyed" && err != nil {
				t.Fatal(err)
			}
			if code != "destroyed" {
				var e *Error
				if !errors.As(err, &e) || e.Retryable {
					t.Fatalf("%v", err)
				}
			}
		})
	}
}

func TestAttemptLimitsAndRetryAfterBudget(t *testing.T) {
	calls := 0
	c := configured(t, func(req *http.Request) (*http.Response, error) {
		calls++
		deadline, ok := req.Context().Deadline()
		if !ok || time.Until(deadline) > 10*time.Second {
			t.Fatal("attempt missing default deadline")
		}
		resp := response(429, `{"error":{"code":"rate_limited"}}`)
		resp.Header.Set("Retry-After", "300")
		return resp, nil
	})
	_, err := Invoke[int](t.Context(), c, "Counter", "a", "increment")
	var failure *Error
	if calls != 1 || !errors.As(err, &failure) || failure.RetryAfter != 5*time.Minute {
		t.Fatal(calls, err)
	}

	c.transport = roundTrip(func(*http.Request) (*http.Response, error) { return response(200, `{"result":1}`), nil })
	c.maxResponseBytes = int64(len(`{"result":1}`))
	if value, err := Invoke[int](t.Context(), c, "Counter", "a", "read"); err != nil || value != 1 {
		t.Fatal(value, err)
	}
	c.maxResponseBytes--
	if _, err := Invoke[int](t.Context(), c, "Counter", "a", "read"); !errors.As(err, &failure) || failure.Code != "invalid_response" || failure.Retryable {
		t.Fatal(err)
	}
	c.maxResponseBytes++
	if _, err := Invoke[bool](t.Context(), c, "Counter", "a", "read"); !errors.As(err, &failure) || failure.Code != "ATOMS-E024" {
		t.Fatal(err)
	}
}

func TestTicketDefaultAndCanonicalCallbackFields(t *testing.T) {
	c := configured(t, nil)
	before := time.Now().UnixMilli()
	ticket, err := c.Ticket("Room", "a", nil, 0)
	if err != nil || ticket.ExpiresAt < before+60000 || ticket.ExpiresAt > time.Now().UnixMilli()+60000 {
		t.Fatal(ticket.ExpiresAt, err)
	}
	mac := hmac.New(sha256.New, c.keys.callback)
	mac.Write([]byte("v1\n1\nx\n{}"))
	signature := base64.StdEncoding.EncodeToString(mac.Sum(nil))
	if !c.keys.VerifyCallback("1", "x", signature, []byte("{}")) || c.keys.VerifyCallback("1", "x", signature[:10]+"\n"+signature[10:], []byte("{}")) {
		t.Fatal("signature encoding")
	}
	if c.keys.BearerToken() == vectorRoot {
		t.Fatal("root returned by BearerToken")
	}
}
