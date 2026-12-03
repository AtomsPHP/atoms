// Package catalog formats the shared Atoms error catalog.
package catalog

import (
	_ "embed"
	"encoding/json"
	"strings"
)

//go:generate cp ../../../packages/core/resources/errors.json errors.json
//go:embed errors.json
var source []byte

var entries = load()

type entry struct{ Code, Message, Fix string }

func load() map[string]entry {
	var doc struct{ Errors []entry }
	if err := json.Unmarshal(source, &doc); err != nil {
		panic(err)
	}
	entries := make(map[string]entry, len(doc.Errors))
	for _, e := range doc.Errors {
		entries[e.Code] = e
	}
	return entries
}

func Message(code string, values ...string) string {
	e := entries[code]
	replacements := make([]string, 0, len(values))
	for i := 0; i+1 < len(values); i += 2 {
		replacements = append(replacements, "{"+values[i]+"}", values[i+1])
	}
	return code + ": " + strings.NewReplacer(replacements...).Replace(e.Message) + " Fix: " + e.Fix
}
