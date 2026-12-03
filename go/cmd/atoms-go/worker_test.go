package main

import (
	"context"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func TestHelperCredentialsAndWranglerInvocation(t *testing.T) {
	for _, key := range []string{"ATOMS_SHARED_SECRET", "ATOMS_BEARER_TOKEN", "CLOUDFLARE_API_TOKEN", "CF_API_KEY"} {
		t.Setenv(key, "test-sentinel")
	}
	ctx := context.Background()
	for _, entry := range plainCommand(ctx, "unused").Env {
		if strings.Contains(entry, "test-sentinel") {
			t.Fatal("credential leaked to build helper")
		}
	}
	dir := t.TempDir()
	bin := filepath.Join(dir, "node_modules", ".bin")
	if err := os.MkdirAll(bin, 0700); err != nil {
		t.Fatal(err)
	}
	script := "#!/bin/sh\nset -eu\n[ \"$CLOUDFLARE_API_TOKEN\" = env-file-value ]\n[ \"$CLOUDFLARE_ACCOUNT_ID\" = account ]\n[ -z \"${ATOMS_SHARED_SECRET:-}\" ]\n[ -z \"${ATOMS_BEARER_TOKEN:-}\" ]\nprintf '%s\\n' \"$@\" > args\n"
	if err := os.WriteFile(filepath.Join(bin, "wrangler"), []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	w := worker{dir: dir, config: "generated.json", account: "account", token: "env-file-value"}
	if err := w.run(ctx, []string{"rollback", "v1", "--yes"}); err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(filepath.Join(dir, "args"))
	if err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(strings.Fields(string(raw)), []string{"rollback", "v1", "--yes", "--config", "generated.json"}) {
		t.Fatalf("unexpected Wrangler arguments %q", raw)
	}
}

func TestLocalKeyReuse(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("ATOMS_SHARED_SECRET", "")
	if err := prepareLocal(context.Background(), dir); err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(dir, ".dev.vars")
	before, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	if err := prepareLocal(context.Background(), dir); err != nil {
		t.Fatal(err)
	}
	after, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(file)
	if err != nil {
		t.Fatal(err)
	}
	if string(before) != string(after) || len(after) == 0 || info.Mode().Perm() != 0600 {
		t.Fatal("local signing key changed or has incorrect permissions")
	}
}

func TestTargetDotenv(t *testing.T) {
	path := filepath.Join(t.TempDir(), ".env.atoms.test")
	raw := "export A = 'quoted literal # text'\nURL=https://example.test/#fragment # comment\nB=\"a\\nb\"\n"
	if err := os.WriteFile(path, []byte(raw), 0600); err != nil {
		t.Fatal(err)
	}
	vals, err := readEnvironment(path)
	if err != nil || vals["A"] != "quoted literal # text" || vals["URL"] != "https://example.test/#fragment" || vals["B"] != "a\nb" {
		t.Fatalf("bad dotenv parsing: %#v %v", vals, err)
	}
	if err := os.WriteFile(path, []byte("A='sensitive content\n"), 0600); err != nil {
		t.Fatal(err)
	}
	_, err = readEnvironment(path)
	if err == nil || !strings.Contains(err.Error(), "ATOMS-E109") || strings.Contains(err.Error(), "sensitive content") {
		t.Fatalf("wrong dotenv error: %v", err)
	}
}
