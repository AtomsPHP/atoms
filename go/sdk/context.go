// Package sdk provides the host operations available to a Go Atom.
package sdk

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"

	"github.com/AtomsPHP/atoms/go/wire"
)

// Identity names the Durable Object handling the turn.
type Identity struct {
	Type string `json:"type"`
	ID   string `json:"id"`
}
type Error struct {
	Code    string `json:"code"`
	Message string `json:"message"`
	Class   string `json:"class,omitempty"`
}

func (e *Error) Error() string { return e.Message }

// Host is implemented by the Worker ABI and by the native SQLite harness.
type Host interface {
	Call(request []byte, pending bool) ([]byte, error)
	Transaction(func() error) error
}

type Context struct {
	Identity Identity
	host     Host
}

func NewContext(identity Identity, host Host) *Context { return &Context{identity, host} }

type response struct {
	OK          bool                `json:"ok"`
	Error       *Error              `json:"error"`
	Rows        json.RawMessage     `json:"rows"`
	RowsWritten int64               `json:"rows_written"`
	Value       json.RawMessage     `json:"value"`
	Due         *int64              `json:"due_at_ms"`
	Status      int                 `json:"status"`
	Headers     map[string][]string `json:"headers"`
	Body        string              `json:"body"`
}
type object = map[string]any

func (c *Context) call(pending bool, op string, fields object) (response, error) {
	if fields == nil {
		fields = object{}
	}
	fields["op"] = op
	var r response
	msg, err := json.Marshal(fields)
	if err != nil {
		return r, err
	}
	data, err := c.host.Call(msg, pending)
	if err != nil {
		return r, err
	}
	if err = json.Unmarshal(data, &r); err != nil {
		return r, err
	}
	if !r.OK {
		if r.Error != nil {
			return r, r.Error
		}
		return r, errors.New("host reply omitted error")
	}
	return r, nil
}
func (c *Context) command(op string, fields object) error {
	_, err := c.call(false, op, fields)
	return err
}
func (c *Context) Transaction(f func() error) error { return c.host.Transaction(f) }

// SQLite distinguishes integer and real bindings. JS numbers bind as REAL, so
// every integral Go binding uses the bridge's explicit signed INTEGER tag.
func sqlBinding(v any) (any, error) {
	var n int64
	switch x := v.(type) {
	case nil, string, float64, float32:
		return v, nil
	case bool:
		if x {
			n = 1
		}
	case int:
		n = int64(x)
	case int8:
		n = int64(x)
	case int16:
		n = int64(x)
	case int32:
		n = int64(x)
	case int64:
		n = x
	case uint:
		return unsignedSQL(uint64(x))
	case uint8:
		n = int64(x)
	case uint16:
		n = int64(x)
	case uint32:
		n = int64(x)
	case uint64:
		return unsignedSQL(x)
	default:
		return nil, fmt.Errorf("unsupported SQLite binding %T", v)
	}
	return integerBinding(n), nil
}
func unsignedSQL(n uint64) (any, error) {
	if n > 1<<63-1 {
		return nil, errors.New("SQLite integer is outside signed int64")
	}
	return integerBinding(int64(n)), nil
}
func integerBinding(n int64) object { return object{"$atoms_int64": strconv.FormatInt(n, 10)} }
func (c *Context) sql(mode, sql string, bindings []any) (response, error) {
	args := make([]any, len(bindings))
	for i, v := range bindings {
		b, err := sqlBinding(v)
		if err != nil {
			return response{}, err
		}
		args[i] = b
	}
	return c.call(false, "sql.exec", object{"sql": sql, "mode": mode, "bindings": args})
}
func (c *Context) Execute(sql string, bindings ...any) (int64, error) {
	r, err := c.sql("run", sql, bindings)
	return r.RowsWritten, err
}
func (c *Context) Query(dest any, sql string, bindings ...any) error {
	r, err := c.sql("rows", sql, bindings)
	if err != nil {
		return err
	}
	return wire.Unmarshal(r.Rows, dest)
}
func (c *Context) Config(key string, dest any) error {
	r, err := c.call(false, "config.get", object{"key": key})
	if err != nil {
		return err
	}
	return wire.Unmarshal(r.Value, dest)
}
func (c *Context) Schedule(name string, dueAtMS int64) error {
	return c.command("timer.schedule", object{"name": name, "due_at_ms": dueAtMS})
}
func (c *Context) Cancel(name string) error { return c.command("timer.cancel", object{"name": name}) }
func (c *Context) ScheduledAt(name string) (*int64, error) {
	r, err := c.call(false, "timer.get", object{"name": name})
	return r.Due, err
}
func (c *Context) Dispatch(job string, args any) error {
	if args == nil {
		args = object{}
	}
	body, err := json.Marshal(object{"job": job, "args": args})
	if err != nil {
		return err
	}
	return c.command("dispatch.enqueue", object{"job": job, "body": string(body)})
}

// Kept in sync with the framework catalog by TestCallbackFailureCatalog. The
// guest only needs this single entry, including its remediation text.
const callbackFailure = "ATOMS-E083: Callback to the monolith for %s/%s::%s failed: %s. Fix: The Atom reached your app but the call did not succeed. Check that the callback route is mounted and reachable from Cloudflare, that the Methods class exists for this Atom type, and that ATOMS_CALLBACK_TIMEOUT_MS is long enough for the endpoint."

func (c *Context) App(dest any, method string, args ...any) error {
	if args == nil {
		args = []any{}
	}
	body, err := json.Marshal(object{"atom": c.Identity, "method": method, "args": args})
	if err != nil {
		return err
	}
	r, err := c.call(true, "app.call", object{"body": string(body)})
	if err != nil {
		return err
	}
	var reply struct {
		Result json.RawMessage `json:"result"`
	}
	fail := func(reason string) error {
		return &Error{Code: "atom_exception", Message: fmt.Sprintf(callbackFailure, c.Identity.Type, c.Identity.ID, method, reason)}
	}
	if r.Status != 200 {
		// Callback diagnostics include at most 200 printable body bytes.
		excerpt := []byte(r.Body)
		if len(excerpt) > 200 {
			excerpt = append(excerpt[:200], '.', '.', '.')
		}
		for i, b := range excerpt {
			if b < 32 || b > 126 {
				excerpt[i] = '?'
			}
		}
		return fail(fmt.Sprintf("the monolith answered HTTP %d: %s", r.Status, excerpt))
	}
	if err := json.Unmarshal([]byte(r.Body), &reply); err != nil {
		return fail("invalid callback response: " + err.Error())
	}
	if len(reply.Result) == 0 {
		return fail("the monolith did not answer with a result envelope")
	}
	if dest == nil {
		return nil
	}
	decoder := json.NewDecoder(bytes.NewReader(reply.Result))
	decoder.UseNumber()
	return decoder.Decode(dest)
}

type HTTPResponse struct {
	Status  int
	Headers map[string][]string
	Body    []byte
}

func (c *Context) HTTP(method, url string, headers [][2]string, body []byte) (HTTPResponse, error) {
	if headers == nil {
		headers = [][2]string{}
	}
	r, err := c.call(true, "http.fetch", object{"method": method, "url": url, "headers": headers, "body": body})
	if err != nil {
		return HTTPResponse{}, err
	}
	b, err := base64.StdEncoding.DecodeString(r.Body)
	return HTTPResponse{r.Status, r.Headers, b}, err
}
func (c *Context) Send(conn, text string) error {
	return c.command("ws.send", object{"conn": conn, "payload": text})
}
func (c *Context) SendBinary(conn string, data []byte) error {
	return c.command("ws.send", object{"conn": conn, "payload_b64": base64.StdEncoding.EncodeToString(data)})
}
func (c *Context) Close(conn string, code uint16, reason string) error {
	return c.command("ws.close", object{"conn": conn, "code": code, "reason": reason})
}
func frame(payload any) ([]byte, error) {
	var b []byte
	if raw, ok := payload.(json.RawMessage); ok {
		if !json.Valid(raw) {
			return nil, errors.New("invalid JSON frame")
		}
		b = bytes.TrimSpace(raw)
	} else {
		var err error
		b, err = json.Marshal(payload)
		if err != nil {
			return nil, err
		}
	}
	if len(b) == 0 || (b[0] != '{' && b[0] != '[') {
		return nil, errors.New("WebSocket payload must be an object or array")
	}
	return b, nil
}
func (c *Context) SendJSON(conn string, payload any) error {
	b, err := frame(payload)
	if err != nil {
		return err
	}
	if b[0] == '[' {
		if len(bytes.TrimSpace(b[1:len(b)-1])) != 0 {
			return errors.New("WebSocket frame must be an object")
		}
		b = []byte("{}")
	}
	return c.Send(conn, string(b))
}
func (c *Context) Broadcast(channel string, payload any) error {
	b, err := frame(payload)
	if err != nil {
		return err
	}
	name, err := json.Marshal(channel)
	if err != nil {
		return err
	}
	return c.command("ws.broadcast", object{"channel": channel, "frame": `{"kind":"broadcast","channel":` + string(name) + `,"payload":` + string(b) + "}"})
}
