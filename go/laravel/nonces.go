package laravelatoms

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"math"
	"strings"
	"sync"
	"time"

	laravel "go.laravel.com"
	"go.laravel.com/db"
	"go.laravel.com/redis"
	"go.laravel.com/schema"
)

type nonces struct {
	driver, namespace, connection string
	ttl                           int64
	mu                            sync.Mutex
	memory                        map[string]int64
}

func newNonces(app *laravel.Registrar, window int64) *nonces {
	env := app.Env()
	n := &nonces{driver: env.String("ATOMS_CALLBACK_NONCE_DRIVER", ""), namespace: env.String("ATOMS_CALLBACK_NONCE_NAMESPACE", "")}
	allowance := int64(env.Int("ATOMS_CALLBACK_NONCE_CLOCK_ALLOWANCE_SECONDS", 60))
	if window < 0 || window > math.MaxInt32 || allowance < 0 || allowance > math.MaxInt32 {
		return n
	}
	minimum := 2*window + 1 + allowance
	ttl := int64(env.Int("ATOMS_CALLBACK_NONCE_RETENTION_SECONDS", int(minimum)))
	if ttl < minimum || ttl > math.MaxInt64/int64(time.Second) {
		return n
	}
	n.ttl = ttl
	switch n.driver {
	case "database":
		n.connection = env.String("ATOMS_CALLBACK_NONCE_DB_CONNECTION", "")
		app.Migrations(db.Migration{Name: "2026_12_02_000000_create_atoms_callback_nonces_table", Run: func(ctx context.Context) error {
			if n.connection != "" {
				ctx = db.Connection(ctx, n.connection)
			}
			return schema.Create(ctx, "atoms_callback_nonces", func(t *schema.Blueprint) {
				t.String("nonce_hash").Primary()
				t.BigInteger("expires_at").Index()
			})
		}})
		if n.connection != "" {
			if _, ok := app.Config().Database.Connections[n.connection]; !ok {
				n.ttl = 0
			}
		}
	case "redis":
		n.connection = env.String("ATOMS_CALLBACK_NONCE_REDIS_CONNECTION", "default")
	case "memory":
		n.memory = make(map[string]int64)
	}
	return n
}

var invalidStore = errors.New("invalid callback nonce store")

func (n *nonces) claim(ctx context.Context, nonce string, now int64) (bool, error) {
	if n.ttl <= 0 || (n.driver != "memory" && (strings.TrimSpace(n.namespace) == "" || strings.ContainsRune(n.namespace, 0))) {
		return false, invalidStore
	}
	digest := sha256.Sum256([]byte(n.namespace + "\x00" + nonce))
	key := hex.EncodeToString(digest[:])
	switch n.driver {
	case "memory":
		n.mu.Lock()
		defer n.mu.Unlock()
		for k, exp := range n.memory {
			if exp < now {
				delete(n.memory, k)
			}
		}
		if _, ok := n.memory[key]; ok {
			return false, nil
		}
		n.memory[key] = now + n.ttl
		return true, nil
	case "database":
		ctx = db.Outside(ctx)
		if n.connection != "" {
			ctx = db.Connection(ctx, n.connection)
		}
		pool := db.From(ctx)
		if pool == nil {
			return false, invalidStore
		}
		if pool.Dialect() == db.SQLite {
			var file string
			if err := pool.QueryRowContext(ctx, "SELECT file FROM pragma_database_list WHERE name = 'main'").Scan(&file); err != nil {
				return false, err
			}
			if file == "" {
				return false, invalidStore
			}
		}
		if _, err := db.Table("atoms_callback_nonces").Where("expires_at", "<", now).Delete(ctx); err != nil {
			return false, err
		}
		rows, err := db.Table("atoms_callback_nonces").InsertOrIgnore(ctx, db.Values{"nonce_hash": key, "expires_at": now + n.ttl})
		return rows == 1, err
	case "redis":
		c, err := redis.From(ctx).Client(n.connection)
		if err != nil {
			return false, invalidStore
		}
		return c.SetNX(ctx, "atoms:callback-nonce:"+key, "1", time.Duration(n.ttl)*time.Second).Result()
	default:
		return false, invalidStore
	}
}
