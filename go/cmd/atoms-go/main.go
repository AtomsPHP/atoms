// Command atoms-go builds and runs Go guests from an application module.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"syscall"

	"github.com/AtomsPHP/atoms/go/internal/catalog"
)

const usage = `Usage: atoms-go <command> [options]

  init                           Create atoms.json in the current Go module
  make TYPE                      Scaffold a typed SQLite guest
  generate                       Generate typed handles for the application
  build                          Compile and package each guest
  validate [ARTIFACT...]         Check saved artifacts or build from source
  stage ARTIFACT...              Stage a set of artifacts in the Worker
  dev [--env local]              Build, stage and start the local Worker
  deploy --env NAME [--dry-run]  Build, stage and deploy the selected Worker
  status --env NAME              List Worker versions
  rollback --env NAME VERSION    Restore a Worker version
  secrets --env NAME list        List Worker secret bindings
  secrets --env NAME put KEY     Read a Worker secret binding from stdin
  secrets --env NAME delete KEY  Remove a Worker secret binding
  token [--worker-dir DIR]       Print the derived invocation bearer
  version                        Print the release version
`

var bindingName = regexp.MustCompile(`^[A-Za-z_][A-Za-z0-9_]*$`)

func diagnostic(code string, values ...string) error {
	return errors.New(catalog.Message(code, values...))
}

func main() {
	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()
	if err := run(ctx, os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func run(ctx context.Context, args []string) error {
	if len(args) == 0 || args[0] == "help" || args[0] == "--help" {
		fmt.Print(usage)
		return nil
	}
	command := args[0]
	if command == "version" {
		fmt.Println(version)
		return nil
	}
	flags := flag.NewFlagSet(command, flag.ContinueOnError)
	var environment, workerDir, outputDir, callback string
	var port int
	var dryRun bool
	var artifacts []string
	switch command {
	case "init", "make", "generate", "validate", "build":
	case "stage", "dev", "deploy", "status", "rollback", "secrets", "token":
		flags.StringVar(&workerDir, "worker-dir", "atoms-worker", "installed Worker directory")
		if command != "stage" && command != "token" {
			def := ""
			if command == "dev" {
				def = "local"
			}
			flags.StringVar(&environment, "env", def, "atoms.json environment")
		}
	default:
		return fmt.Errorf("unknown command %q\n%s", command, usage)
	}
	if command == "dev" || command == "deploy" {
		flags.Func("bundle", "prebuilt guest artifact (repeat for each guest)", func(path string) error {
			artifacts = append(artifacts, path)
			return nil
		})
		flags.StringVar(&callback, "callback-url", "", "signed callback URL")
	}
	if command == "dev" {
		flags.IntVar(&port, "port", 8787, "local Worker port")
	}
	if command == "deploy" {
		flags.BoolVar(&dryRun, "dry-run", false, "package without uploading")
		flags.StringVar(&outputDir, "outdir", "", "Wrangler output directory")
	}
	if err := flags.Parse(args[1:]); err != nil {
		return err
	}
	pos := flags.Args()
	workerDir = strings.TrimSpace(workerDir)
	if workerDir == "" {
		workerDir = "atoms-worker"
	}
	if command == "token" {
		if len(pos) != 0 {
			return errors.New("token takes no arguments")
		}
		return printToken(workerDir, os.Stdout)
	}
	if command == "validate" && len(pos) > 0 {
		for _, path := range pos {
			if err := packager(ctx, "validate", path); err != nil {
				return err
			}
		}
		return nil
	}
	if command == "stage" {
		if len(pos) == 0 {
			return errors.New("stage requires at least one artifact")
		}
		dir, err := filepath.Abs(workerDir)
		if err != nil {
			return err
		}
		return withLock(dir, func() error { return stage(ctx, dir, pos) })
	}
	if command == "init" {
		if len(pos) != 0 {
			return errors.New("init takes no arguments")
		}
		return initProject()
	}
	project, err := loadProject()
	if err != nil {
		return err
	}
	switch command {
	case "make":
		if len(pos) != 1 {
			return errors.New("make requires one exported Go type name")
		}
		return project.scaffold(pos[0])
	case "generate", "build", "validate":
		if len(pos) != 0 {
			return fmt.Errorf("%s takes no positional arguments", command)
		}
		guests, err := project.guests()
		if err != nil {
			return err
		}
		if command == "generate" {
			return project.handles(ctx, guests)
		}
		_, err = project.compile(ctx, guests, command == "build")
		return err
	}

	environment = strings.TrimSpace(environment)
	if environment == "" && command == "dev" {
		environment = "local"
	}
	target, ok := project.Environments[environment]
	if !ok || !bindingEnvironment.MatchString(environment) {
		return diagnostic("ATOMS-E070", "reason", "select an environment declared in atoms.json with --env")
	}
	target.WorkerName = strings.TrimSpace(target.WorkerName)
	if target.WorkerName == "" {
		return diagnostic("ATOMS-E070", "reason", "worker_name is required")
	}
	dir, err := filepath.Abs(workerDir)
	if err != nil {
		return err
	}
	vars, err := readEnvironment(".env.atoms." + environment)
	if err != nil {
		return err
	}
	w := newWorker(dir, environment, target, vars)
	if command != "dev" && command != "deploy" {
		return w.operation(ctx, target.WorkerName, command, pos)
	}
	if len(pos) != 0 {
		return fmt.Errorf("%s takes no positional arguments", command)
	}
	if command == "dev" && (port < 1 || port > 65535) {
		return errors.New("--port must be between 1 and 65535")
	}
	return withLock(dir, func() error {
		cleanup, err := w.configure(ctx, target, callback, command)
		if err != nil {
			return err
		}
		defer cleanup()
		files := artifacts
		if len(files) == 0 {
			guests, err := project.guests()
			if err != nil {
				return err
			}
			files, err = project.compile(ctx, guests, true)
			if err != nil {
				return err
			}
		}
		if err := stage(ctx, dir, files); err != nil {
			return err
		}
		if command == "dev" {
			if err := prepareLocal(ctx, dir); err != nil {
				return err
			}
			return w.run(ctx, []string{"dev", "--port", fmt.Sprint(port)}, os.Stdin)
		}
		argv := []string{"deploy"}
		if dryRun {
			argv = append(argv, "--dry-run")
		}
		if outputDir != "" {
			out, err := filepath.Abs(outputDir)
			if err != nil {
				return err
			}
			argv = append(argv, "--outdir", out)
		}
		return w.run(ctx, argv, os.Stdin)
	})
}

// Only Wrangler receives Cloudflare credentials. Build helpers also run with
// the installed Go toolchain and pre-resolved modules, with no implicit fetch.
func plainCommand(ctx context.Context, name string, args ...string) *exec.Cmd {
	cmd := exec.CommandContext(ctx, name, args...)
	cmd.Env = slices.DeleteFunc(os.Environ(), func(entry string) bool {
		key, _, _ := strings.Cut(entry, "=")
		return strings.HasPrefix(key, "CLOUDFLARE_") || strings.HasPrefix(key, "CF_") ||
			strings.HasPrefix(key, "ATOMS_SHARED_SECRET") || strings.HasPrefix(key, "ATOMS_BEARER")
	})
	cmd.Env = append(cmd.Env, "GOTOOLCHAIN=local", "GOPROXY=off", "GOWORK=off", "GOSUMDB=off", "GOFLAGS=-mod=readonly")
	cmd.Stderr = os.Stderr
	return cmd
}

func packager(ctx context.Context, args ...string) error {
	path := os.Getenv("ATOMS_PACKAGER_BIN")
	if path == "" {
		bin, err := os.Executable()
		if err != nil {
			return err
		}
		bin, err = filepath.EvalSymlinks(bin)
		if err != nil {
			return err
		}
		path = filepath.Join(filepath.Dir(bin), "atoms-packager")
	}
	cmd := plainCommand(ctx, path, args...)
	cmd.Stdout = os.Stderr
	if err := cmd.Run(); err != nil {
		return diagnostic("ATOMS-E042", "reason", fmt.Sprintf("shared atoms-packager %s: %v", args[0], err))
	}
	return nil
}

func decodeFile(path string, target any) error {
	data, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	if err := json.Unmarshal(data, target); err != nil {
		return fmt.Errorf("%s: %w", path, err)
	}
	return nil
}

func writeAtomic(path string, data []byte) error {
	if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		return err
	}
	f, err := os.CreateTemp(filepath.Dir(path), ".atoms-write-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	if _, err = f.Write(data); err == nil {
		err = f.Chmod(0644)
	}
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	return os.Rename(f.Name(), path)
}

func copyTo(dst string, body io.Reader) error {
	file, err := os.OpenFile(dst, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0644)
	if err != nil {
		return err
	}
	_, err = io.Copy(file, body)
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	return err
}
