package generate

import (
	"fmt"
	"strings"
	"testing"
)

func TestMethodNamesAndContractImport(t *testing.T) {
	descriptor := func(method string) []byte {
		return fmt.Appendf(nil, `{"guest_profile":"tinygo-reactor-v1","type":"Counter","methods":{%q:{"args":[],"result":"int"}}}`, method)
	}
	for _, name := range []string{"_", "_private", "一", "not-a-method"} {
		if _, err := Main("app/counter", descriptor(name)); err == nil {
			t.Errorf("accepted a method with no exported Go identifier: %q", name)
		}
	}
	if _, err := Main("app/counter", descriptor("get"), ""); err == nil {
		t.Error("accepted empty contract import")
	}
	src, err := Main("app/counter", descriptor("écho"), "app/counter/contract")
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"r.Écho", "var _ contract.Counter = (*guest.Counter)(nil)"} {
		if !strings.Contains(string(src), want) {
			t.Errorf("missing %q in %s", want, src)
		}
	}
}
