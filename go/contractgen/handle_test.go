package contractgen

import (
	"strings"
	"testing"
)

const iface = `package contract
type Board struct { Pits []int64 }
type Counter interface {
    Increment(by int64)(int64,error)
    Snapshot()(Board,error)
    Reset()error
}`
const desc = `{"type":"Counter","methods":{"increment":{"args":["int"],"result":"int"},"snapshot":{"args":[],"result":"map"},"reset":{"args":[],"result":"null"}}}`

func TestHandleAndGuestShareMethodSignatures(t *testing.T) {
	if err := Check([]byte(iface), "Counter", []byte(desc)); err != nil {
		t.Fatal(err)
	}
	for _, pair := range [][2]string{{`"increment"`, `"other"`}, {`["int"]`, `[]`}, {`"result":"map"`, `"result":"int"`}, {`"null"`, `"bool"`}} {
		if Check([]byte(iface), "Counter", []byte(strings.Replace(desc, pair[0], pair[1], 1))) == nil {
			t.Fatal(pair)
		}
	}
	b, err := Handle([]byte(iface), "example.org/app/counter/contract", "Counter", "handle")
	if err != nil {
		t.Fatal(err)
	}
	for _, fragment := range []string{"func NewCounter(", "Increment(arg0 int64) (int64, error)", "atomsclient.Invoke[atomscontract.Board]", "func (h handle) Reset() error"} {
		if !strings.Contains(string(b), fragment) {
			t.Fatal(string(b), fragment)
		}
	}
}
