//go:build tinygo && wasm_unknown

package sdk

import (
	"bytes"
	"encoding/json"
	"errors"
	"runtime"
	"unsafe"

	"github.com/AtomsPHP/atoms/go/wire"
)

//go:wasmimport atoms sync
func hostSync(ptr, length uint32) uint64

//go:wasmimport atoms transaction
func hostTransaction(token uint32) uint32

var buffers = map[uint32][]byte{}

func addr(buf []byte) uint32 {
	if len(buf) == 0 {
		panic("empty guest buffer")
	}
	return uint32(uintptr(unsafe.Pointer(&buf[0])))
}
func owned(p, n uint32) []byte {
	b, ok := buffers[p]
	if !ok || n == 0 || uint32(len(b)) != n {
		panic("invalid guest buffer")
	}
	return b
}
func retain(b []byte) uint32 {
	p := addr(b)
	buffers[p] = b
	return p
}
func Allocate(n uint32) uint32 { return retain(make([]byte, n)) }
func Free(p, n uint32)         { owned(p, n); delete(buffers, p) }
func pack(data []byte) uint64  { return uint64(retain(data))<<32 | uint64(len(data)) }
func marshal(v any) []byte {
	b, err := json.Marshal(v)
	if err != nil {
		panic("invalid guest ABI envelope")
	}
	return b
}

type reactor struct {
	steps   chan step
	done    chan struct{}
	waiting chan []byte
	tx      *transaction
}
type step struct {
	data   []byte
	resume chan []byte // nil on the final step
}
type transaction struct {
	token   uint32
	run     func() error
	entered bool
	err     error
}

var current *reactor
var serial uint32

func (r *reactor) active() error {
	select {
	case <-r.done:
		return &Error{Code: "tx_state", Message: "Guest context belongs to a finished turn"}
	default:
		return nil
	}
}

func (r *reactor) Call(req []byte, pending bool) ([]byte, error) {
	if err := r.active(); err != nil {
		return nil, err
	}
	if pending {
		if r.tx != nil {
			return nil, &Error{Code: "tx_state", Message: "Cannot await a host operation in a transaction"}
		}
		response := make(chan []byte)
		request := step{data: marshal(struct {
			Pending json.RawMessage `json:"pending"`
		}{req}), resume: response}
		select {
		case r.steps <- request:
		case <-r.done:
			return nil, r.active()
		}
		select {
		case reply := <-response:
			return reply, nil
		case <-r.done:
			return nil, r.active()
		}
	}
	pair := hostSync(addr(req), uint32(len(req)))
	runtime.KeepAlive(req)
	p, n := uint32(pair>>32), uint32(pair)
	// Go keeps the underlying storage alive after ownership leaves the buffer map.
	b := owned(p, n)
	Free(p, n)
	return b, nil
}
func (r *reactor) Transaction(f func() error) error {
	if err := r.active(); err != nil {
		return err
	}
	if r.tx != nil {
		return &Error{Code: "tx_state", Message: "Nested transaction"}
	}
	serial++
	if serial == 0 {
		serial++
	}
	tx := &transaction{token: serial, run: f}
	r.tx = tx
	status := hostTransaction(tx.token)
	r.tx = nil
	if tx.err != nil {
		return tx.err
	}
	if !tx.entered || status != 1 {
		return &Error{Code: "tx_state", Message: "Storage rejected the transaction"}
	}
	return nil
}
func RunTransaction(token uint32) uint32 {
	if current == nil {
		panic("transaction outside a turn")
	}
	tx := current.tx
	if tx == nil || tx.token != token || tx.entered {
		panic("invalid transaction callback")
	}
	tx.entered = true
	tx.err = tx.run()
	if tx.err != nil {
		return 0
	}
	return 1
}

func turnResult(value any, err error) []byte {
	var result []byte
	if err == nil {
		result, err = wire.Marshal(value)
	}
	if err != nil {
		cause := &Error{Code: "atom_exception", Message: err.Error(), Class: "atoms_go.Error"}
		var host *Error
		if errors.As(err, &host) {
			cause = host
		}
		return marshal(struct {
			OK    bool   `json:"ok"`
			Error *Error `json:"error"`
		}{false, cause})
	}
	return marshal(struct {
		OK     bool            `json:"ok"`
		Result json.RawMessage `json:"result"`
	}{true, result})
}

func (r *reactor) next() uint64 {
	for {
		s := <-r.steps
		if s.resume == nil {
			current = nil
			return pack(s.data)
		}
		// A handler may finish while another goroutine is still waiting to issue
		// a host call. It can no longer perform a side effect for that turn.
		if r.active() != nil {
			continue
		}
		r.waiting = s.resume
		return pack(s.data)
	}
}

func Start(handler Handler, p, n uint32) uint64 {
	if current != nil {
		panic("turn already active")
	}
	var event Event
	if err := json.Unmarshal(owned(p, n), &event); err != nil {
		panic("invalid host event")
	}
	r := &reactor{steps: make(chan step), done: make(chan struct{})}
	current = r
	go func() {
		v, err := handler(NewContext(event.Atom, r), event)
		result := turnResult(v, err)
		close(r.done)
		r.steps <- step{data: result}
	}()
	return r.next()
}

func Poll(p, n uint32) uint64 {
	r := current
	if r == nil || r.waiting == nil {
		panic("no turn awaiting a reply")
	}
	resume := r.waiting
	r.waiting = nil
	select {
	// The host frees this input as soon as Poll returns. Another pending
	// goroutine may produce the next step before this receiver decodes it.
	case resume <- bytes.Clone(owned(p, n)):
	case <-r.done:
	}
	return r.next()
}
