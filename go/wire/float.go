package wire

import (
	"encoding"
	"encoding/json"
	"reflect"
	"strconv"
	"strings"
	"unicode"
)

// JSON omits the decimal point of integral floats. Only inspect the source
// when a plain integer token is wide enough to require a wire-type decision.
func isFloatAt(value any, path []any) bool {
	v := reflect.ValueOf(value)
	for _, part := range path {
		v = original(v)
		if !v.IsValid() {
			return false
		}
		switch p := part.(type) {
		case int:
			if (v.Kind() != reflect.Array && v.Kind() != reflect.Slice) || p >= v.Len() {
				return false
			}
			v = v.Index(p)
		case string:
			switch v.Kind() {
			case reflect.Struct:
				v = jsonField(v, p)
			case reflect.Map:
				v = mapEntry(v, p)
			default:
				return false
			}
		}
	}
	v = original(v)
	return v.Kind() == reflect.Float32 || v.Kind() == reflect.Float64
}

var jsonMarshaler = reflect.TypeOf((*json.Marshaler)(nil)).Elem()

func original(v reflect.Value) reflect.Value {
	for v.IsValid() {
		// Custom marshalers determine their own JSON representation.
		if v.Type().Implements(jsonMarshaler) || (v.CanAddr() && v.Addr().Type().Implements(jsonMarshaler)) {
			return reflect.Value{}
		}
		if v.Kind() != reflect.Pointer && v.Kind() != reflect.Interface {
			break
		}
		v = v.Elem()
	}
	return v
}

func mapEntry(v reflect.Value, name string) reflect.Value {
	elem := v.Type().Elem()
	switch elem.Kind() {
	case reflect.Float32, reflect.Float64,
		reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64,
		reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		// Numeric map elements have a single type. Re-reading the key to
		// discover that type would unnecessarily call a custom MarshalText again.
		return reflect.Zero(elem)
	}
	t := v.Type().Key()
	if t.Kind() == reflect.String {
		return v.MapIndex(reflect.ValueOf(name).Convert(t))
	}
	// JSON uses MarshalText for custom keys and decimal text for integer keys.
	iter := v.MapRange()
	for iter.Next() {
		key := iter.Key()
		var text string
		if m, ok := key.Interface().(encoding.TextMarshaler); ok {
			b, err := m.MarshalText()
			if err != nil {
				continue
			}
			text = string(b)
		} else if key.Kind() >= reflect.Int && key.Kind() <= reflect.Int64 {
			text = strconv.FormatInt(key.Int(), 10)
		} else if key.Kind() >= reflect.Uint && key.Kind() <= reflect.Uintptr {
			text = strconv.FormatUint(key.Uint(), 10)
		}
		if text == name {
			return iter.Value()
		}
	}
	return reflect.Value{}
}

// encoding/json picks the least deeply embedded field, preferring an explicit
// JSON name at equal depth. A key present in its output already has a winner.
func jsonField(v reflect.Value, name string) reflect.Value {
	type field struct {
		index  []int
		tagged bool
	}
	var winner *field
	var walk func(reflect.Type, []int)
	seen := make(map[reflect.Type]bool)
	walk = func(t reflect.Type, prefix []int) {
		if seen[t] || (winner != nil && len(prefix) >= len(winner.index)) {
			return
		}
		seen[t] = true
		defer delete(seen, t)
		for i := 0; i < t.NumField(); i++ {
			f := t.Field(i)
			tag := f.Tag.Get("json")
			if tag == "-" {
				continue
			}
			tag, _, _ = strings.Cut(tag, ",")
			if strings.ContainsFunc(tag, func(r rune) bool {
				return !unicode.IsLetter(r) && !unicode.IsDigit(r) && !strings.ContainsRune("!#$%&()*+-./:;<=>?@[]^_{|}~ ", r)
			}) {
				tag = ""
			}
			ft := f.Type
			if ft.Kind() == reflect.Pointer {
				ft = ft.Elem()
			}
			index := append(prefix, i)
			if f.Anonymous && tag == "" && ft.Kind() == reflect.Struct {
				walk(ft, index)
				continue
			}
			if !f.IsExported() || (tag != name && !(tag == "" && f.Name == name)) {
				continue
			}
			if winner == nil || len(index) < len(winner.index) || (len(index) == len(winner.index) && tag != "" && !winner.tagged) {
				winner = &field{append([]int(nil), index...), tag != ""}
			}
		}
	}
	walk(v.Type(), nil)
	if winner == nil {
		return reflect.Value{}
	}
	for _, i := range winner.index {
		if v.Kind() == reflect.Pointer {
			v = v.Elem()
			if !v.IsValid() {
				return v
			}
		}
		v = v.Field(i)
	}
	return v
}
