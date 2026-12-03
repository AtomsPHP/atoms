package main

import (
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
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
	account setting
	token   setting
	env     string
	vars    map[string]string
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

type setting struct{ value, source string }

func (w worker) lookup(key string) setting {
	if value := strings.TrimSpace(os.Getenv(key)); value != "" {
		return setting{value, "caller environment: " + key}
	}
	if value := strings.TrimSpace(w.vars[key]); value != "" {
		return setting{value, ".env.atoms." + w.env + ": " + key}
	}
	return setting{}
}

func newWorker(dir, env string, settings environment, vars map[string]string) worker {
	w := worker{dir: dir, env: env, vars: vars}
	w.account = w.lookup("CLOUDFLARE_ACCOUNT_ID")
	if w.account.value == "" && strings.TrimSpace(settings.Account) != "" {
		w.account = setting{strings.TrimSpace(settings.Account), "atoms.json"}
	}
	w.token = w.lookup("CLOUDFLARE_API_TOKEN")
	return w
}

func (w worker) callback(flag, file, command string) (setting, error) {
	if value := strings.TrimSpace(flag); value != "" {
		return setting{value, "--callback-url"}, nil
	}
	if value := w.lookup("ATOMS_CALLBACK_URL"); value.value != "" {
		return value, nil
	}
	file = strings.TrimSpace(file)
	if !strings.Contains(file, "${") {
		if file == "" {
			return setting{}, nil
		}
		return setting{file, "atoms.json"}, nil
	}
	key, start := strings.CutPrefix(file, "${")
	key, end := strings.CutSuffix(key, "}")
	if !start || !end || !bindingName.MatchString(key) {
		return setting{}, diagnostic("ATOMS-E070", "reason", "callback_url must be a URL or a single variable reference")
	}
	value := w.lookup(key)
	if value.value == "" {
		if command != "dev" {
			return setting{}, diagnostic("ATOMS-E070", "reason", "callback_url requires "+key)
		}
		return setting{source: "atoms.json: " + key + " is unset"}, nil
	}
	return value, nil
}

func (w worker) helper(ctx context.Context, mode string, input any) ([]byte, error) {
	data, err := json.Marshal(input)
	if err != nil {
		return nil, err
	}
	cmd := plainCommand(ctx, "node", "-e", configScript, mode)
	cmd.Dir = w.dir
	cmd.Stdin = strings.NewReader(string(data))
	out, err := cmd.Output()
	if err == nil {
		return out, nil
	}
	var exit *exec.ExitError
	if errors.As(err, &exit) && exit.ExitCode() == 70 {
		return nil, diagnostic("ATOMS-E070", "reason", "callback URL must use HTTPS or loopback HTTP")
	}
	if errors.As(err, &exit) && exit.ExitCode() == 77 {
		name, _ := input.(string)
		return nil, diagnostic("ATOMS-E077", "key", name, "name", name, "reason", "reserved credential or config access policy")
	}
	return nil, diagnostic("ATOMS-E076", "environment", w.env, "reason", "cannot use the installed Worker configuration or pinned Wrangler")
}

func (w *worker) configure(ctx context.Context, settings environment, flag, command string) (func(), error) {
	var stamp struct{ Package, Version string }
	err := decodeFile(filepath.Join(w.dir, "atoms-runtime.json"), &stamp)
	if errors.Is(err, os.ErrNotExist) {
		return nil, diagnostic("ATOMS-E076", "environment", w.env, "reason", "missing atoms-runtime.json in "+w.dir)
	}
	if err != nil || stamp.Package != "@atomsphp/runtime-cloudflare" || stamp.Version != version {
		return nil, diagnostic("ATOMS-E108", "dir", w.dir, "package", "@atomsphp/runtime-cloudflare", "found", stamp.Version, "expected", version,
			"command", fmt.Sprintf("npm exec --yes --package=@atomsphp/runtime-cloudflare@%s -- atoms-runtime-cloudflare upgrade '%s'", version, strings.ReplaceAll(w.dir, "'", "'\\''")))
	}
	callback, err := w.callback(flag, settings.CallbackURL, command)
	if err != nil {
		return nil, err
	}
	settings.CallbackURL = callback.value
	for i, host := range settings.CustomDomains {
		settings.CustomDomains[i] = strings.TrimSpace(host)
	}
	cfg, err := w.helper(ctx, "config", settings)
	if err != nil {
		return nil, err
	}
	if !json.Valid(cfg) {
		return nil, errors.New("invalid config from Wrangler")
	}
	fmt.Fprintf(os.Stderr, "Environment: %s\n  Worker: %s (atoms.json)\n", w.env, settings.WorkerName)
	printSetting := func(label string, value setting, fallback string) {
		if value.source == "" {
			fmt.Fprintf(os.Stderr, "  %s: %s\n", label, fallback)
			return
		}
		fmt.Fprintf(os.Stderr, "  %s: %s (%s)\n", label, value.value, value.source)
	}
	printSetting("Account", w.account, "Wrangler default")
	token := w.token
	if token.value != "" {
		token.value = "(hidden)"
	}
	printSetting("API token", token, "Wrangler credentials")
	if callback.value == "" {
		fmt.Fprintln(os.Stderr, "Warning: callbacks are unavailable")
		callback.value = "unavailable"
	}
	printSetting("Callback", callback, "unavailable")
	fmt.Fprintf(os.Stderr, "  Debug endpoints: %t (atoms.json)\n  Custom domains: %v (atoms.json)\n", settings.Debug, settings.CustomDomains)
	file, err := os.CreateTemp(w.dir, ".wrangler.atoms-*.json")
	if err != nil {
		return nil, err
	}
	cleanup := func() { os.Remove(file.Name()) }
	_, err = file.Write(cfg)
	if err = errors.Join(err, file.Close()); err != nil {
		cleanup()
		return nil, err
	}
	w.config = file.Name()
	fmt.Fprintln(os.Stderr, "Wrangler configuration:", w.config)
	return cleanup, nil
}

func (w worker) operation(ctx context.Context, name, command string, pos []string) error {
	var args []string
	var stdin io.Reader
	mode := "pin"
	var check any
	switch command {
	case "status":
		if len(pos) != 0 {
			return errors.New("status takes no arguments")
		}
		args = []string{"versions", "list", "--json"}
	case "rollback":
		if len(pos) != 1 || pos[0] == "" || strings.HasPrefix(pos[0], "-") {
			return errors.New("rollback requires a version ID")
		}
		args = []string{"rollback", pos[0], "--yes"}
	case "secrets":
		switch {
		case slices.Equal(pos, []string{"list"}):
			args = []string{"secret", "list", "--format", "json"}
		case len(pos) == 2 && pos[0] == "put" && bindingName.MatchString(pos[1]):
			args = []string{"secret", "put", pos[1]}
			stdin = os.Stdin
			switch pos[1] {
			case "ATOMS_SHARED_SECRET", "ATOMS_SHARED_SECRET_PREVIOUS":
				secret, err := readSharedSecret(stdin)
				if err != nil {
					return err
				}
				stdin = strings.NewReader(secret)
			default:
				mode, check = "secret", pos[1]
			}
		case len(pos) == 2 && pos[0] == "delete" && bindingName.MatchString(pos[1]):
			if pos[1] == "ATOMS_SHARED_SECRET" {
				return errors.New("the current shared secret is required; only delete the previous key after rotation")
			}
			args = []string{"secret", "delete", pos[1]}
		default:
			return errors.New("use secrets --env NAME list, put KEY or delete KEY")
		}
	}
	if _, err := w.helper(ctx, mode, check); err != nil {
		return err
	}
	return w.run(ctx, append(args, "--name", name), stdin)
}

func (w worker) run(ctx context.Context, args []string, stdin io.Reader) error {
	if w.config != "" {
		args = append(args, "--config", w.config)
	}
	cmd := plainCommand(ctx, filepath.Join(w.dir, "node_modules", ".bin", "wrangler"), args...)
	cmd.Dir = w.dir
	cmd.Stdin, cmd.Stdout = stdin, os.Stdout
	// The pinned Wrangler launcher forwards SIGTERM to its Node process, which
	// shuts down workerd. Killing the launcher leaves the child holding the port.
	cmd.Cancel = func() error { return cmd.Process.Signal(syscall.SIGTERM) }
	cmd.WaitDelay = 5 * time.Second
	// Preserve Wrangler-supported Cloudflare authentication supplied by the
	// caller. Resolved .env.atoms values are passed only to this process.
	for _, entry := range os.Environ() {
		key, _, _ := strings.Cut(entry, "=")
		if key == "CLOUDFLARE_ACCOUNT_ID" || key == "CLOUDFLARE_API_TOKEN" {
			continue
		}
		if strings.HasPrefix(key, "CLOUDFLARE_") || strings.HasPrefix(key, "CF_") {
			cmd.Env = append(cmd.Env, entry)
		}
	}
	if w.account.value != "" {
		cmd.Env = append(cmd.Env, "CLOUDFLARE_ACCOUNT_ID="+w.account.value)
	}
	if w.token.value != "" {
		cmd.Env = append(cmd.Env, "CLOUDFLARE_API_TOKEN="+w.token.value)
	}
	if strings.TrimSpace(os.Getenv("CI")) == "" {
		cmd.Env = append(cmd.Env, "CI=true")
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
