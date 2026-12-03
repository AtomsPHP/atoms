package main

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"syscall"

	"github.com/AtomsPHP/atoms/go/client"
)

// Open nonblocking and without following symlinks: a FIFO or device at this
// path must not hang the CLI or be read as a secret file.
func localSecret(dir string) ([]byte, string, error) {
	file, err := os.OpenFile(filepath.Join(dir, ".dev.vars"), os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if errors.Is(err, os.ErrNotExist) {
		return nil, "", nil
	}
	if err != nil {
		return nil, "", err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return nil, "", err
	}
	if !info.Mode().IsRegular() {
		return nil, "", errors.New("use a regular .dev.vars file in the Worker directory")
	}
	raw, err := io.ReadAll(file)
	if err != nil {
		return nil, "", err
	}
	var secret string
	for _, line := range strings.Split(string(raw), "\n") {
		key, value, ok := strings.Cut(strings.TrimPrefix(strings.TrimSpace(line), "export "), "=")
		if ok && strings.TrimSpace(key) == "ATOMS_SHARED_SECRET" {
			var valid bool
			secret, valid = envValue(strings.TrimSpace(value))
			if !valid {
				return nil, "", diagnostic("ATOMS-E105")
			}
			if _, err := client.DeriveKeys(secret); err != nil {
				return nil, "", err
			}
		}
	}
	return raw, strings.TrimSpace(secret), nil
}

func printToken(dir string, out io.Writer) error {
	secret := strings.TrimSpace(os.Getenv("ATOMS_SHARED_SECRET"))
	if secret == "" {
		var err error
		_, secret, err = localSecret(dir)
		if err != nil {
			return err
		}
	}
	keys, err := client.DeriveKeys(secret)
	if err != nil {
		return err
	}
	_, err = fmt.Fprintln(out, keys.BearerToken())
	return err
}

// Shared roots are 44 base64 characters plus optional surrounding whitespace.
// Bound the stdin read independently of Wrangler's free-form secret bindings.
func readSharedSecret(stdin io.Reader) (string, error) {
	const maxInput = 4096
	data, err := io.ReadAll(io.LimitReader(stdin, maxInput+1))
	if err != nil {
		return "", err
	}
	if len(data) > maxInput {
		return "", diagnostic("ATOMS-E105")
	}
	value := strings.Trim(string(data), " \t\r\n\v\f")
	_, err = client.DeriveKeys(value)
	return value, err
}

// A signing key already in use by either process wins.
func prepareLocal(ctx context.Context, dir string) error {
	path := filepath.Join(dir, ".dev.vars")
	raw, existing, err := localSecret(dir)
	if err != nil {
		return err
	}
	value := strings.TrimSpace(os.Getenv("ATOMS_SHARED_SECRET"))
	if existing != "" {
		if value != "" && value != existing {
			return errors.New("ATOMS_SHARED_SECRET differs between the shell and .dev.vars")
		}
		value = existing
	}
	if value == "" {
		var random [32]byte
		if _, err := rand.Read(random[:]); err != nil {
			return err
		}
		value = base64.StdEncoding.EncodeToString(random[:])
	}
	if _, err := client.DeriveKeys(value); err != nil {
		return err
	}
	if existing != "" {
		return nil
	}

	for parent := dir; ; parent = filepath.Dir(parent) {
		marker := filepath.Join(parent, ".git")
		info, err := os.Stat(marker)
		_, headErr := os.Stat(filepath.Join(marker, "HEAD"))
		if err == nil && (info.Mode().IsRegular() || headErr == nil) {
			cmd := plainCommand(ctx, "git", "check-ignore", "--quiet", "--", ".dev.vars")
			cmd.Dir = dir
			if err := cmd.Run(); err != nil {
				return fmt.Errorf("ignore %s in Git before provisioning a signing key", path)
			}
			break
		}
		if filepath.Dir(parent) == parent {
			break
		}
	}
	file, err := os.CreateTemp(dir, ".dev.vars-*")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	data := string(raw)
	if len(data) > 0 && !strings.HasSuffix(data, "\n") {
		data += "\n"
	}
	if _, err = file.WriteString(data + "ATOMS_SHARED_SECRET=" + value + "\n"); err != nil {
		file.Close()
		return err
	}
	if err = file.Close(); err != nil {
		return err
	}
	return os.Rename(file.Name(), path)
}
