package sdk

import (
	"encoding/json"
	"fmt"
	"math"
	"reflect"
	"testing"

	"github.com/AtomsPHP/atoms/go/internal/catalog"
)

type callFunc func([]byte, bool) ([]byte, error)

func (f callFunc) Call(request []byte, pending bool) ([]byte, error) { return f(request, pending) }
func (f callFunc) Transaction(run func() error) error                { return run() }

func TestCallbackFailureCatalog(t *testing.T) {
	ctx := NewContext(Identity{"Probe", "a"}, callFunc(func([]byte, bool) ([]byte, error) {
		return []byte(`{"ok":true,"status":503,"body":"try later"}`), nil
	}))
	err := ctx.App(nil, "add")
	want := catalog.Message("ATOMS-E083", "atom", "Probe/a", "method", "add", "reason", "the monolith answered HTTP 503: try later")
	if err == nil || err.Error() != want {
		t.Errorf("got %v, want %s", err, want)
	}
}

func TestSocketFramesAndHostReplies(t *testing.T) {
	var operations []string
	ctx := NewContext(Identity{}, callFunc(func(raw []byte, pending bool) ([]byte, error) {
		var r struct {
			Op, Channel, Frame, Payload, Body string
			Key, Name                         string
			Due                               int64 `json:"due_at_ms"`
		}
		if err := json.Unmarshal(raw, &r); err != nil {
			return nil, err
		}
		if pending != (r.Op == "http.fetch") {
			t.Fatalf("wrong pending flag for %s", r.Op)
		}
		operations = append(operations, r.Op)
		switch r.Op {
		case "config.get":
			if r.Key != "setting" {
				t.Fatalf("key %s", r.Key)
			}
			return []byte(`{"ok":true,"value":{"$atoms_int64":"9223372036854775807"}}`), nil
		case "ws.send":
			if r.Payload != "{}" {
				t.Fatalf("payload %s", r.Payload)
			}
		case "ws.broadcast":
			if r.Channel != "game" || r.Frame != `{"kind":"broadcast","channel":"game","payload":[1]}` {
				t.Fatalf("frame %s", r.Frame)
			}
		case "timer.schedule", "timer.get", "timer.cancel":
			if r.Name != "alarm" || (r.Op == "timer.schedule" && r.Due != 1234) {
				t.Fatalf("timer request %s", raw)
			}
			return []byte(`{"ok":true,"due_at_ms":1234}`), nil
		case "http.fetch":
			if r.Body != "AP8=" {
				t.Fatalf("HTTP bytes %s", r.Body)
			}
			return []byte(`{"ok":true,"status":200,"body":"AP8="}`), nil
		default:
			t.Fatalf("unexpected operation %s", r.Op)
		}
		return []byte(`{"ok":true}`), nil
	}))
	var value int64
	if err := ctx.Config("setting", &value); err != nil || value != math.MaxInt64 {
		t.Fatalf("config %v %v", value, err)
	}
	if err := ctx.SendJSON("c", json.RawMessage(" [] ")); err != nil {
		t.Fatal(err)
	}
	if err := ctx.SendJSON("c", []int{1}); err == nil {
		t.Fatal("accepted a non-empty list as a direct socket frame")
	}
	if err := ctx.Broadcast("game", []int{1}); err != nil {
		t.Fatal(err)
	}
	if err := ctx.Schedule("alarm", 1234); err != nil {
		t.Fatal(err)
	}
	due, err := ctx.ScheduledAt("alarm")
	if err != nil || due == nil || *due != 1234 {
		t.Fatalf("timer %v %v", due, err)
	}
	if err := ctx.Cancel("alarm"); err != nil {
		t.Fatal(err)
	}
	reply, err := ctx.HTTP("POST", "https://unit.test", nil, []byte{0, 255})
	if err != nil || reply.Status != 200 || !reflect.DeepEqual(reply.Body, []byte{0, 255}) {
		t.Fatalf("reply %+v %v", reply, err)
	}
	want := []string{"config.get", "ws.send", "ws.broadcast", "timer.schedule", "timer.get", "timer.cancel", "http.fetch"}
	if !reflect.DeepEqual(operations, want) {
		t.Errorf("got %v", operations)
	}
}

func TestSQLBindingLimits(t *testing.T) {
	for _, v := range []any{uint64(math.MaxUint64), []byte{1, 2}} {
		if _, err := sqlBinding(v); err == nil {
			t.Errorf("accepted %T", v)
		}
	}
	for _, tc := range []struct {
		v    any
		want string
	}{{true, "1"}, {false, "0"}, {uint64(math.MaxInt64), "9223372036854775807"}, {int64(math.MinInt64), "-9223372036854775808"}} {
		got, err := sqlBinding(tc.v)
		if err != nil || !reflect.DeepEqual(got, object{"$atoms_int64": tc.want}) {
			t.Errorf("binding %v: %v %v", tc.v, got, err)
		}
	}
}

type eventProbe struct {
	message Message
	conn    Connection
}

func (r *eventProbe) OnMessage(conn Connection, message Message) error {
	r.message, r.conn = message, conn
	return nil
}
func TestMessageEvents(t *testing.T) {
	probe := &eventProbe{}
	handle := NewHandler(func(*Context) *eventProbe { return probe }, func(*eventProbe, string, []json.RawMessage) (any, error) {
		return nil, fmt.Errorf("unexpected invocation")
	})
	conn := Connection{ID: "client", Channels: []string{"updates"}}
	for _, e := range []Event{{Kind: "ws.message", Conn: conn, Payload: "text"}, {Kind: "ws.message", Conn: conn, Payload: "dGV4dA==", Binary: true}} {
		if _, err := handle(nil, e); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(probe.conn, conn) || probe.message.Binary != e.Binary || string(probe.message.Data) != "text" {
			t.Fatalf("message %+v", probe)
		}
	}
	if _, err := handle(nil, Event{Kind: "ws.message", Binary: true, Payload: "bad"}); err == nil {
		t.Fatal("accepted invalid binary message")
	}
}
