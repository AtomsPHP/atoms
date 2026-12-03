package main

import (
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"go/token"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/AtomsPHP/atoms/go/contractgen"
	"github.com/AtomsPHP/atoms/go/sdk/generate"
)

const profile = "tinygo-reactor-v1"

type environment struct {
	Route         json.RawMessage `json:"route,omitempty"`
	Routes        json.RawMessage `json:"routes,omitempty"`
	WorkerName    string          `json:"worker_name"`
	CallbackURL   string          `json:"callback_url,omitempty"`
	CustomDomains []string        `json:"custom_domains,omitempty"`
	Debug         bool            `json:"debug_endpoints,omitempty"`
	Account       string          `json:"account_id,omitempty"`
}

type project struct {
	Project string `json:"project"`
	Paths   struct {
		Atoms string `json:"atoms"`
	} `json:"paths"`
	Environments map[string]environment `json:"environments"`
	module       string
}

func moduleName() (string, error) {
	data, err := os.ReadFile("go.mod")
	if err != nil {
		return "", fmt.Errorf("run from the application directory containing go.mod: %w", err)
	}
	for _, line := range strings.Split(string(data), "\n") {
		parts := strings.Fields(line)
		if len(parts) >= 2 && parts[0] == "module" {
			name := parts[1]
			if strings.HasPrefix(name, "\"") {
				name, err = strconv.Unquote(name)
				if err != nil {
					return "", err
				}
			}
			return name, nil
		}
	}
	return "", errors.New("go.mod has no module directive")
}

var workerSlug = regexp.MustCompile(`[^a-z0-9-]+`)
var bindingEnvironment = regexp.MustCompile(`^[a-zA-Z0-9_-]+$`)

func initProject() error {
	if _, err := moduleName(); err != nil {
		return err
	}
	root, err := os.Getwd()
	if err != nil {
		return err
	}
	name := strings.Trim(workerSlug.ReplaceAllString(strings.ToLower(filepath.Base(root)), "-"), "-")
	if name == "" {
		return errors.New("choose a project directory containing letters or digits")
	}
	p := project{Project: name, Environments: map[string]environment{
		"local": {WorkerName: name}, "production": {WorkerName: name + "-production"},
	}}
	p.Paths.Atoms = "atoms"
	data, err := json.MarshalIndent(p, "", "  ")
	if err != nil {
		return err
	}
	if err := ignoreLocalFiles(); err != nil {
		return err
	}
	return copyTo("atoms.json", strings.NewReader(string(data)+"\n"))
}

func ignoreLocalFiles() error {
	const path = ".gitignore"
	data, err := os.ReadFile(path)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	lines := strings.Split(strings.ReplaceAll(string(data), "\r\n", "\n"), "\n")
	var appendRules strings.Builder
	for _, rule := range []string{"/.atoms/", "/.env.atoms.*"} {
		if !slices.Contains(lines, rule) {
			appendRules.WriteString(rule + "\n")
		}
	}
	if appendRules.Len() == 0 {
		return nil
	}
	file, err := os.OpenFile(path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0644)
	if err != nil {
		return err
	}
	addition := appendRules.String()
	if len(data) > 0 && data[len(data)-1] != '\n' {
		addition = "\n" + addition
	}
	_, err = file.WriteString(addition)
	return errors.Join(err, file.Close())
}

func loadProject() (*project, error) {
	var p project
	if err := decodeFile("atoms.json", &p); err != nil {
		return nil, diagnostic("ATOMS-E070", "reason", err.Error())
	}
	for name, env := range p.Environments {
		if env.Route != nil || env.Routes != nil {
			return nil, diagnostic("ATOMS-E070", "reason", "environments."+name+" uses route or routes; declare hostnames under custom_domains")
		}
	}
	if !filepath.IsLocal(p.Paths.Atoms) {
		return nil, diagnostic("ATOMS-E070", "reason", "paths.atoms must reference a directory within the application module")
	}
	module, err := moduleName()
	p.module = module
	return &p, err
}

type guest struct {
	dir        string
	name       string
	descriptor []byte
	contract   []byte
}

func (p *project) guests() ([]guest, error) {
	paths, err := filepath.Glob(filepath.Join(p.Paths.Atoms, "*", "atom.json"))
	if err != nil {
		return nil, err
	}
	if len(paths) == 0 {
		return nil, diagnostic("ATOMS-E042", "reason", "no atom.json files under "+p.Paths.Atoms)
	}
	var guests []guest
	names := make(map[string]bool)
	for _, path := range paths {
		raw, err := os.ReadFile(path)
		if err != nil {
			return nil, err
		}
		var desc struct {
			Type    string `json:"type"`
			Profile string `json:"guest_profile"`
		}
		if err := json.Unmarshal(raw, &desc); err != nil {
			return nil, err
		}
		if !token.IsIdentifier(desc.Type) || !token.IsExported(desc.Type) || desc.Profile != profile || names[desc.Type] {
			return nil, diagnostic("ATOMS-E042", "reason", "invalid or duplicate Go guest type or profile in "+path)
		}
		names[desc.Type] = true
		directory := filepath.Dir(path)
		source, err := os.ReadFile(filepath.Join(directory, "contract", "contract.go"))
		if err != nil {
			return nil, err
		}
		if err := contractgen.Check(source, desc.Type, raw); err != nil {
			return nil, diagnostic("ATOMS-E042", "reason", path+": "+err.Error())
		}
		guests = append(guests, guest{directory, desc.Type, raw, source})
	}
	return guests, nil
}

func (p *project) handles(ctx context.Context, guests []guest) error {
	names := make(map[string]string)
	packageName := func(path string) (string, error) {
		if name, ok := names[path]; ok {
			return name, nil
		}
		out, err := plainCommand(ctx, "go", "list", "-mod=readonly", "-find", "-f", "{{.Name}}", "--", path).Output()
		if err != nil {
			return "", fmt.Errorf("resolve contract import %q: %w", path, err)
		}
		names[path] = strings.TrimSpace(string(out))
		return names[path], nil
	}
	for _, g := range guests {
		src, err := contractgen.HandleWithImports(g.contract, p.module+"/"+filepath.ToSlash(g.dir)+"/contract", g.name, "handle", packageName)
		if err != nil {
			return err
		}
		if err = writeAtomic(filepath.Join(g.dir, "handle", "handle.gen.go"), src); err != nil {
			return err
		}
	}
	return nil
}

// Probe both Go versions before starting any compilation. TinyGo reports the
// Go installation it actually selected, which may differ from go on PATH.
func probe(ctx context.Context) error {
	out, err := plainCommand(ctx, "go", "version").Output()
	if err != nil || !strings.HasPrefix(string(out), "go version "+goVersion+" ") {
		return diagnostic("ATOMS-E042", "reason", "install "+goVersion+" and add its bin directory to PATH")
	}
	out, err = plainCommand(ctx, "tinygo", "version").Output()
	if err != nil || !strings.HasPrefix(string(out), "tinygo version "+tinygoVersion+" ") || !strings.Contains(string(out), "using go version "+goVersion+" ") {
		return diagnostic("ATOMS-E042", "reason", "install TinyGo "+tinygoVersion+" with "+goVersion+" and add both bin directories to PATH")
	}
	return nil
}

func (p *project) compile(ctx context.Context, guests []guest, persist bool) ([]string, error) {
	if err := probe(ctx); err != nil {
		return nil, err
	}
	if err := os.MkdirAll(".atoms", 0755); err != nil {
		return nil, err
	}
	temp, err := os.MkdirTemp(".atoms", "go-build-")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(temp)
	tmp, err := filepath.Abs(temp)
	if err != nil {
		return nil, err
	}
	target := filepath.Join(tmp, "target.json")
	if err := os.WriteFile(target, []byte(generate.Target), 0644); err != nil {
		return nil, err
	}
	var files []string
	for _, g := range guests {
		guestImport := p.module + "/" + filepath.ToSlash(g.dir)
		source, err := generate.Main(guestImport, g.descriptor, guestImport+"/contract")
		if err != nil {
			return nil, diagnostic("ATOMS-E042", "reason", err.Error())
		}
		main := filepath.Join(tmp, "main.go")
		if err := os.WriteFile(main, source, 0644); err != nil {
			return nil, err
		}
		wasm := filepath.Join(tmp, "guest.wasm")
		cmd := plainCommand(ctx, "tinygo", "build", "-target="+target, "-trimpath", "-no-debug", "-o", wasm, main)
		cmd.Stdout = os.Stderr
		if err := cmd.Run(); err != nil {
			return nil, diagnostic("ATOMS-E042", "reason", "TinyGo compilation failed for "+g.name+": "+err.Error())
		}
		if err := embedDescriptor(wasm, g.descriptor); err != nil {
			return nil, err
		}
		artifact := filepath.Join(tmp, g.name+".atmr")
		if err := packager(ctx, "pack", filepath.Join(g.dir, "atom.json"), wasm, artifact); err != nil {
			return nil, err
		}
		if err := packager(ctx, "validate", artifact); err != nil {
			return nil, err
		}
		if persist {
			data, err := os.ReadFile(artifact)
			if err != nil {
				return nil, err
			}
			file := filepath.Join(".atoms", "build", fmt.Sprintf("%s-%x.atmr", g.name, sha256.Sum256(data)))
			if err := writeAtomic(file, data); err != nil {
				return nil, err
			}
			files = append(files, file)
			fmt.Println(file)
		}
	}
	return files, nil
}

// The shared packager verifies the embedded section, every function signature,
// memory, imports, exports and migrations. No application code runs here.
func embedDescriptor(wasm string, descriptor []byte) error {
	name := "atoms.descriptor"
	payload := binary.AppendUvarint(nil, uint64(len(name)))
	payload = append(payload, name...)
	payload = append(payload, descriptor...)
	section := binary.AppendUvarint([]byte{0}, uint64(len(payload)))
	section = append(section, payload...)
	file, err := os.OpenFile(wasm, os.O_APPEND|os.O_WRONLY, 0)
	if err != nil {
		return err
	}
	_, err = file.Write(section)
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	return err
}

func stage(ctx context.Context, dir string, files []string) error {
	args := append([]string{"stage"}, files...)
	args = append(args, "--worker", dir)
	return packager(ctx, args...)
}
