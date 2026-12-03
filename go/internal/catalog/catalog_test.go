package catalog

import (
	"bytes"
	"os"
	"testing"
)

func TestCatalogMatchesFramework(t *testing.T) {
	b, err := os.ReadFile("../../../packages/core/resources/errors.json")
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(b, source) {
		t.Fatal("run go generate ./internal/catalog to synchronize the framework error catalog")
	}
}
