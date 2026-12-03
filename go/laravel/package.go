// Package laravelatoms connects a native Go Atoms client and signed callbacks to Laravel.
package laravelatoms

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/AtomsPHP/atoms/go/client"
	laravel "go.laravel.com"
	"go.laravel.com/config"
	"go.laravel.com/queue"
	"go.laravel.com/routing"
	"go.laravel.com/web"
)

// Method receives positional arguments from a signed app call.
type Method func(context.Context, []json.RawMessage) (any, error)
type Methods struct {
	Atom, Name string
	Handlers   map[string]Method
}

type Job struct {
	name     string
	instance any
	dispatch func(context.Context, json.RawMessage) error
}

// QueueJob registers a concrete Laravel job whose JSON fields match the named wire arguments.
func QueueJob[T interface{ Handle(context.Context) error }](name string) Job {
	var example T
	return Job{name: name, instance: example, dispatch: func(ctx context.Context, args json.RawMessage) error {
		var job T
		if err := json.Unmarshal(args, &job); err != nil {
			return ArgumentError(err.Error())
		}
		if _, err := queue.Dispatch(ctx, job); err != nil {
			return errors.New("Job could not be enqueued.")
		}
		return nil
	}}
}

type Package struct {
	Transport http.RoundTripper
	Methods   []Methods
	Jobs      []Job
}

func (p Package) Register(app *laravel.Registrar) error {
	env := app.Env()
	keys, err := client.DeriveKeys(env.String("ATOMS_SHARED_SECRET", ""))
	if err != nil {
		return err
	}
	cfg := client.Config{Endpoint: env.String("ATOMS_ENDPOINT", env.String("ATOMS_BASE_URL", "http://127.0.0.1:8787")), Keys: keys, Transport: p.Transport,
		ManifestHash: env.String("ATOMS_MANIFEST_HASH", ""), Attempts: env.Int("ATOMS_RETRY_ATTEMPTS", 3),
		Backoff: time.Duration(env.Int("ATOMS_RETRY_BACKOFF_MS", 100)) * time.Millisecond,
	}
	c, err := client.New(cfg)
	if err != nil {
		return err
	}
	app.Services(c)
	recv := receiver{keys: []client.Keys{keys}, methods: make(map[string]Methods), jobs: make(map[string]Job),
		window: int64(env.Int("ATOMS_CALLBACK_TIMESTAMP_WINDOW", 300)), limit: int64(env.Int("ATOMS_CALLBACK_MAX_BODY_BYTES", 1024*1024))}
	if previous := env.String("ATOMS_SHARED_SECRET_PREVIOUS", ""); strings.Trim(previous, " \r\n\t\v\f") != "" {
		key, err := client.DeriveKeys(previous)
		if err != nil {
			return err
		}
		recv.keys = append(recv.keys, key)
	}
	for _, method := range p.Methods {
		if _, duplicate := recv.methods[method.Atom]; duplicate {
			return errors.New("duplicate callback Atom type")
		}
		recv.methods[method.Atom] = method
	}
	for _, job := range p.Jobs {
		if _, duplicate := recv.jobs[job.name]; duplicate {
			return errors.New("duplicate callback job")
		}
		recv.jobs[job.name] = job
		app.Jobs(job.instance)
	}
	recv.nonces = newNonces(app, recv.window)
	path := env.String("ATOMS_CALLBACK_PATH", "/atoms/callback")
	if !strings.HasPrefix(path, "/") || strings.ContainsAny(path, "?#{}") || recv.limit <= 0 || recv.limit >= 1<<62 {
		return errors.New("invalid Atoms callback path or body limit")
	}
	app.Bare(func(r *routing.Router, _ *config.Config) { r.Handle(http.MethodPost+" "+path, &recv) })
	return nil
}

// From resolves the client registered in this application's request or job context.
func From(ctx context.Context) *client.Client {
	c := laravel.ServicesOf[*client.Client](ctx)
	if r, ok := ctx.(*web.Request); ok {
		return c.WithTraceparent(r.Header.Get("traceparent"))
	}
	return c
}
