// Package contract declares the native and guest ResumeProbe method set.
package contract

type ResumeProbe interface {
	Run(n int64) (int64, error)
	Failure() error
	TxAwait() error
	SaveContext() error
	UsePrevious() error
	Concurrent() (int64, error)
}
