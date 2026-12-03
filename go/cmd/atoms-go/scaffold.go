package main

import (
	"encoding/json"
	"fmt"
	"go/format"
	"go/token"
	"os"
	"path/filepath"
	"strings"
)

func (p *project) scaffold(name string) error {
	if !token.IsIdentifier(name) || !token.IsExported(name) {
		return fmt.Errorf("%q is not an exported Go type name", name)
	}
	pkg := strings.ToLower(name)
	if !token.IsIdentifier(pkg) {
		return fmt.Errorf("%q cannot be used as a package name", pkg)
	}
	dir := filepath.Join(p.Paths.Atoms, pkg)
	if _, err := os.Lstat(dir); err == nil {
		return fmt.Errorf("%s already exists", dir)
	} else if !os.IsNotExist(err) {
		return err
	}
	if err := os.MkdirAll(p.Paths.Atoms, 0755); err != nil {
		return err
	}
	tmp, err := os.MkdirTemp(p.Paths.Atoms, ".scaffold-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(tmp)
	desc := map[string]any{
		"type": name, "rust_abi": 1, "guest_profile": profile, "capabilities": []string{"sql"},
		"methods":    map[string]any{"increment": map[string]any{"args": []string{"int"}, "result": "int"}},
		"migrations": []string{"migrations/001_counter.sql"}, "websocket": false,
	}
	data, err := json.MarshalIndent(desc, "", "  ")
	if err != nil {
		return err
	}
	files := map[string]string{
		"atom.json":                  string(data) + "\n",
		"contract/contract.go":       fmt.Sprintf("package contract\n\ntype %s interface {\n\tIncrement(by int64) (int64, error)\n}\n", name),
		"migrations/001_counter.sql": "CREATE TABLE counter (value INTEGER NOT NULL);\nINSERT INTO counter (value) VALUES (0);\n",
		"guest_test.go": fmt.Sprintf(`package %s

import (
    "database/sql"
    _ "embed"
    "math"
    "testing"

    "github.com/AtomsPHP/atoms/go/sdk"
    "github.com/AtomsPHP/atoms/go/sdk/harness"
    _ "github.com/mattn/go-sqlite3"
)

//go:embed migrations/001_counter.sql
var initialMigration string

func TestCounterPersistsAcrossCalls(t *testing.T) {
    db, err := sql.Open("sqlite3", ":memory:")
    if err != nil { t.Fatal(err) }
    defer db.Close()
    host, err := harness.Open(db, sdk.Identity{Type: %q, ID: "test"}, []string{initialMigration}, nil)
    if err != nil { t.Fatal(err) }
    defer host.Close()
    guest := New(host.Context)
    for _, step := range []struct{ by, want int64 }{{2, 2}, {2, 4}, {math.MaxInt64 - 4, math.MaxInt64}} {
        got, err := guest.Increment(step.by)
        if err != nil || got != step.want { t.Fatalf("increment returned %%d, %%v; want %%d", got, err, step.want) }
    }
    if _, err := guest.Increment(1); err == nil { t.Fatal("increment overflow must roll back") }
    if got, err := guest.Increment(0); err != nil || got != math.MaxInt64 {
        t.Fatalf("value after overflow: %%d, %%v", got, err)
    }
}
`, pkg, name),
		"guest.go": fmt.Sprintf(`package %s

import (
	"strconv"

	"%s/contract"
	"github.com/AtomsPHP/atoms/go/sdk"
)

type %s struct {
	*sdk.Context
}

var _ contract.%s = (*%s)(nil)

func New(ctx *sdk.Context) *%s { return &%s{ctx} }

func (c *%s) Increment(by int64) (int64, error) {
	var value int64
	err := c.Transaction(func() error {
		if _, err := c.Execute("UPDATE counter SET value = value + ?", by); err != nil {
			return err
		}
        var rows []struct{ Value string }
        if err := c.Query(&rows, "SELECT CAST(value AS TEXT) AS value FROM counter"); err != nil {
            return err
        }
        parsed, err := strconv.ParseInt(rows[0].Value, 10, 64)
        value = parsed
        return err
	})
	if err != nil {
		return 0, err
	}
	return value, nil
}
`, pkg, p.module+"/"+filepath.ToSlash(dir), name, name, name, name, name, name),
	}
	for path, value := range files {
		data := []byte(value)
		if filepath.Ext(path) == ".go" {
			var err error
			data, err = format.Source(data)
			if err != nil {
				return err
			}
		}
		if err := writeAtomic(filepath.Join(tmp, path), data); err != nil {
			return err
		}
	}
	return os.Rename(tmp, dir)
}
