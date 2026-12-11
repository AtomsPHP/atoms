package main

import (
	"errors"
	"net/http"
	"strconv"

	"example.com/atoms-counter/atoms/counter/handle"
	"github.com/AtomsPHP/atoms/go/client"
	laravelatoms "github.com/AtomsPHP/atoms/go/laravel"
	laravel "go.laravel.com"
	"go.laravel.com/config"
	"go.laravel.com/routing"
	"go.laravel.com/web"
)

func main() {
	laravel.Run(laravel.Options{Packages: []laravel.Package{laravelatoms.Package{}}, Routes: laravel.Routes{Bare: routes, Health: "/up"}})
}
func routes(route *routing.Router, _ *config.Config) {
	route.Post("/counters/{id}/{by}", func(r *web.Request) *web.Response {
		by, err := strconv.ParseInt(r.PathValue("by"), 10, 64)
		if err != nil {
			return web.Abort(http.StatusBadRequest)
		}
		counter := handle.NewGoCounter(r, laravelatoms.From(r), r.PathValue("id"))
		value, err := counter.Increment(by)
		if err != nil {
			var remote *client.Error
			if errors.As(err, &remote) && remote.Status >= 400 {
				return web.JSON(map[string]string{"code": remote.Code}).WithStatus(remote.Status)
			}
			return web.Fail(err)
		}
		return web.JSON(map[string]int64{"value": value})
	})
}
