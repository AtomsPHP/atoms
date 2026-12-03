package main

import (
	"encoding/json"
	"fmt"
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
		"guest.go": fmt.Sprintf(`package %s

import (
	"%s/contract"
	"github.com/AtomsPHP/atoms/go/sdk"
)

type %s struct {
	*sdk.Context
}

var _ contract.%s = (*%s)(nil)

func New(ctx *sdk.Context) *%s { return &%s{ctx} }

func (c *%s) Increment(by int64) (int64, error) {
	var rows []struct{ Value int64 }
	err := c.Transaction(func() error {
		if _, err := c.Execute("UPDATE counter SET value = value + ?", by); err != nil {
			return err
		}
		return c.Query(&rows, "SELECT value FROM counter")
	})
	if err != nil {
		return 0, err
	}
	return rows[0].Value, nil
}
`, pkg, p.module+"/"+filepath.ToSlash(dir), name, name, name, name, name, name),
	}
	for path, value := range files {
		if err := writeAtomic(filepath.Join(tmp, path), []byte(value)); err != nil {
			return err
		}
	}
	return os.Rename(tmp, dir)
}
