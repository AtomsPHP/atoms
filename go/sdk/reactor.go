//go:build tinygo && wasm_unknown

package sdk

import (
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

func addr(buf []byte) uint32 { return uint32(uintptr(unsafe.Pointer(&buf[0]))) }
func owned(p, n uint32) []byte {
	b, ok := buffers[p]
	if !ok || n == 0 || uint32(len(b)) != n {
		panic("invalid guest buffer")
	}
	return b
}
func retain(b []byte) uint32 {
	if len(b) == 0 {
		panic("empty guest buffer")
	}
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
	pending chan []byte
	resume  chan []byte
	tx      *transaction
	serial  uint32
}
type transaction struct {
	token   uint32
	run     func() error
	entered bool
	err     error
}

var current reactor
var turnActive bool
var ctx *Context

func (r *reactor) Call(req []byte, pending bool) ([]byte, error) {
	if pending {
		if r.tx != nil {
			return nil, &Error{Code: "tx_state", Message: "Cannot await a host operation in a transaction"}
		}
		r.pending <- marshal(struct {
			Pending json.RawMessage `json:"pending"`
		}{req})
		// Poll copies the host's borrowed reply before crossing the channel.
		return <-r.resume, nil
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
	if r.tx != nil {
		return &Error{Code: "tx_state", Message: "Nested transaction"}
	}
	r.serial++
	if r.serial == 0 {
		r.serial++
	}
	tx := &transaction{token: r.serial, run: f}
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

func Start(handler Handler, p, n uint32) uint64 {
	if turnActive {
		panic("turn already active")
	}
	var event Event
	if err := json.Unmarshal(owned(p, n), &event); err != nil {
		panic("invalid host event")
	}
	if ctx == nil {
		ctx = NewContext(event.Atom, &current)
	}
	turnActive = true
	current.pending = make(chan []byte)
	current.resume = make(chan []byte)
	go func() {
		v, err := handler(ctx, event)
		b := turnResult(v, err)
		turnActive = false
		current.pending <- b
	}()
	return pack(<-current.pending)
}

func Poll(p, n uint32) uint64 {
	if !turnActive {
		panic("no turn awaiting a reply")
	}
	reply := owned(p, n)
	current.resume <- reply
	return pack(<-current.pending)
}
