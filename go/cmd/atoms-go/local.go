package main

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// Prepare a local signing key for Wrangler and the native app. Production
// commands never read this file. A key already used by either process wins.
func prepareLocal(ctx context.Context, dir string) error {
	path := filepath.Join(dir, ".dev.vars")
	raw, err := os.ReadFile(path)
	if err != nil && !os.IsNotExist(err) {
		return err
	}
	if fi, err := os.Lstat(path); err == nil && !fi.Mode().IsRegular() {
		return errors.New("use a regular .dev.vars file in the Worker directory")
	}
	existing := ""
	for _, line := range strings.Split(string(raw), "\n") {
		key, value, ok := strings.Cut(strings.TrimPrefix(strings.TrimSpace(line), "export "), "=")
		if ok && strings.TrimSpace(key) == "ATOMS_SHARED_SECRET" {
			var valid bool
			existing, valid = envValue(strings.TrimSpace(value))
			if !valid {
				return errors.New("invalid ATOMS_SHARED_SECRET in .dev.vars")
			}
		}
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
	decoded, err := base64.StdEncoding.Strict().DecodeString(value)
	if err != nil || len(decoded) != 32 {
		return errors.New("ATOMS_SHARED_SECRET must be base64 of 32 bytes")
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
