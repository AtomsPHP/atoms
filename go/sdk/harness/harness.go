// Package harness runs ordinary Go guest methods against native SQLite. Each
// harness owns one Atom identity and executes operations on one connection.
package harness

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"sync"

	"github.com/AtomsPHP/atoms/go/sdk"
	"github.com/AtomsPHP/atoms/go/wire"
)

// Fake receives an operation (app.call, http.fetch, ws.send, etc.) and returns
// the normal bridge reply, including its ok field. It never contacts a server.
type Fake func(op string, request json.RawMessage) (any, error)
type Harness struct {
	Context *sdk.Context
	// Jobs records committed dispatches. Inspect it after guest calls finish.
	Jobs   []json.RawMessage
	mu     sync.Mutex
	conn   *sql.Conn
	tx     *sql.Tx
	queued []json.RawMessage
	fake   Fake
}

// Open leases one connection from db. Native SQLite drivers can convert declared
// DATETIME columns to time.Time. Select CAST(column AS TEXT) when a test needs
// the exact text stored in SQLite.
func Open(db *sql.DB, identity sdk.Identity, migrations []string, fake Fake) (*Harness, error) {
	conn, err := db.Conn(context.Background())
	if err != nil {
		return nil, err
	}
	h := &Harness{conn: conn, fake: fake}
	h.Context = sdk.NewContext(identity, h)
	if err = h.migrate(migrations); err != nil {
		conn.Close()
		return nil, err
	}
	return h, nil
}
func (h *Harness) Close() error { return h.conn.Close() }

func (h *Harness) migrate(migrations []string) error {
	var v int
	if err := h.conn.QueryRowContext(context.Background(), "PRAGMA user_version").Scan(&v); err != nil {
		return err
	}
	for i, sql := range migrations {
		if i < v {
			continue
		}
		if err := h.Transaction(func() error {
			if _, err := h.tx.Exec(sql); err != nil {
				return err
			}
			_, err := h.tx.Exec(fmt.Sprintf("PRAGMA user_version=%d", i+1))
			return err
		}); err != nil {
			return err
		}
	}
	return nil
}
func (h *Harness) Transaction(run func() error) (err error) {
	h.mu.Lock()
	if h.tx != nil {
		h.mu.Unlock()
		return &sdk.Error{Code: "tx_state", Message: "Nested transaction"}
	}
	tx, err := h.conn.BeginTx(context.Background(), nil)
	if err != nil {
		h.mu.Unlock()
		return err
	}
	h.tx = tx
	h.mu.Unlock()

	commit := false
	defer func() {
		h.mu.Lock()
		defer h.mu.Unlock()
		if commit {
			err = tx.Commit()
			if err == nil {
				h.Jobs = append(h.Jobs, h.queued...)
			}
		} else {
			tx.Rollback()
		}
		h.tx = nil
		h.queued = nil
	}()
	err = run()
	commit = err == nil
	return err
}

type executor interface {
	QueryContext(context.Context, string, ...any) (*sql.Rows, error)
	ExecContext(context.Context, string, ...any) (sql.Result, error)
}
type statement struct {
	Op       string
	SQL      string
	Mode     string
	Bindings json.RawMessage
	Body     string
}

func (h *Harness) Call(raw []byte, pending bool) ([]byte, error) {
	var msg statement
	if err := json.Unmarshal(raw, &msg); err != nil {
		return nil, err
	}
	h.mu.Lock()
	if pending && h.tx != nil {
		h.mu.Unlock()
		return nil, &sdk.Error{Code: "tx_state", Message: "Cannot await a host operation in a transaction"}
	}
	switch msg.Op {
	case "sql.exec":
		defer h.mu.Unlock()
		return h.sql(msg)
	case "dispatch.enqueue":
		defer h.mu.Unlock()
		job := json.RawMessage(msg.Body)
		if h.tx != nil {
			h.queued = append(h.queued, job)
		} else {
			h.Jobs = append(h.Jobs, job)
		}
		return []byte(`{"ok":true}`), nil
	default:
		h.mu.Unlock()
		if h.fake == nil {
			return nil, fmt.Errorf("no fake registered for %s", msg.Op)
		}
		reply, err := h.fake(msg.Op, raw)
		if err != nil {
			return nil, err
		}
		return json.Marshal(reply)
	}
}
func (h *Harness) sql(s statement) ([]byte, error) {
	var bindings []json.RawMessage
	if err := json.Unmarshal(s.Bindings, &bindings); err != nil {
		return nil, err
	}
	args := make([]any, len(bindings))
	for i, b := range bindings {
		if len(b) > 0 && b[0] == '{' {
			var n int64
			if err := wire.Unmarshal(b, &n); err != nil {
				return nil, err
			}
			args[i] = n
		} else if err := json.Unmarshal(b, &args[i]); err != nil {
			return nil, err
		}
	}
	var db executor = h.conn
	if h.tx != nil {
		db = h.tx
	}
	ctx := context.Background()
	if s.Mode == "run" {
		r, err := db.ExecContext(ctx, s.SQL, args...)
		if err != nil {
			return nil, sqlError(err)
		}
		n, err := r.RowsAffected()
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"ok": true, "rows_written": n})
	}
	rows, err := db.QueryContext(ctx, s.SQL, args...)
	if err != nil {
		return nil, sqlError(err)
	}
	defer rows.Close()
	names, err := rows.Columns()
	if err != nil {
		return nil, err
	}
	data := []map[string]any{}
	for rows.Next() {
		values := make([]any, len(names))
		dest := make([]any, len(names))
		for i := range dest {
			dest[i] = &values[i]
		}
		if err := rows.Scan(dest...); err != nil {
			return nil, sqlError(err)
		}
		row := map[string]any{}
		for i, v := range values {
			if n, ok := v.(int64); ok && (n >= 1<<53 || n <= -(1<<53)) {
				return nil, &sdk.Error{Code: "int64_precision", Message: "Read a wide SQLite integer as text"}
			}
			if _, ok := v.([]byte); ok {
				return nil, &sdk.Error{Code: "unsupported_value", Message: "SQLite BLOBs require an explicit encoding"}
			}
			row[names[i]] = v
		}
		data = append(data, row)
	}
	if err := rows.Err(); err != nil {
		return nil, sqlError(err)
	}
	return json.Marshal(map[string]any{"ok": true, "rows": data})
}
func sqlError(err error) error { return &sdk.Error{Code: "sql_error", Message: err.Error()} }
