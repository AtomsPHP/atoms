package laravelatoms

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strconv"
	"strings"
	"time"
	"unicode/utf16"

	"github.com/AtomsPHP/atoms/go/client"
	"github.com/AtomsPHP/atoms/go/internal/catalog"
	"go.laravel.com/web"
)

type receiver struct {
	keys          []client.Keys
	methods       map[string]Methods
	jobs          map[string]Job
	nonces        *nonces
	window, limit int64
}

type ArgumentError string

func (e ArgumentError) Error() string { return string(e) }

func (r *receiver) ServeHTTP(w http.ResponseWriter, req *http.Request) {
	res := r.receive(req)
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(res.Status)
	_, _ = w.Write(res.Body)
}

func (r *receiver) receive(req *http.Request) (res *web.Response) {
	defer func() {
		if recovered := recover(); recovered != nil {
			slog.ErrorContext(req.Context(), "Atoms callback panicked", "panic_type", fmt.Sprintf("%T", recovered))
			res = failure(500, "internal", "Callback execution failed.")
		}
	}()
	body, err := io.ReadAll(io.LimitReader(req.Body, r.limit+1))
	if err != nil {
		return failure(400, "ATOMS-E064", "Callback body could not be read.")
	}
	if int64(len(body)) > r.limit {
		return failure(413, "invalid_request", "Callback body exceeds the configured limit.")
	}
	ts, nonce := req.Header.Get("X-Atoms-Timestamp"), req.Header.Get("X-Atoms-Nonce")
	valid := false
	for _, key := range r.keys {
		if key.VerifyCallback(ts, nonce, req.Header.Get("X-Atoms-Signature"), body) {
			valid = true
		}
	}
	if !valid {
		return catalogFailure(401, "ATOMS-E064")
	}
	now := time.Now().Unix()
	timestamp, err := strconv.ParseInt(ts, 10, 64)
	fresh := func(t int64) bool {
		return err == nil && !strings.HasPrefix(ts, "+") && timestamp >= t-r.window && timestamp <= t+r.window
	}
	if nonce == "" || !fresh(now) {
		return catalogFailure(401, "ATOMS-E065")
	}
	claimed, claimErr := r.nonces.claim(req.Context(), nonce, now)
	if errors.Is(claimErr, invalidStore) {
		return catalogFailure(503, "ATOMS-E111")
	}
	if claimErr != nil {
		slog.ErrorContext(req.Context(), "Atoms callback nonce recording failed", "error_type", fmt.Sprintf("%T", claimErr))
		return catalogFailure(503, "ATOMS-E112")
	}
	if !claimed || !fresh(time.Now().Unix()) {
		return catalogFailure(401, "ATOMS-E065")
	}

	var payload struct {
		Atom        struct{ Type, ID string }
		Method, Job string
		Args        json.RawMessage
	}
	if trimmed := bytes.TrimSpace(body); len(trimmed) != 0 {
		if !json.Valid(trimmed) {
			return failure(400, "ATOMS-E064", "Callback body was not valid JSON.")
		}
		if trimmed[0] == '{' {
			if err := json.Unmarshal(trimmed, &payload); err != nil {
				return failure(422, "ATOMS-E024", "Invalid callback payload fields.")
			}
		}
	}
	switch kind := req.Header.Get("X-Atoms-Kind"); kind {
	case "methods":
		methods, ok := r.methods[payload.Atom.Type]
		if !ok {
			return catalogFailure(422, "ATOMS-E066", "atomType", payload.Atom.Type, "expectedClass", payload.Atom.Type+"\\Methods")
		}
		handler, ok := methods.Handlers[payload.Method]
		if !ok {
			return catalogFailure(422, "ATOMS-E030", "atom", payload.Atom.Type, "method", payload.Method, "methodsClass", methods.Name)
		}
		var args []json.RawMessage
		if payload.Args != nil && json.Unmarshal(payload.Args, &args) != nil {
			return failure(422, "ATOMS-E024", "Methods arguments must be positional.")
		}
		value, err := handler(req.Context(), args)
		if err != nil {
			return handlerFailure(req, err)
		}
		return jsonResponse(200, map[string]any{"result": value})
	case "job":
		name := payload.Job
		if name == "" {
			name = "(none)"
		}
		job, ok := r.jobs[name]
		if !ok {
			return catalogFailure(422, "ATOMS-E033", "atom", "callback", "class", name)
		}
		if len(payload.Args) == 0 || string(payload.Args) == "null" {
			payload.Args = json.RawMessage("{}")
		}
		if err := job.dispatch(req.Context(), payload.Args); err != nil {
			return handlerFailure(req, err)
		}
		return jsonResponse(200, map[string]bool{"queued": true})
	default:
		return failure(422, "ATOMS-E066", fmt.Sprintf("Unknown callback kind '%s'.", kind))
	}
}

func handlerFailure(req *http.Request, err error) *web.Response {
	var argument ArgumentError
	if errors.As(err, &argument) {
		return failure(422, "ATOMS-E024", argument.Error())
	}
	slog.ErrorContext(req.Context(), "Atoms callback handler failed", "kind", req.Header.Get("X-Atoms-Kind"), "error_type", fmt.Sprintf("%T", err))
	return failure(500, "internal", strings.NewReplacer("\r", " ", "\n", " ", "\x00", " ").Replace(err.Error()))
}

func catalogFailure(status int, code string, params ...string) *web.Response {
	return failure(status, code, catalog.Message(code, params...))
}
func failure(status int, code, message string) *web.Response {
	return jsonResponse(status, map[string]any{"error": map[string]string{"code": code, "message": message}})
}

func jsonResponse(status int, value any) *web.Response {
	var out bytes.Buffer
	enc := json.NewEncoder(&out)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(value); err != nil {
		return failure(500, "internal", "Callback result could not be encoded.")
	}
	// PHP callback envelopes escape non-ASCII characters and preserve slashes.
	var escaped bytes.Buffer
	for _, c := range strings.TrimSuffix(out.String(), "\n") {
		if c < 128 {
			escaped.WriteByte(byte(c))
			continue
		}
		for _, unit := range utf16.Encode([]rune{c}) {
			fmt.Fprintf(&escaped, "\\u%04x", unit)
		}
	}
	return &web.Response{Status: status, Header: http.Header{"Content-Type": {"application/json"}}, Body: escaped.Bytes()}
}
