package sdk

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
)

type Connection struct {
	ID       string   `json:"id"`
	Channels []string `json:"channels"`
}
type Message struct {
	Data   []byte
	Binary bool
}
type Event struct {
	Kind     string
	Atom     Identity
	Method   string
	Args     []json.RawMessage
	Name     string
	Conn     Connection
	Params   json.RawMessage
	Payload  string
	Binary   bool
	Code     uint16
	Reason   string
	WasClean bool
}
type Handler func(*Context, Event) (any, error)

// NewHandler constructs a receiver once per residency and routes lifecycle,
// socket and timer events through the optional methods implemented by it.
func NewHandler[T any](create func(*Context) T, invoke func(T, string, []json.RawMessage) (any, error)) Handler {
	var receiver T
	var active bool
	return func(c *Context, e Event) (any, error) {
		if !active {
			receiver = create(c)
			active = true
		}
		r := any(receiver)
		switch e.Kind {
		case "invoke":
			return invoke(receiver, e.Method, e.Args)
		case "activate":
			if h, ok := r.(interface{ OnActivation() error }); ok {
				return nil, h.OnActivation()
			}
		case "deactivate":
			if h, ok := r.(interface{ OnDeactivation() error }); ok {
				return nil, h.OnDeactivation()
			}
		case "timer":
			if h, ok := r.(interface{ OnTimer(string) error }); ok {
				return nil, h.OnTimer(e.Name)
			}
		case "ws.connect":
			if h, ok := r.(interface {
				OnConnect(Connection, json.RawMessage) error
			}); ok {
				return nil, h.OnConnect(e.Conn, e.Params)
			}
		case "ws.message":
			if h, ok := r.(interface {
				OnMessage(Connection, Message) error
			}); ok {
				b := []byte(e.Payload)
				if e.Binary {
					var err error
					b, err = base64.StdEncoding.DecodeString(e.Payload)
					if err != nil {
						return nil, err
					}
				}
				return nil, h.OnMessage(e.Conn, Message{b, e.Binary})
			}
		case "ws.close":
			if h, ok := r.(interface {
				OnDisconnect(Connection, uint16, string, bool) error
			}); ok {
				return nil, h.OnDisconnect(e.Conn, e.Code, e.Reason, e.WasClean)
			}
		default:
			return nil, fmt.Errorf("unknown guest event %q", e.Kind)
		}
		return nil, nil
	}
}
