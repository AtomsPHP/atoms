package counter

import (
	"errors"
	"math"

	"example.com/atoms-counter/atoms/counter/contract"
	"github.com/AtomsPHP/atoms/go/sdk"
)

type GoCounter struct{ *sdk.Context }

var _ contract.GoCounter = (*GoCounter)(nil)

func New(ctx *sdk.Context) *GoCounter { return &GoCounter{ctx} }

func (c *GoCounter) Increment(by int64) (int64, error) {
	var value int64
	err := c.Transaction(func() error {
		if err := c.add(by); err != nil {
			return err
		}
		var err error
		value, err = c.GetValue()
		return err
	})
	return value, err
}
func (c *GoCounter) add(by int64) error {
	_, err := c.Execute("UPDATE counter SET value=value+? WHERE id=1", by)
	return err
}
func read[T any](ctx *sdk.Context, sql string, args ...any) (T, error) {
	var zero T
	var rows []struct {
		V T `json:"v"`
	}
	if err := ctx.Query(&rows, sql, args...); err != nil {
		return zero, err
	}
	if len(rows) != 1 {
		return zero, errors.New("expected one counter row")
	}
	return rows[0].V, nil
}
func (c *GoCounter) GetValue() (int64, error) {
	return read[int64](c.Context, "SELECT value AS v FROM counter WHERE id=1")
}
func (c *GoCounter) StorageClass() (string, error) {
	return read[string](c.Context, "SELECT typeof(value) AS v FROM counter WHERE id=1")
}
func (c *GoCounter) FailAfterWrite() error {
	if err := c.add(1); err != nil {
		return err
	}
	return errors.New("failed after commit")
}
func (c *GoCounter) Rollback() error { return c.Transaction(c.FailAfterWrite) }
func (c *GoCounter) Nested() error {
	return c.Transaction(func() error { return c.Transaction(func() error { return nil }) })
}
func (c *GoCounter) Trap() error {
	return c.Transaction(func() error {
		if err := c.add(1); err != nil {
			return err
		}
		panic("trap after SQL write")
	})
}
func (c *GoCounter) WideText() (string, error) {
	_, err := c.Execute("INSERT INTO counter (id,value) VALUES (2,?) ON CONFLICT(id) DO UPDATE SET value=excluded.value", int64(math.MaxInt64))
	if err != nil {
		return "", err
	}
	return read[string](c.Context, "SELECT CAST(value AS TEXT) AS v FROM counter WHERE id=2 AND typeof(value)='integer'")
}
func (c *GoCounter) WideRead() (int64, error) {
	return read[int64](c.Context, "SELECT value AS v FROM counter WHERE id=2")
}
func (c *GoCounter) EchoSQL(text string) (string, error) {
	return read[string](c.Context, "SELECT ? AS v", text)
}
