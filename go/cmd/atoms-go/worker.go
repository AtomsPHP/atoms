package main

import (
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"time"
)

//go:embed worker-config.cjs
var configScript string

type worker struct {
	dir     string
	config  string
	account string
	token   string
}

func withLock(dir string, fn func() error) error {
	if info, err := os.Stat(dir); err != nil || !info.IsDir() {
		return diagnostic("ATOMS-E076", "environment", dir, "reason", "install the runtime in the Worker directory")
	}
	sub := filepath.Join(dir, ".wrangler", "deploy")
	if err := os.MkdirAll(sub, 0755); err != nil {
		return err
	}
	lock, err := os.OpenFile(filepath.Join(sub, "atoms.lock"), os.O_CREATE|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	defer lock.Close()
	// Shared with the PHP CLI. The kernel releases it after a crash or signal.
	if err := syscall.Flock(int(lock.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		return diagnostic("ATOMS-E076", "environment", dir, "reason", "another command is using this Worker")
	}
	return fn()
}

func configuredWorker(ctx context.Context, dir, env string, settings environment, callback string) (worker, func(), error) {
	var stamp struct{ Package, Version string }
	err := decodeFile(filepath.Join(dir, "atoms-runtime.json"), &stamp)
	if err != nil || stamp.Package != "@atomsphp/runtime-cloudflare" || stamp.Version != version {
		return worker{}, nil, diagnostic("ATOMS-E108", "dir", dir, "package", "@atomsphp/runtime-cloudflare", "found", stamp.Version,
			"expected", version, "command", "atoms-runtime-cloudflare upgrade atoms-worker")
	}
	configVars, err := readEnvironment(".env.atoms." + env)
	if err != nil {
		return worker{}, nil, err
	}
	lookup := func(key string) string {
		if v := os.Getenv(key); v != "" {
			return v
		}
		return configVars[key]
	}
	if callback == "" {
		callback = lookup("ATOMS_CALLBACK_URL")
	}
	if callback == "" {
		callback = settings.CallbackURL
		if strings.Contains(callback, "${") {
			key, ok := strings.CutPrefix(callback, "${")
			key, closed := strings.CutSuffix(key, "}")
			if !ok || !closed || !bindingName.MatchString(key) {
				return worker{}, nil, errors.New("invalid callback_url placeholder")
			}
			callback = lookup(key)
			if callback == "" {
				return worker{}, nil, fmt.Errorf("callback_url requires %s", key)
			}
		}
	}
	settings.CallbackURL = callback
	input, err := json.Marshal(settings)
	if err != nil {
		return worker{}, nil, err
	}
	cmd := plainCommand(ctx, "node", "-e", configScript)
	cmd.Dir = dir
	cmd.Stdin = strings.NewReader(string(input))
	cfg, err := cmd.Output()
	if err != nil {
		return worker{}, nil, diagnostic("ATOMS-E076", "environment", env, "reason", "cannot derive Worker config from the installed Wrangler and worker files")
	}
	if !json.Valid(cfg) {
		return worker{}, nil, errors.New("invalid config from Wrangler")
	}
	file, err := os.CreateTemp(dir, ".wrangler.atoms-*.json")
	if err != nil {
		return worker{}, nil, err
	}
	cleanup := func() { os.Remove(file.Name()) }
	_, err = file.Write(cfg)
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		cleanup()
		return worker{}, nil, err
	}
	account := lookup("CLOUDFLARE_ACCOUNT_ID")
	if account == "" {
		account = settings.Account
	}
	return worker{dir, file.Name(), account, lookup("CLOUDFLARE_API_TOKEN")}, cleanup, nil
}

func (w worker) run(ctx context.Context, args []string) error {
	args = append(args, "--config", w.config)
	cmd := plainCommand(ctx, filepath.Join(w.dir, "node_modules", ".bin", "wrangler"), args...)
	cmd.Dir = w.dir
	cmd.Stdin, cmd.Stdout = os.Stdin, os.Stdout
	// The pinned Wrangler launcher forwards SIGTERM to its Node process, which
	// shuts down workerd. Killing the launcher leaves the child holding the port.
	cmd.Cancel = func() error { return cmd.Process.Signal(syscall.SIGTERM) }
	cmd.WaitDelay = 5 * time.Second
	// Preserve Wrangler-supported Cloudflare authentication supplied by the
	// caller. Resolved .env.atoms values are passed only to this process.
	for _, entry := range os.Environ() {
		key, _, _ := strings.Cut(entry, "=")
		if strings.HasPrefix(key, "CLOUDFLARE_") || strings.HasPrefix(key, "CF_") {
			cmd.Env = append(cmd.Env, entry)
		}
	}
	if w.account != "" {
		cmd.Env = append(cmd.Env, "CLOUDFLARE_ACCOUNT_ID="+w.account)
	}
	if w.token != "" {
		cmd.Env = append(cmd.Env, "CLOUDFLARE_API_TOKEN="+w.token)
	}
	if os.Getenv("WRANGLER_SEND_METRICS") == "" {
		cmd.Env = append(cmd.Env, "WRANGLER_SEND_METRICS=false")
	}
	if err := cmd.Run(); err != nil {
		return diagnostic("ATOMS-E074", "command", args[0], "status", err.Error())
	}
	return nil
}

func readEnvironment(path string) (map[string]string, error) {
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, diagnostic("ATOMS-E109", "file", path, "reason", "could not read file")
	}
	vars := make(map[string]string)
	for i, line := range strings.Split(string(raw), "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		key, v, found := strings.Cut(strings.TrimPrefix(line, "export "), "=")
		key = strings.TrimSpace(key)
		value, valid := envValue(strings.TrimSpace(v))
		if !found || !bindingName.MatchString(key) || !valid {
			return nil, diagnostic("ATOMS-E109", "file", path, "reason", fmt.Sprintf("invalid assignment on line %d", i+1))
		}
		vars[key] = value
	}
	return vars, nil
}

func envValue(raw string) (string, bool) {
	if raw == "" {
		return "", true
	}
	quote := raw[0]
	if quote != '\'' && quote != '"' {
		for i := 1; i < len(raw); i++ {
			if raw[i] == '#' && (raw[i-1] == ' ' || raw[i-1] == '\t') {
				return strings.TrimSpace(raw[:i]), true
			}
		}
		return raw, true
	}
	var b strings.Builder
	for i := 1; i < len(raw); i++ {
		c := raw[i]
		if c == quote {
			rest := strings.TrimSpace(raw[i+1:])
			return b.String(), rest == "" || strings.HasPrefix(rest, "#")
		}
		if c == '\\' && quote == '"' && i+1 < len(raw) {
			i++
			c = raw[i]
			switch c {
			case 'n':
				c = '\n'
			case 'r':
				c = '\r'
			case 't':
				c = '\t'
			default:
				if !slices.Contains([]byte{'\\', '"', '$'}, c) {
					b.WriteByte('\\')
				}
			}
		}
		b.WriteByte(c)
	}
	return "", false
}
