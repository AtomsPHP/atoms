package harness_test

import (
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"testing"

	"github.com/AtomsPHP/atoms/go/sdk"
	"github.com/AtomsPHP/atoms/go/sdk/harness"
	_ "modernc.org/sqlite"
)

func TestTransactionsAndMigrations(t *testing.T) {
	db, err := sql.Open("sqlite", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	migrations := []string{"CREATE TABLE counter (n INTEGER); INSERT INTO counter VALUES (1)"}
	open := func() *harness.Harness {
		h, err := harness.Open(db, sdk.Identity{Type: "Counter", ID: "one"}, migrations, nil)
		if err != nil {
			t.Fatal(err)
		}
		return h
	}
	h := open()
	stop := errors.New("abort")
	run := func(commit bool) error {
		return h.Context.Transaction(func() error {
			if _, err := h.Context.Execute("UPDATE counter SET n=n+?", int64(2)); err != nil {
				return err
			}
			for _, err := range []error{h.Context.Transaction(func() error { return nil }), h.Context.App(nil, "disallowed")} {
				var e *sdk.Error
				if !errors.As(err, &e) || e.Code != "tx_state" {
					t.Fatalf("expected tx_state: %v", err)
				}
			}
			if err := h.Context.Dispatch("Observe", map[string]int{"value": 3}); err != nil {
				return err
			}
			if !commit {
				return stop
			}
			return nil
		})
	}
	if err := run(false); !errors.Is(err, stop) || len(h.Jobs) != 0 {
		t.Fatalf("rollback: %v, jobs %v", err, h.Jobs)
	}
	if err := run(true); err != nil || len(h.Jobs) != 1 {
		t.Fatalf("commit: %v, jobs %v", err, h.Jobs)
	}
	if err := h.Close(); err != nil {
		t.Fatal(err)
	}
	h = open()
	defer h.Close()
	var out []struct {
		N int64
		V string
		T string
	}
	if err = h.Context.Query(&out, "SELECT n, CAST(? AS TEXT) AS v, typeof(?) AS t FROM counter", int64(math.MaxInt64), 2.0); err != nil {
		t.Fatal(err)
	}
	if len(out) != 1 || out[0].N != 3 || out[0].V != "9223372036854775807" || out[0].T != "real" {
		t.Fatalf("sql row: %+v", out)
	}
	err = h.Context.Query(&out, "SELECT ? AS n", int64(math.MaxInt64))
	var precision *sdk.Error
	if !errors.As(err, &precision) || precision.Code != "int64_precision" {
		t.Fatalf("expected precision error, got %v", err)
	}
}

func TestNativeCallbacksRetainExactNumbers(t *testing.T) {
	db, err := sql.Open("sqlite", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	h, err := harness.Open(db, sdk.Identity{Type: "Counter", ID: "one"}, nil, func(op string, raw json.RawMessage) (any, error) {
		if op != "app.call" {
			t.Fatalf("unexpected op %s", op)
		}
		return map[string]any{"ok": true, "status": 200, "body": `{"result":9223372036854775807}`}, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	defer h.Close()
	var result any
	if err := h.Context.App(&result, "wide"); err != nil || result != json.Number("9223372036854775807") {
		t.Fatalf("result %v: %v", result, err)
	}
}

func TestConcurrentDispatchAndSQL(t *testing.T) {
	db, err := sql.Open("sqlite", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	h, err := harness.Open(db, sdk.Identity{}, []string{"CREATE TABLE counter(n); INSERT INTO counter VALUES (0)"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer h.Close()
	const workers = 12
	batch := func() error {
		results := make(chan error, workers)
		for i := range workers {
			go func() {
				_, err := h.Context.Execute("UPDATE counter SET n=n+1")
				if err == nil {
					err = h.Context.Dispatch("Change", i)
				}
				results <- err
			}()
		}
		var first error
		for range workers {
			if err := <-results; err != nil && first == nil {
				first = err
			}
		}
		return first
	}
	if err := h.Context.Transaction(batch); err != nil {
		t.Fatal(err)
	}
	if err := batch(); err != nil {
		t.Fatal(err)
	}
	var rows []struct{ N int }
	if err := h.Context.Query(&rows, "SELECT n FROM counter"); err != nil {
		t.Fatal(err)
	}
	if len(h.Jobs) != 2*workers || len(rows) != 1 || rows[0].N != 2*workers {
		t.Fatalf("jobs %d, rows %v", len(h.Jobs), rows)
	}
	var e *sdk.Error
	if err := h.Context.Query(&rows, "SELECT x'00ff' AS blob"); !errors.As(err, &e) || e.Code != "unsupported_value" {
		t.Fatalf("expected BLOB error, got %v", err)
	}
}
