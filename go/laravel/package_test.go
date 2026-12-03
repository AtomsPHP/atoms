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

	"github.com/AtomsPHP/atoms/go/client"
	laravel "go.laravel.com"
	"go.laravel.com/config"
	"go.laravel.com/console"
	"go.laravel.com/db"
	"go.laravel.com/db/sqlite"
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
	settings := map[string]string{"APP_ENV": "testing", "APP_KEY": "base64:" + fixtureRoot, "ATOMS_SHARED_SECRET": fixtureRoot, "ATOMS_SHARED_SECRET_PREVIOUS": fixturePrevious, "ATOMS_CALLBACK_PATH": "/receiver/custom-path", "ATOMS_CALLBACK_NONCE_DRIVER": "memory", "ATOMS_CALLBACK_NONCE_NAMESPACE": "go-fixture", "QUEUE_CONNECTION": "sync", "OTEL_SDK_DISABLED": "true"}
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
			"boom": func(context.Context, []json.RawMessage) (any, error) {
				return nil, errors.New("RuntimeException: boom")
			},
		}}},
		Jobs: []Job{QueueJob[scoreJob](`Atoms\Tests\Integration\Adapters\Fixtures\RecordScoreJob`)},
		Transport: fakeWorker(func(req *http.Request) (*http.Response, error) {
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
			value, err := client.Invoke[int64](r, From(r), "Counter", r.PathValue("id"), "increment", 2)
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
	for id, want := range map[string]int{"ok": 200, "missing": 422} {
		rr := httptest.NewRecorder()
		app.ServeHTTP(rr, httptest.NewRequest("GET", "/count/"+id, nil))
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
