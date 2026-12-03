// Package wire encodes typed values at the Atoms invocation and SQL boundaries.
package wire

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strconv"
	"strings"
)

const tag = "$atoms_int64"
const safeMax int64 = 1<<53 - 1

func Marshal(value any) ([]byte, error) {
	data, err := json.Marshal(value)
	if err != nil {
		return nil, err
	}
	return transform(data, true, value)
}

func Unmarshal(data []byte, destination any) error {
	plain, err := transform(data, false, nil)
	if err != nil {
		return err
	}
	decoder := json.NewDecoder(bytes.NewReader(plain))
	decoder.UseNumber()
	return decoder.Decode(destination)
}

func transform(data []byte, outgoing bool, source any) ([]byte, error) {
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.UseNumber()
	value, err := read(decoder, outgoing, source, nil)
	if err != nil {
		return nil, err
	}
	if _, err = decoder.Token(); err != io.EOF {
		return nil, errors.New("trailing JSON data")
	}
	return json.Marshal(value)
}

func read(d *json.Decoder, outgoing bool, source any, path []any) (any, error) {
	t, err := d.Token()
	if err != nil {
		return nil, err
	}
	switch v := t.(type) {
	case json.Number:
		if strings.ContainsAny(v.String(), ".eE") {
			if _, err := v.Float64(); err != nil {
				return nil, err
			}
			return v, nil
		}
		n, err := v.Int64()
		if err == nil && n >= -safeMax && n <= safeMax {
			return n, nil
		}
		if !outgoing || isFloatAt(source, path) {
			if _, err := v.Float64(); err != nil {
				return nil, err
			}
			return v, nil
		}
		if err != nil {
			return nil, fmt.Errorf("integer outside signed 64-bit range: %w", err)
		}
		return map[string]string{tag: strconv.FormatInt(n, 10)}, nil
	case json.Delim:
		if v == '[' {
			items := []any{}
			for d.More() {
				item, err := read(d, outgoing, source, append(path, len(items)))
				if err != nil {
					return nil, err
				}
				items = append(items, item)
			}
			_, err = d.Token()
			return items, err
		}
		if v != '{' {
			return nil, errors.New("unexpected JSON delimiter")
		}
		object := make(map[string]any)
		for d.More() {
			key, err := d.Token()
			if err != nil {
				return nil, err
			}
			name := key.(string)
			if _, exists := object[name]; exists {
				return nil, errors.New("duplicate JSON field")
			}
			object[name], err = read(d, outgoing, source, append(path, name))
			if err != nil {
				return nil, err
			}
		}
		if _, err = d.Token(); err != nil {
			return nil, err
		}
		if raw, ok := object[tag]; ok {
			s, valid := raw.(string)
			n, err := strconv.ParseInt(s, 10, 64)
			if outgoing || len(object) != 1 || !valid || err != nil || strconv.FormatInt(n, 10) != s {
				return nil, errors.New("invalid or reserved $atoms_int64 tag")
			}
			return n, nil
		}
		return object, nil
	default:
		return t, nil
	}
}
