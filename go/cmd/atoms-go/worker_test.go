package main

import (
	"context"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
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
	w := worker{dir: dir, config: "generated.json", account: setting{value: "account"}, token: setting{value: "env-file-value"}}
	if err := w.run(ctx, []string{"rollback", "v1", "--yes"}, nil); err != nil {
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

func TestCallbackPrecedence(t *testing.T) {
	t.Setenv("ATOMS_CALLBACK_URL", "   ")
	t.Setenv("CI_CALLBACK", "")
	w := newWorker("", "production", environment{}, map[string]string{"ATOMS_CALLBACK_URL": "  https://file.test  "})
	for _, tc := range []struct{ flag, file, want, source string }{
		{" https://flag.test ", "${MISSING}", "https://flag.test", "--callback-url"},
		{"   ", "${bad reference}", "https://file.test", ".env.atoms.production: ATOMS_CALLBACK_URL"},
	} {
		got, err := w.callback(tc.flag, tc.file, "deploy")
		if err != nil || got != (setting{tc.want, tc.source}) {
			t.Fatalf("got %#v, %v", got, err)
		}
	}
	delete(w.vars, "ATOMS_CALLBACK_URL")
	if _, err := w.callback("", "${CI_CALLBACK}", "deploy"); err == nil || !strings.Contains(err.Error(), "ATOMS-E070") {
		t.Fatalf("deploy missing callback: %v", err)
	}
	if got, err := w.callback("", "${CI_CALLBACK}", "dev"); err != nil || got.value != "" {
		t.Fatalf("dev missing callback: %v, %v", got, err)
	}
	if _, err := w.callback("", "https://${CI_CALLBACK}", "dev"); err == nil {
		t.Fatal("accepted incomplete interpolation")
	}
	w.vars["CI_CALLBACK"] = " https://resource.test/cb "
	if got, err := w.callback("", " ${CI_CALLBACK} ", "deploy"); err != nil || got.value != "https://resource.test/cb" {
		t.Fatalf("callback interpolation: %v, %v", got, err)
	}
}

func TestOperationalCommandsIgnoreBuildState(t *testing.T) {
	app := t.TempDir()
	t.Chdir(app)
	t.Setenv("CI", "")
	t.Setenv("CLOUDFLARE_ACCOUNT_ID", " ")
	t.Setenv("CLOUDFLARE_API_TOKEN", "\t")
	write := func(name, data string, mode os.FileMode) {
		t.Helper()
		if err := os.MkdirAll(filepath.Dir(name), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(name, []byte(data), mode); err != nil {
			t.Fatal(err)
		}
	}
	write("go.mod", "module app\n", 0600)
	write("atoms.json", `{"paths":{"atoms":"atoms"},"environments":{"production":{"worker_name":" room-production ","callback_url":"${MISSING}"}}}`, 0600)
	write(".env.atoms.production", "CLOUDFLARE_ACCOUNT_ID=' test-account '\nCLOUDFLARE_API_TOKEN=' file-token '\n", 0600)
	const dir = "custom"
	write(dir+"/package.json", `{"devDependencies":{"wrangler":"1.2.3"}}`, 0600)
	write(dir+"/package-lock.json", `{"packages":{"node_modules/wrangler":{"version":"1.2.3"}}}`, 0600)
	write(dir+"/node_modules/wrangler/package.json", `{"version":"1.2.3"}`, 0600)
	write(dir+"/node_modules/.bin/wrangler", `#!/bin/sh
set -eu
test "$CI" = true
test "$CLOUDFLARE_ACCOUNT_ID" = test-account
test "$CLOUDFLARE_API_TOKEN" = file-token
printf '%s\n' "$@" > args
cat > input
`, 0700)
	err := withLock(dir, func() error {
		for _, tc := range []struct {
			command   string
			pos, want []string
		}{
			{"status", nil, []string{"versions", "list", "--json"}},
			{"rollback", []string{"saved-id"}, []string{"rollback", "saved-id", "--yes"}},
			{"secrets", []string{"list"}, []string{"secret", "list", "--format", "json"}},
			{"secrets", []string{"delete", "ATOMS_SHARED_SECRET_PREVIOUS"}, []string{"secret", "delete", "ATOMS_SHARED_SECRET_PREVIOUS"}},
		} {
			args := append([]string{tc.command, "--env", " production ", "--worker-dir", dir}, tc.pos...)
			if err := run(context.Background(), args); err != nil {
				return err
			}
			raw, err := os.ReadFile(filepath.Join(dir, "args"))
			if err != nil {
				return err
			}
			want := append(tc.want, "--name", "room-production")
			if !slices.Equal(strings.Fields(string(raw)), want) {
				t.Fatalf("%s: %q", tc.command, raw)
			}
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	const root = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="
	originalStdin := os.Stdin
	t.Cleanup(func() { os.Stdin = originalStdin })
	write("pipe-input", root+"\n", 0600)
	keyFile, err := os.Open("pipe-input")
	if err != nil {
		t.Fatal(err)
	}
	defer keyFile.Close()
	os.Stdin = keyFile
	if err := run(context.Background(), []string{"secrets", "--env", "production", "--worker-dir", dir, "put", "ATOMS_SHARED_SECRET"}); err != nil {
		t.Fatal(err)
	}
	sent, err := os.ReadFile(dir + "/input")
	if err != nil || string(sent) != root {
		t.Fatal("shared secret was not sent canonically on stdin", err)
	}
	recorded, _ := os.ReadFile(dir + "/args")
	if strings.Contains(string(recorded), root) {
		t.Fatal("shared secret appeared on argv")
	}
	if err := run(context.Background(), []string{"dev", "--env", "production", "--worker-dir", dir}); err == nil || !strings.Contains(err.Error(), "ATOMS-E076") {
		t.Fatalf("missing stamp diagnostic: %v", err)
	}
	write(dir+"/atoms-runtime.json", `{"Package":"@atomsphp/runtime-cloudflare","Version":"0.0.1"}`, 0600)
	if err := run(context.Background(), []string{"deploy", "--env", "production", "--worker-dir", dir}); err == nil || !strings.Contains(err.Error(), "ATOMS-E108") || !strings.Contains(err.Error(), "@atomsphp/runtime-cloudflare@"+version) || !strings.Contains(err.Error(), "/custom'") {
		t.Fatalf("runtime mismatch: %v", err)
	}
	write(dir+"/node_modules/wrangler/package.json", `{"version":"9.9.9"}`, 0600)
	if err := run(context.Background(), []string{"status", "--env", "production", "--worker-dir", dir}); err == nil || !strings.Contains(err.Error(), "ATOMS-E076") {
		t.Fatalf("wrong Wrangler pin: %v", err)
	}
}

func TestInitProtectsLocalFiles(t *testing.T) {
	t.Chdir(t.TempDir())
	os.WriteFile("go.mod", []byte("module app\n"), 0600)
	os.WriteFile(".gitignore", []byte("previous-rule"), 0644)
	if err := initProject(); err != nil {
		t.Fatal(err)
	}
	if err := ignoreLocalFiles(); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(".gitignore")
	if err != nil {
		t.Fatal(err)
	}
	if string(data) != "previous-rule\n/.atoms/\n/.env.atoms.*\n" {
		t.Errorf("unexpected rules %q", data)
	}
	for _, key := range []string{"route", "routes"} {
		cfg := `{"paths":{"atoms":"atoms"},"environments":{"stage":{"` + key + `":null}}}`
		if err := os.WriteFile("atoms.json", []byte(cfg), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err := loadProject(); err == nil || !strings.Contains(err.Error(), "ATOMS-E070") {
			t.Fatalf("%s accepted: %v", key, err)
		}
	}
}

func TestLocalFilesAndRotationRoots(t *testing.T) {
	const root = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="
	for _, value := range []string{"abc", "", root[:20] + "\n" + root[20:]} {
		if _, err := readSharedSecret(strings.NewReader(value)); err == nil || !strings.Contains(err.Error(), "ATOMS-E105") {
			t.Fatalf("shared secret validation: %v", err)
		}
	}
	if got, err := readSharedSecret(strings.NewReader(root + "\n")); err != nil || got != root {
		t.Fatal("canonical secret stdin", err)
	}
	dir := t.TempDir()
	t.Setenv("ATOMS_SHARED_SECRET", "")
	file := filepath.Join(dir, ".dev.vars")
	if err := syscall.Mkfifo(file, 0600); err != nil {
		t.Fatal(err)
	}
	if _, _, err := localSecret(dir); err == nil {
		t.Fatal("accepted FIFO")
	}
	if err := os.Remove(file); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(dir, "other"), file); err != nil {
		t.Fatal(err)
	}
	if _, _, err := localSecret(dir); err == nil {
		t.Fatal("accepted dangling symlink")
	}
	if err := os.Remove(file); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(file, []byte("ATOMS_SHARED_SECRET="+root+"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	var got strings.Builder
	if err := printToken(dir, &got); err != nil {
		t.Fatal(err)
	}
	const bearer = "Dx6RY9LS43pOQhM4PMdaUWx3lk9mfyiiJZFfJtvl9E0="
	if got.String() != bearer+"\n" {
		t.Fatal("token did not return the protocol bearer")
	}
}
