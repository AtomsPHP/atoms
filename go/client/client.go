// Package client calls an Atoms Worker from a native Go application.
package client

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"net/url"
	"reflect"
	"strconv"
	"strings"
	"time"

	"github.com/AtomsPHP/atoms/go/internal/catalog"
	"github.com/AtomsPHP/atoms/go/wire"
)

type Config struct {
	Endpoint         string
	Keys             Keys
	Transport        http.RoundTripper
	ManifestHash     string
	Attempts         int
	Backoff          time.Duration
	Timeout          time.Duration // Per HTTP attempt, including reading the body. Defaults to 10 seconds.
	MaxResponseBytes int64         // Maximum response envelope size. Defaults to 16 MiB.
	TicketTTL        time.Duration // Default lifetime for Ticket calls with a zero TTL.
}

type Client struct {
	endpoint         string
	keys             Keys
	transport        http.RoundTripper
	manifestHash     string
	attempts         int
	backoff          time.Duration
	traceparent      string
	timeout          time.Duration
	maxResponseBytes int64
	ticketTTL        time.Duration
}

func (*Client) String() string   { return "client.Client" }
func (*Client) GoString() string { return "client.Client" }

// New configures the worker endpoint and a transport that sends one HTTP request per attempt.
func New(cfg Config) (*Client, error) {
	u, err := url.Parse(cfg.Endpoint)
	if err != nil || (u.Scheme != "https" && u.Scheme != "http") || u.Hostname() == "" || u.User != nil || u.RawQuery != "" || u.ForceQuery || strings.Contains(cfg.Endpoint, "#") {
		return nil, errors.New("Atoms endpoint requires an HTTP origin and optional path")
	}
	if cfg.Keys.bearer == "" {
		return nil, errors.New(catalog.Message("ATOMS-E105"))
	}
	if cfg.Transport == nil {
		cfg.Transport = http.DefaultTransport
	}
	if cfg.Attempts == 0 {
		cfg.Attempts = 3
	}
	if cfg.Backoff == 0 {
		cfg.Backoff = 100 * time.Millisecond
	}
	if cfg.Timeout == 0 {
		cfg.Timeout = 10 * time.Second
	}
	if cfg.MaxResponseBytes == 0 {
		cfg.MaxResponseBytes = 16 << 20
	}
	if cfg.TicketTTL == 0 {
		cfg.TicketTTL = time.Minute
	}
	if cfg.Timeout < 0 || cfg.MaxResponseBytes < 1 || cfg.MaxResponseBytes == math.MaxInt64 || cfg.TicketTTL.Milliseconds() < 1 {
		return nil, errors.New("Atoms timeout, maximum response bytes and ticket lifetime must be positive")
	}
	if cfg.Attempts < 1 || cfg.Backoff < 0 {
		return nil, errors.New("Atoms attempts must be positive and backoff must be nonnegative")
	}
	return &Client{
		endpoint: strings.TrimRight(u.String(), "/"), keys: cfg.Keys, transport: cfg.Transport,
		manifestHash: cfg.ManifestHash, attempts: cfg.Attempts, backoff: cfg.Backoff,
		timeout: cfg.Timeout, maxResponseBytes: cfg.MaxResponseBytes, ticketTTL: cfg.TicketTTL,
	}, nil
}

// WithTraceparent returns a request-scoped copy carrying an incoming trace.
func (c *Client) WithTraceparent(value string) *Client {
	clone := *c
	clone.traceparent = value
	return &clone
}

func (c *Client) url(route string, parts ...string) (string, error) {
	s := c.endpoint + "/" + route
	for _, p := range parts {
		if p == "" || p == "." || p == ".." {
			return "", errors.New("Atom route segment must be nonempty and cannot be a dot segment")
		}
		s += "/" + url.PathEscape(p)
	}
	return s, nil
}

func (c *Client) WSURL(atom, id string, query url.Values) (string, error) {
	s, err := c.url("ws", atom, id)
	if err != nil {
		return "", err
	}
	s = "ws" + strings.TrimPrefix(s, "http")
	if len(query) > 0 {
		s += "?" + query.Encode()
	}
	return s, nil
}

type Error struct {
	Code        string
	CatalogCode string
	Status      int
	Class       string
	Retryable   bool
	RetryAfter  time.Duration
	Message     string
	Cause       error
}

func (e *Error) Error() string { return e.Message }
func (e *Error) Unwrap() error { return e.Cause }

func Invoke[T any](ctx context.Context, c *Client, atom, id, method string, args ...any) (T, error) {
	var result T
	endpoint, err := c.url("invoke", atom, id, method)
	if err != nil {
		return result, err
	}
	if args == nil {
		args = []any{}
	}
	data, err := wire.Marshal(struct {
		Args []any `json:"args"`
	}{args})
	if err != nil {
		return result, serializationError(err)
	}
	value, err := c.execute(ctx, endpoint, data, atom, id, method)
	if err != nil {
		return result, err
	}
	if err := wire.Unmarshal(value, &result); err != nil {
		return result, &Error{
			Code: "ATOMS-E024", CatalogCode: "ATOMS-E024", Cause: err,
			Message: catalog.Message("ATOMS-E024", "value", "the response", "type", reflect.TypeFor[T]().String(), "location", atom+"."+method),
		}
	}
	return result, nil
}

func serializationError(err error) error {
	return &Error{Code: "ATOMS-E022", CatalogCode: "ATOMS-E022", Message: catalog.Message("ATOMS-E022", "type", err.Error()), Cause: err}
}

func (c *Client) Destroy(ctx context.Context, atom, id string) (bool, error) {
	endpoint, err := c.url("atoms", atom, id)
	if err != nil {
		return false, err
	}
	data, err := c.execute(ctx, endpoint, nil, atom, id, "")
	if err != nil {
		return false, err
	}
	return string(data) == "true", nil
}

func (c *Client) execute(ctx context.Context, endpoint string, data []byte, atom, id, method string) (json.RawMessage, error) {
	attempts := c.attempts
	verb := http.MethodPost
	if method == "" {
		verb = http.MethodDelete
		attempts = 1
	}
	trace := c.traceparent
	if trace == "" {
		var id [24]byte
		rand.Read(id[:])
		trace = "00-" + hex.EncodeToString(id[:16]) + "-" + hex.EncodeToString(id[16:]) + "-01"
	}
	backoff := c.backoff
	for i := 1; ; i++ {
		req, err := http.NewRequestWithContext(ctx, verb, endpoint, bytes.NewReader(data))
		if err != nil {
			return nil, err
		}
		req.Header.Set("Authorization", "Bearer "+c.keys.bearer)
		req.Header.Set("traceparent", trace)
		if c.manifestHash != "" {
			req.Header.Set("X-Atoms-Manifest-Hash", c.manifestHash)
		}
		if method != "" {
			req.Header.Set("Content-Type", "application/json")
		}
		attemptCtx, cancel := context.WithTimeout(ctx, c.timeout)
		result, failure := c.send(req.WithContext(attemptCtx), atom, id, method)
		cancel()
		if failure == nil {
			return result, nil
		}
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		if method == "" {
			failure.Retryable = false
		}
		if !failure.Retryable || i == attempts {
			return nil, failure
		}
		delay := failure.RetryAfter
		if delay <= 0 {
			// Uniform jitter in the upper half of the current interval.
			var random [1]byte
			rand.Read(random[:])
			delay = backoff/2 + time.Duration(float64(backoff/2)*float64(random[0])/255)
			delay = min(delay, c.timeout)
		}
		timer := time.NewTimer(delay)
		select {
		case <-ctx.Done():
			timer.Stop()
			return nil, ctx.Err()
		case <-timer.C:
		}
		if backoff <= math.MaxInt64/2 {
			backoff *= 2
		}
	}
}

func (c *Client) send(req *http.Request, atom, id, method string) (json.RawMessage, *Error) {
	resp, err := c.transport.RoundTrip(req)
	var data []byte
	if err == nil {
		defer resp.Body.Close()
		data, err = io.ReadAll(io.LimitReader(resp.Body, c.maxResponseBytes+1))
		if int64(len(data)) > c.maxResponseBytes {
			return nil, &Error{Code: "invalid_response", Status: resp.StatusCode, Message: "Atoms response exceeds configured size limit"}
		}
	}
	if err != nil {
		// A failed dial precedes the request. Other transport errors can arrive
		// after the Worker has committed the turn, including a truncated reply.
		var op *net.OpError
		dialFailed := resp == nil && errors.As(err, &op) && op.Op == "dial"
		message := "Invoke response unavailable. The turn may have run."
		if method == "" {
			message = "Destroy response unavailable; outcome unknown"
		} else if dialFailed {
			message = "Failed to connect to the Atoms Worker"
		}
		return nil, &Error{Code: "transport", Message: message, Cause: err, Retryable: dialFailed}
	}
	success := resp.StatusCode >= 200 && resp.StatusCode < 300
	var env struct {
		Result    json.RawMessage `json:"result"`
		Destroyed json.RawMessage `json:"destroyed"`
		Error     *struct {
			Code, Message, Class string
			Retryable            bool
		} `json:"error"`
	}
	if err := json.Unmarshal(data, &env); err != nil || env.Error == nil {
		if err == nil && success {
			if method != "" && env.Result != nil {
				return env.Result, nil
			}
			if method == "" && (string(env.Destroyed) == "true" || string(env.Destroyed) == "false") {
				return env.Destroyed, nil
			}
		}
		return nil, &Error{Code: "invalid_response", Status: resp.StatusCode, Message: fmt.Sprintf("Invalid Atoms response (HTTP %d)", resp.StatusCode)}
	}
	f := env.Error
	failure := &Error{Code: f.Code, Status: resp.StatusCode, Message: f.Message, Retryable: f.Retryable}
	switch f.Code {
	case "unknown_atom_type":
		failure.CatalogCode = "ATOMS-E060"
		failure.Retryable = false
	case "turn_deadline_exceeded":
		failure.CatalogCode = "ATOMS-E061"
		failure.Retryable = false
	case "capacity_refused", "rate_limited":
		failure.CatalogCode = "ATOMS-E062"
		failure.Retryable = true
	case "atom_exception":
		failure.Retryable = false
		if f.Class != "" {
			failure.CatalogCode = "ATOMS-E063"
			failure.Class = f.Class
		}
	case "invalid_request", "misconfigured":
		failure.Retryable = false
	case "machine_unavailable", "directory_unavailable", "deploy_in_progress", "internal":
		failure.Retryable = true
	case "":
		failure.Code = "invalid_response"
		failure.Message = "Invalid Atoms error frame"
		failure.Retryable = false
	}
	if success {
		failure.Retryable = false
	}
	if failure.CatalogCode != "" {
		failure.Message = catalog.Message(failure.CatalogCode, "type", atom, "id", id, "method", method, "class", f.Class, "reason", f.Message, "message", f.Message)
	}
	if s, err := strconv.ParseUint(resp.Header.Get("Retry-After"), 10, 64); err == nil || errors.Is(err, strconv.ErrRange) {
		failure.RetryAfter = time.Duration(min(s, uint64(math.MaxInt64/int64(time.Second)))) * time.Second
	}
	return nil, failure
}
