package laravelatoms

import (
	"bytes"
	"context"
	"crypto/hkdf"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"container/list"
	"github.com/AtomsPHP/atoms/go/client"
	laravel "go.laravel.com"
	"go.laravel.com/config"
	"go.laravel.com/console"
	"go.laravel.com/db"
	"go.laravel.com/db/sqlite"
	"go.laravel.com/redis"
	"go.laravel.com/routing"
	"go.laravel.com/web"
	"path/filepath"
)

const fixtureRoot = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="
const fixturePrevious = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHgA="

type jobLog struct{ count atomic.Int32 }
type scoreJob struct {
	PlayerID string `json:"playerId"`
	Score    int64  `json:"score"`
}

func (scoreJob) Handle(ctx context.Context) error {
	laravel.ServicesOf[*jobLog](ctx).count.Add(1)
	return nil
}

type fakeWorker func(*http.Request) (*http.Response, error)

func (f fakeWorker) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func fixtureApp(t *testing.T, env map[string]string) (*laravel.App, *jobLog) {
	t.Helper()
	settings := map[string]string{"APP_ENV": "testing", "ATOMS_ENDPOINT": "http://worker.test", "APP_KEY": "base64:" + fixtureRoot, "ATOMS_SHARED_SECRET": fixtureRoot, "ATOMS_SHARED_SECRET_PREVIOUS": fixturePrevious, "ATOMS_CALLBACK_PATH": "/receiver/custom-path", "ATOMS_CALLBACK_NONCE_DRIVER": "memory", "ATOMS_CALLBACK_NONCE_NAMESPACE": "go-fixture", "QUEUE_CONNECTION": "sync", "OTEL_SDK_DISABLED": "true"}
	for key, value := range env {
		settings[key] = value
	}
	p := Package{
		Methods: []Methods{{"GameRoom", `Atoms\Tests\Integration\Adapters\Fixtures\GameRoom\Methods`, map[string]Method{
			"add": func(_ context.Context, args []json.RawMessage) (any, error) {
				if len(args) != 2 {
					return nil, ArgumentError("add expects two integers.")
				}
				var sum int
				for _, arg := range args {
					var n int
					if err := json.Unmarshal(arg, &n); err != nil {
						return nil, ArgumentError(fmt.Sprintf("Cannot denormalize '%s' into int.", strings.Trim(string(arg), "\"")))
					}
					sum += n
				}
				return sum, nil
			},
			"snapshot": func(context.Context, []json.RawMessage) (any, error) {
				return struct {
					Name  string `json:"name"`
					Score int    `json:"score"`
				}{"ada", 7}, nil
			},
			"panic": func(context.Context, []json.RawMessage) (any, error) { panic("callback panicked") },
			"boom": func(context.Context, []json.RawMessage) (any, error) {
				return nil, errors.New("RuntimeException: boom")
			},
		}}},
		Jobs: []Job{QueueJob[scoreJob](`Atoms\Tests\Integration\Adapters\Fixtures\RecordScoreJob`)},
		Transport: fakeWorker(func(req *http.Request) (*http.Response, error) {
			if strings.Contains(req.URL.Path, "/trace/") && req.Header.Get("traceparent") != "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01" {
				t.Errorf("child context lost traceparent: %s", req.Header.Get("traceparent"))
			}
			response := &http.Response{StatusCode: 200, Header: http.Header{}}
			body := `{"result":2}`
			if strings.Contains(req.URL.Path, "/missing/") {
				response.StatusCode = 404
				body = `{"error":{"code":"unknown_atom_type","message":"unknown","retryable":false}}`
			}
			response.Body = io.NopCloser(strings.NewReader(body))
			return response, nil
		}),
	}
	log := new(jobLog)
	app, err := laravel.New(laravel.Options{Env: config.NewEnv(settings), Drivers: []db.Driver{sqlite.Driver}, Packages: []laravel.Package{p}, Services: func(*config.Env, *laravel.App) any { return log }, Routes: laravel.Routes{Bare: func(route *routing.Router, _ *config.Config) {
		route.Get("/count/{id}", func(r *web.Request) *web.Response {
			ctx, cancel := context.WithCancel(r)
			defer cancel()
			value, err := client.Invoke[int64](ctx, From(ctx), "Counter", r.PathValue("id"), "increment", 2)
			if err != nil {
				return web.Text(err.Error()).WithStatus(422)
			}
			return web.JSON(value)
		})
	}}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { app.Close() })
	return app, log
}

func signed(t *testing.T, secret string, body []byte, ts int64, nonce, kind string) *http.Request {
	t.Helper()
	root, err := base64.StdEncoding.DecodeString(secret)
	if err != nil {
		t.Fatal(err)
	}
	key, err := hkdf.Key(sha256.New, root, nil, "atoms/callback/v1", 32)
	if err != nil {
		t.Fatal(err)
	}
	timestamp := strconv.FormatInt(ts, 10)
	mac := hmac.New(sha256.New, key)
	fmt.Fprintf(mac, "v1\n%s\n%s\n", timestamp, nonce)
	mac.Write(body)
	req := httptest.NewRequest("POST", "/receiver/custom-path", bytes.NewReader(body))
	req.Header.Set("X-Atoms-Kind", kind)
	req.Header.Set("X-Atoms-Nonce", nonce)
	req.Header.Set("X-Atoms-Timestamp", timestamp)
	req.Header.Set("X-Atoms-Signature", base64.StdEncoding.EncodeToString(mac.Sum(nil)))
	return req
}

func TestFrameworkRouteInvocationAndCallbacks(t *testing.T) {
	app, log := fixtureApp(t, nil)
	for id, want := range map[string]int{"ok": 200, "missing": 422, "trace": 200} {
		rr := httptest.NewRecorder()
		req := httptest.NewRequest("GET", "/count/"+id, nil)
		req.Header.Set("traceparent", "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
		app.ServeHTTP(rr, req)
		if rr.Code != want || id == "ok" && rr.Body.String() != "2" || id == "missing" && !strings.Contains(rr.Body.String(), "ATOMS-E060") {
			t.Fatal(rr.Code, rr.Body)
		}
	}
	job := []byte(`{"job":"Atoms\\Tests\\Integration\\Adapters\\Fixtures\\RecordScoreJob","args":{"playerId":"a","score":7}}`)
	for i, code := range []int{200, 401} {
		req := signed(t, fixturePrevious, job, time.Now().Unix(), "old-key", "job")
		rr := httptest.NewRecorder()
		app.ServeHTTP(rr, req)
		if rr.Code != code || rr.Header().Get("Set-Cookie") != "" || log.count.Load() != 1 {
			t.Fatalf("%d: %d %s", i, rr.Code, rr.Body)
		}
	}
}

func TestMissingNonceStoreFailsClosed(t *testing.T) {
	app, _ := fixtureApp(t, map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": ""})
	req := signed(t, fixtureRoot, []byte("{}"), time.Now().Unix(), "new", "methods")
	rr := httptest.NewRecorder()
	app.ServeHTTP(rr, req)
	if rr.Code != 503 || !strings.Contains(rr.Body.String(), "ATOMS-E111") {
		t.Fatal(rr.Code, rr.Body)
	}
}

func TestSharedPHPCallbackCorpus(t *testing.T) {
	if os.Getenv("ATOMS_CALLBACK_CORPUS") != "1" {
		t.Skip("set ATOMS_CALLBACK_CORPUS=1 after composer install in the checkout")
	}
	app, _ := fixtureApp(t, nil)
	server := httptest.NewServer(app)
	defer server.Close()
	cmd := exec.Command("php", "../../rust/callbacks/tests/corpus.php", server.URL)
	cmd.Env = append(os.Environ(), "ATOMS_SHARED_SECRET="+fixtureRoot)
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("%s: %v", out, err)
	}
	t.Log(string(out))
}

func TestDatabaseNonceSharedAcrossApplications(t *testing.T) {
	env := map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": "database", "DATABASE_URL": "sqlite:" + filepath.Join(t.TempDir(), "app.sqlite")}
	a, _ := fixtureApp(t, env)
	if err := a.Call(context.Background(), console.New(nil, io.Discard, io.Discard), "migrate", "--force"); err != nil {
		t.Fatal(err)
	}
	b, _ := fixtureApp(t, env)
	body := []byte(`{"atom":{"type":"GameRoom","id":"i"},"method":"add","args":[1,2]}`)
	results := make(chan int, 2)
	for _, app := range []*laravel.App{a, b} {
		req := signed(t, fixtureRoot, body, time.Now().Unix(), "shared-nonce", "methods")
		go func() { rr := httptest.NewRecorder(); app.ServeHTTP(rr, req); results <- rr.Code }()
	}
	first, second := <-results, <-results
	if !(first == 200 && second == 401 || second == 200 && first == 401) {
		t.Fatalf("expected one success and one replay, got %d and %d", first, second)
	}
}

func TestCallbackErrorContracts(t *testing.T) {
	tests := []struct {
		name       string
		settings   map[string]string
		kind, body string
		status     int
		code       string
	}{
		{"memory sqlite", map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": "database", "DATABASE_URL": "sqlite::memory:"}, "methods", "{}", 503, "ATOMS-E111"},
		{"missing table", map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": "database", "DATABASE_URL": "sqlite:" + filepath.Join(t.TempDir(), "app.sqlite")}, "methods", "{}", 503, "ATOMS-E112"},
		{"missing db connection", map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": "database", "ATOMS_CALLBACK_NONCE_DB_CONNECTION": "missing"}, "methods", "{}", 503, "ATOMS-E111"},
		{"missing redis connection", map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": "redis", "ATOMS_CALLBACK_NONCE_REDIS_CONNECTION": "missing"}, "methods", "{}", 503, "ATOMS-E111"},
		{"short retention", map[string]string{"ATOMS_CALLBACK_NONCE_RETENTION_SECONDS": "12"}, "job", "{}", 503, "ATOMS-E111"},
		{"invalid retention", map[string]string{"ATOMS_CALLBACK_NONCE_RETENTION_SECONDS": "bad"}, "job", "{}", 503, "ATOMS-E111"},
		{"invalid window", map[string]string{"ATOMS_CALLBACK_TIMESTAMP_WINDOW": "bad"}, "job", "{}", 503, "ATOMS-E111"},
		{"body limit", map[string]string{"ATOMS_CALLBACK_MAX_BODY_BYTES": "1"}, "methods", "{}", 413, "invalid_request"},
		{"array methods", nil, "methods", "[]", 422, "ATOMS-E066"},
		{"scalar job", nil, "job", "true", 422, "ATOMS-E033"},
		{"bad JSON", nil, "methods", "{", 400, "ATOMS-E064"},
		{"handler panic", nil, "methods", `{"atom":{"type":"GameRoom"},"method":"panic"}`, 500, "internal"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			app, _ := fixtureApp(t, tc.settings)
			req := signed(t, fixtureRoot, []byte(tc.body), time.Now().Unix(), "abc", tc.kind)
			rr := httptest.NewRecorder()
			app.ServeHTTP(rr, req)
			var frame struct{ Error struct{ Code string } }
			if err := json.Unmarshal(rr.Body.Bytes(), &frame); err != nil || rr.Code != tc.status || frame.Error.Code != tc.code {
				t.Fatalf("%d %s", rr.Code, rr.Body)
			}
		})
	}
	app, _ := fixtureApp(t, nil)
	rr := httptest.NewRecorder()
	app.ServeHTTP(rr, httptest.NewRequest("GET", "/receiver/custom-path", nil))
	if rr.Code != 405 {
		t.Fatalf("GET callback: %d", rr.Code)
	}
}

func TestNonceClaimsOnlyRemoveMatchingExpiredRows(t *testing.T) {
	app, _ := fixtureApp(t, map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": "database", "DATABASE_URL": "sqlite:" + filepath.Join(t.TempDir(), "app.sqlite")})
	if err := app.Call(t.Context(), console.New(nil, io.Discard, io.Discard), "migrate", "--force"); err != nil {
		t.Fatal(err)
	}
	ctx := app.Context(t.Context())
	n := &nonces{driver: "database", namespace: "go-test", ttl: 2}
	claim := func(key string, now int64, want bool) {
		t.Helper()
		ok, err := n.claim(ctx, key, now)
		if err != nil || ok != want {
			t.Fatal(key, ok, err)
		}
	}
	claim("a", 10, true)
	claim("a", 12, false)
	claim("b", 13, true)
	var count int
	err := db.From(ctx).QueryRowContext(ctx, "SELECT COUNT(*) FROM atoms_callback_nonces").Scan(&count)
	if err != nil || count != 2 {
		t.Fatal(count, err)
	}
	claim("a", 13, true)
	if _, err := db.Exec(ctx, "CREATE TRIGGER refuse_row BEFORE INSERT ON atoms_callback_nonces BEGIN SELECT RAISE(IGNORE); END"); err != nil {
		t.Fatal(err)
	}
	if _, err := n.claim(ctx, "refused", 14); err == nil {
		t.Fatal("silent insert reported success or replay")
	}
	if err := app.Call(t.Context(), console.New(nil, io.Discard, io.Discard), "atoms:nonces:prune"); err != nil {
		t.Fatal(err)
	}
	if err := db.From(ctx).QueryRowContext(ctx, "SELECT COUNT(*) FROM atoms_callback_nonces").Scan(&count); err != nil || count != 0 {
		t.Fatal(count, err)
	}
}

func TestMemoryNonceStoreCapacityAndExpiry(t *testing.T) {
	n := &nonces{driver: "memory", ttl: 2, memory: make(map[string]*list.Element)}
	for i := 0; i <= memoryNonceLimit; i++ {
		if !n.claimMemory(strconv.Itoa(i), 1) {
			t.Fatal(i)
		}
	}
	if len(n.memory) != memoryNonceLimit || n.order.Len() != memoryNonceLimit || n.claimMemory("1", 3) || !n.claimMemory("1", 4) || !n.claimMemory("0", 4) {
		t.Fatal("memory capacity or expiration")
	}
}

func TestRedisCommandFailureIsUnavailable(t *testing.T) {
	app, _ := fixtureApp(t, map[string]string{"ATOMS_CALLBACK_NONCE_DRIVER": "redis"})
	ctx := app.Context(t.Context())
	redis.Manager(ctx).Add("default", config.RedisConnection{URL: "unix://" + filepath.Join(t.TempDir(), "absent.sock") + "?max_retries=-1"})
	req := signed(t, fixtureRoot, []byte("{}"), time.Now().Unix(), "redis", "job")
	rr := httptest.NewRecorder()
	app.ServeHTTP(rr, req)
	if rr.Code != 503 || !strings.Contains(rr.Body.String(), "ATOMS-E112") {
		t.Fatal(rr.Code, rr.Body)
	}
}

func TestCallbackPathValidation(t *testing.T) {
	for _, bad := range []string{"/callback/", "/callback with space", "/a/../callback", "/call\tback", "/call%zz", "/"} {
		if validCallbackPath(bad) {
			t.Fatalf("accepted %q", bad)
		}
	}
	if !validCallbackPath("/api/atoms/callback") {
		t.Fatal("valid path rejected")
	}
}

func TestNonceClaimSurvivesAppTransactionRollback(t *testing.T) {
	dir := t.TempDir()
	app, err := laravel.New(laravel.Options{
		Env: config.NewEnv(map[string]string{
			"APP_ENV": "testing", "APP_KEY": "base64:" + fixtureRoot, "ATOMS_ENDPOINT": "http://worker.test", "ATOMS_SHARED_SECRET": fixtureRoot,
			"DATABASE_URL":                "sqlite:" + filepath.Join(dir, "app.sqlite"),
			"ATOMS_CALLBACK_NONCE_DRIVER": "database", "ATOMS_CALLBACK_NONCE_NAMESPACE": "test", "ATOMS_CALLBACK_NONCE_DB_CONNECTION": "nonces",
		}),
		Configure: func(cfg *config.Config, _ *config.Env) {
			cfg.Database.Connections = map[string]config.Connection{"nonces": {URL: "sqlite:" + filepath.Join(dir, "nonces.sqlite")}}
		},
		Drivers: []db.Driver{sqlite.Driver}, Packages: []laravel.Package{Package{}},
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { app.Close() })
	if err := app.Call(t.Context(), console.New(nil, io.Discard, io.Discard), "migrate", "--force"); err != nil {
		t.Fatal(err)
	}
	ctx := app.Context(t.Context())
	n := &nonces{driver: "database", namespace: "test", connection: "nonces", ttl: 661}
	rollback := errors.New("rollback")
	err = db.Transaction(ctx, func(tx context.Context) error {
		if !db.InTransaction(tx) {
			t.Fatal("expected app transaction")
		}
		// SQLite holds an immediate write lock on the application database.
		// Check the default store detaches from its transaction, then use the
		// independent nonce database to exercise a write during that lock.
		defaultStore := &nonces{}
		detached, err := defaultStore.databaseContext(tx)
		if err != nil {
			return err
		}
		if db.InTransaction(detached) {
			t.Fatal("nonce claim still bound to app transaction")
		}
		claimed, err := n.claim(tx, "outside", 100)
		if err != nil {
			return err
		}
		if !claimed {
			t.Fatal("first nonce refused")
		}
		return rollback
	})
	if !errors.Is(err, rollback) {
		t.Fatal(err)
	}
	if claimed, err := n.claim(ctx, "outside", 101); err != nil || claimed {
		t.Fatal(claimed, err)
	}
}
