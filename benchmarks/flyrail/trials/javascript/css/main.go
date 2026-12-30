// Native in-memory CSS benchmark, called by ../css.mjs. Excludes stdin and JSON serialization.
package main

import (
	"encoding/json"
	"io"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/joelmoss/esbuild-internal/api"
)

func main() {
	source, err := io.ReadAll(os.Stdin)
	if err != nil {
		panic(err)
	}
	text := string(source)
	count, err := strconv.Atoi(os.Args[3])
	if err != nil {
		panic(err)
	}
	opts := api.TransformOptions{Sourcefile: os.Args[1], Loader: api.LoaderCSS, Target: api.ESNext, MinifyWhitespace: true}
	if strings.HasSuffix(opts.Sourcefile, ".module.css") {
		opts.Loader = api.LoaderLocalCSS
	}
	if os.Args[2] == "maps" {
		opts.Sourcemap = api.SourceMapExternal
	}
	transform := func() api.TransformResult {
		result := api.Transform(text, opts)
		if len(result.Errors) != 0 {
			panic(result.Errors[0].Text)
		}
		if len(result.Warnings) != 0 {
			panic(result.Warnings[0].Text)
		}
		return result
	}
	for range 3 {
		transform()
	}
	result := transform()
	start := time.Now()
	for range count {
		transform()
	}
	elapsed := time.Since(start)
	if err := json.NewEncoder(os.Stdout).Encode(map[string]any{"css": string(result.Code), "map": string(result.Map), "ns": elapsed.Nanoseconds()}); err != nil {
		panic(err)
	}
}
