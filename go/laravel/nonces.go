package laravelatoms

import (
	"container/list"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"math"
	"strconv"
	"strings"
	"sync"
	"time"

	laravel "go.laravel.com"
	"go.laravel.com/config"
	"go.laravel.com/console"
	"go.laravel.com/db"
	"go.laravel.com/redis"
	"go.laravel.com/schema"
)

type nonces struct {
	driver, namespace, connection string
	ttl                           int64
	mu                            sync.Mutex
	memory                        map[string]*list.Element
	order                         list.List
}

// Numeric nonce configuration must fail closed on misspellings and overflow,
// including on 32-bit native targets.
func nonceSeconds(env *config.Env, key string, fallback int64) int64 {
	text, ok := env.Lookup(key)
	if !ok {
		return fallback
	}
	value, err := strconv.ParseInt(text, 10, 64)
	if err != nil {
		return -1
	}
	return value
}

func newNonces(app *laravel.Registrar, window int64) *nonces {
	env := app.Env()
	n := &nonces{driver: env.String("ATOMS_CALLBACK_NONCE_DRIVER", ""), namespace: env.String("ATOMS_CALLBACK_NONCE_NAMESPACE", "")}
	allowance := nonceSeconds(env, "ATOMS_CALLBACK_NONCE_CLOCK_ALLOWANCE_SECONDS", 60)
	if window < 0 || window > math.MaxInt32 || allowance < 0 || allowance > math.MaxInt32 {
		return n
	}
	minimum := 2*window + 1 + allowance
	ttl := nonceSeconds(env, "ATOMS_CALLBACK_NONCE_RETENTION_SECONDS", minimum)
	if ttl < minimum || ttl > math.MaxInt64/int64(time.Second) {
		return n
	}
	n.ttl = ttl
	switch n.driver {
	case "database":
		n.connection = env.String("ATOMS_CALLBACK_NONCE_DB_CONNECTION", "")
		if n.connection != "" {
			if _, ok := app.Config().Database.Connections[n.connection]; !ok {
				n.ttl = 0
				return n
			}
		}
		app.Commands(pruneNonces{store: n})
		app.Migrations(db.Migration{Name: "2026_12_02_000000_create_atoms_callback_nonces_table", Run: func(ctx context.Context) error {
			if n.connection != "" {
				ctx = db.Connection(ctx, n.connection)
			}
			return schema.Create(ctx, "atoms_callback_nonces", func(t *schema.Blueprint) {
				t.String("nonce_hash").Primary()
				t.BigInteger("expires_at").Index()
			})
		}})
	case "redis":
		n.connection = env.String("ATOMS_CALLBACK_NONCE_REDIS_CONNECTION", "default")
	case "memory":
		n.memory = make(map[string]*list.Element)
	}
	return n
}

var invalidStore = errors.New("invalid callback nonce store")

type memoryNonce struct {
	key     string
	expires int64
}

const memoryNonceLimit = 10000

// Explicit test memory uses bounded insertion order. Each claim touches only
// its own entry and, at capacity, the oldest entry.
func (n *nonces) claimMemory(key string, now int64) bool {
	n.mu.Lock()
	defer n.mu.Unlock()
	if elem := n.memory[key]; elem != nil {
		if elem.Value.(memoryNonce).expires >= now {
			return false
		}
		n.order.Remove(elem)
	} else if len(n.memory) >= memoryNonceLimit {
		oldest := n.order.Front()
		delete(n.memory, oldest.Value.(memoryNonce).key)
		n.order.Remove(oldest)
	}
	n.memory[key] = n.order.PushBack(memoryNonce{key, now + n.ttl})
	return true
}

func (n *nonces) databaseContext(ctx context.Context) (context.Context, error) {
	ctx = db.Outside(ctx)
	if n.connection != "" {
		ctx = db.Connection(ctx, n.connection)
	}
	pool := db.From(ctx)
	if pool == nil {
		return nil, invalidStore
	}
	if pool.Dialect() == db.SQLite {
		var file string
		if err := pool.QueryRowContext(ctx, "SELECT file FROM pragma_database_list WHERE name = 'main'").Scan(&file); err != nil {
			return nil, err
		}
		if file == "" {
			return nil, invalidStore
		}
	}
	return ctx, nil
}

type pruneNonces struct{ store *nonces }

func (pruneNonces) Name() string        { return "atoms:nonces:prune" }
func (pruneNonces) Description() string { return "Delete expired Atoms callback nonces" }
func (p pruneNonces) Run(ctx context.Context, out *console.Console) error {
	ctx, err := p.store.databaseContext(ctx)
	if err != nil {
		return err
	}
	rows, err := db.Table("atoms_callback_nonces").Where("expires_at", "<", time.Now().Unix()).Delete(ctx)
	if err == nil {
		out.Infof("Pruned %d expired callback nonces.", rows)
	}
	return err
}

func (n *nonces) claim(ctx context.Context, nonce string, now int64) (bool, error) {
	if n.ttl <= 0 || (n.driver != "memory" && (strings.TrimSpace(n.namespace) == "" || strings.ContainsRune(n.namespace, 0))) {
		return false, invalidStore
	}
	digest := sha256.Sum256([]byte(n.namespace + "\x00" + nonce))
	key := hex.EncodeToString(digest[:])
	switch n.driver {
	case "memory":
		return n.claimMemory(key, now), nil
	case "database":
		ctx, err := n.databaseContext(ctx)
		if err != nil {
			return false, err
		}
		if _, err := db.Table("atoms_callback_nonces").Where("nonce_hash", "=", key).Where("expires_at", "<", now).Delete(ctx); err != nil {
			return false, err
		}
		result, err := db.Exec(ctx, "INSERT INTO atoms_callback_nonces (nonce_hash, expires_at) VALUES (?, ?)", key, now+n.ttl)
		if db.IsUniqueViolation(err) {
			return false, nil
		}
		if err != nil {
			return false, err
		}
		rows, err := result.RowsAffected()
		if err != nil {
			return false, err
		}
		if rows != 1 {
			return false, errors.New("callback nonce was not recorded")
		}
		return true, nil
	case "redis":
		conns := redis.Manager(ctx)
		if conns == nil || strings.TrimSpace(n.connection) == "" {
			return false, invalidStore
		}
		c, err := conns.Client(n.connection)
		// Laravel validates connection settings here. The first command opens
		// the network connection, and dial/command failures propagate below.
		if err != nil {
			return false, invalidStore
		}
		return c.SetNX(ctx, "atoms:callback-nonce:"+key, "1", time.Duration(n.ttl)*time.Second).Result()
	default:
		return false, invalidStore
	}
}
