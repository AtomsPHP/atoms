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
	for _, fragment := range []string{"func NewCounter(", "Increment(arg0 int64) (int64, error)", "atomsclient.Invoke[atomscontract.Board]", "func (h atomsHandleCounter) Reset() error"} {
		if !strings.Contains(string(b), fragment) {
			t.Fatal(string(b), fragment)
		}
	}
}

func TestRejectUnsupportedSignatures(t *testing.T) {
	for _, typ := range []string{"[]func()", "[]chan int", "map[string]func()", "complex128", "uintptr", "error", "struct{}", "interface{}"} {
		source := []byte("package contract; type Sample interface { Take(x " + typ + ") error }")
		if _, err := Handle(source, "example/contract", "Sample", "handle"); err == nil {
			t.Errorf("generated %s", typ)
		}
		if err := Check(source, "Sample", []byte(`{"type":"Sample","methods":{"take":{"args":["json"],"result":"null"}}}`)); err == nil {
			t.Errorf("checked %s", typ)
		}
	}
	generic := []byte("package contract; type Sample[T any] interface { Take() error }")
	if _, err := Handle(generic, "example/contract", "Sample", "handle"); err == nil {
		t.Fatal("accepted generic interface")
	}
}

func TestDeclaredPackageNames(t *testing.T) {
	source := []byte(`package contract
import "example.org/api/v2"
import "example.org/go-tools"
type Store interface { Store(api.Input) (tools.Output,error) }`)
	out, err := HandleWithImports(source, "example/contract", "Store", "handle", func(p string) (string, error) {
		if p == "example.org/api/v2" {
			return "api", nil
		}
		return "tools", nil
	})
	if err != nil || !strings.Contains(string(out), "Store(arg0 atomsdep0.Input) (atomsdep1.Output, error)") {
		t.Fatal(string(out), err)
	}
}

func TestPrivateArgumentCannotAppearInGeneratedHandle(t *testing.T) {
	for _, name := range []string{"internalScore", "int"} {
		source := []byte("package contract; type " + name + " int64; type Score interface { Add(" + name + ") error }")
		descriptor := []byte(`{"type":"Score","methods":{"add":{"args":["int"],"result":"null"}}}`)
		if Check(source, "Score", descriptor) == nil {
			t.Fatalf("accepted private argument %s", name)
		}
		if _, err := Handle(source, "example/contract", "Score", "handle"); err == nil {
			t.Fatalf("generated inaccessible argument %s", name)
		}
	}
}
