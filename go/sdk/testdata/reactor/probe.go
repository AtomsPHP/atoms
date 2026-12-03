package reactor

import "github.com/AtomsPHP/atoms/go/sdk"

type ResumeProbe struct{ *sdk.Context }

func New(ctx *sdk.Context) *ResumeProbe { return &ResumeProbe{ctx} }

// Run exercises two asynchronous services and a synchronous transaction on
// the same Go stack. The signed job callback runs after the transaction.
func (g *ResumeProbe) Run(n int64) (int64, error) {
	var response int64
	if err := g.App(&response, "add", n); err != nil {
		return 0, err
	}
	fetch, err := g.HTTP("GET", "https://example.org/http", nil, nil)
	if err != nil {
		return 0, err
	}
	if err = g.Transaction(func() error {
		var rows []struct {
			Value int64 `json:"value"`
		}
		if err := g.Query(&rows, "SELECT ? + ? AS value", response, int64(len(fetch.Body))); err != nil {
			return err
		}
		response = rows[0].Value
		return g.Dispatch("Observe", map[string]int64{"value": response})
	}); err != nil {
		return 0, err
	}
	return response + n, nil
}
func (g *ResumeProbe) Failure() error { return g.App(nil, "unavailable") }
func (g *ResumeProbe) TxAwait() error {
	return g.Transaction(func() error { return g.App(nil, "forbidden") })
}
