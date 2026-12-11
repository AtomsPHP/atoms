package contract

type GoCounter interface {
	Increment(by int64) (int64, error)
	GetValue() (int64, error)
	Rollback() error
	Nested() error
	Trap() error
	FailAfterWrite() error
	StorageClass() (string, error)
	WideRead() (int64, error)
	WideText() (string, error)
	EchoSQL(text string) (string, error)
}
