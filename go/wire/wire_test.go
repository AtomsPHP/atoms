package wire

import (
	"encoding/json"
	"math"
	"reflect"
	"strconv"
	"testing"
)

func TestIntegerBoundaries(t *testing.T) {
	input := []int64{math.MinInt64, -safeMax - 1, -safeMax, 0, safeMax, safeMax + 1, math.MaxInt64}
	b, err := Marshal(input)
	if err != nil {
		t.Fatal(err)
	}
	const want = `[{"$atoms_int64":"-9223372036854775808"},{"$atoms_int64":"-9007199254740992"},-9007199254740991,0,9007199254740991,{"$atoms_int64":"9007199254740992"},{"$atoms_int64":"9223372036854775807"}]`
	var got []int64
	if string(b) != want || Unmarshal(b, &got) != nil || !reflect.DeepEqual(input, got) {
		t.Fatal(string(b), got)
	}
}
func TestMalformedValues(t *testing.T) {
	for _, input := range []string{`{"$atoms_int64":"-0"}`, `{"$atoms_int64":"1","$atoms_int64":"2"}`, `{"$atoms_int64":"2","x":1}`, `{"$atoms_int64":"9223372036854775808"}`, `[1e999]`, `[] []`} {
		var result any
		if Unmarshal([]byte(input), &result) == nil {
			t.Fatalf("accepted %s", input)
		}
	}
	for _, input := range []any{map[string]string{"$atoms_int64": "2"}, math.NaN(), uint64(math.MaxUint64)} {
		if _, err := Marshal(input); err == nil {
			t.Fatalf("accepted %#v", input)
		}
	}
	var object map[string]any
	if err := Unmarshal([]byte(`{"n":{"$atoms_int64":"9223372036854775807"}}`), &object); err != nil || object["n"] != json.Number("9223372036854775807") {
		t.Fatal(object, err)
	}
}

func TestIntegralRealUsesPlainNumber(t *testing.T) {
	type Metrics struct {
		Values map[string][]any `json:"values"`
	}
	for _, x := range []float64{1 << 53, -1 << 53, 1 << 63, 1e20, -1e20} {
		in := struct{ Metrics }{Metrics{map[string][]any{"a": {&x, int64(1 << 53)}}}}
		b, err := Marshal(in)
		number, _ := json.Marshal(x)
		want := `{"values":{"a":[` + string(number) + `,{"$atoms_int64":"9007199254740992"}]}}`
		if err != nil || string(b) != want {
			t.Fatalf("%g: %s, %v", x, b, err)
		}
		var got float64
		if err := Unmarshal(number, &got); err != nil || got != x {
			t.Fatalf("%g: %v, %v", x, got, err)
		}
	}
	var integer int64
	if err := Unmarshal([]byte("100000000000000000000"), &integer); err == nil {
		t.Fatal("decoded an out-of-range REAL into int64")
	}
}

type countedMapKey struct {
	ordinal int
	calls   *int
}

func (k countedMapKey) MarshalText() ([]byte, error) {
	(*k.calls)++
	return []byte(strconv.Itoa(k.ordinal)), nil
}

func TestWideFloatMapCallsTextMarshalerOncePerKey(t *testing.T) {
	calls := 0
	in := map[countedMapKey]float64{{1, &calls}: 1e20, {2, &calls}: 1 << 53}
	got, err := Marshal(in)
	if err != nil || string(got) != `{"1":100000000000000000000,"2":9007199254740992}` || calls != len(in) {
		t.Fatalf("encoded %s; key calls %d; error %v", got, calls, err)
	}
}
