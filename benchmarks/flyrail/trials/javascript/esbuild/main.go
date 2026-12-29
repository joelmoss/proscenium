// BENCHMARK ONLY: collects the literal imports of JavaScript and JSX with Proscenium's pinned esbuild
// fork, as a native baseline for the flyrail parser trials. It is not part of Proscenium.
//
// It calls esbuild's parser directly and reads its import records. Nothing is resolved, printed or
// bundled.
package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"time"

	"github.com/joelmoss/esbuild-internal/ast"
	"github.com/joelmoss/esbuild-internal/config"
	"github.com/joelmoss/esbuild-internal/js_parser"
	"github.com/joelmoss/esbuild-internal/logger"
)

const warmPasses = 3

type input struct {
	Path   string `json:"path"`
	Source string `json:"source"`
}

type edge struct {
	Kind string `json:"kind"`
	Path string `json:"path"`
}

type result struct {
	OK    bool   `json:"ok"`
	Edges []edge `json:"edges"`
	Error string `json:"error,omitempty"`
}

type timing struct {
	NS    int64 `json:"ns"`
	Count int   `json:"count"`
}

// Bundle mode makes esbuild treat require() as an import. Preserving JSX stops it importing a JSX
// runtime. Everything else, including tree shaking and minification, stays off.
var js = js_parser.OptionsFromConfig(&config.Options{Mode: config.ModeBundle})
var jsx = js_parser.OptionsFromConfig(&config.Options{
	Mode: config.ModeBundle,
	JSX:  config.JSXOptions{Parse: true, Preserve: true},
})

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func run() error {
	if len(os.Args) != 2 && len(os.Args) != 3 {
		return errors.New("usage: esbuild ITERATIONS [readable|compact|differential] < files.json")
	}
	iterations, err := strconv.Atoi(os.Args[1])
	if err != nil || iterations < 0 {
		return fmt.Errorf("invalid iterations %q", os.Args[1])
	}

	var inputs []input
	if err := json.NewDecoder(os.Stdin).Decode(&inputs); err != nil {
		return fmt.Errorf("reading files: %w", err)
	}
	if len(os.Args) == 3 {
		output, err := emit(inputs, iterations, os.Args[2])
		if err != nil {
			return err
		}
		return json.NewEncoder(os.Stdout).Encode(output)
	}
	sources := make([]logger.Source, len(inputs))
	for i, in := range inputs {
		sources[i] = logger.Source{
			Index:       uint32(i + 1), // Zero is esbuild's own runtime.
			KeyPath:     logger.Path{Text: in.Path, Namespace: "file"},
			PrettyPaths: logger.PrettyPaths{Abs: in.Path, Rel: in.Path},
			Contents:    in.Source,
		}
	}

	var output any
	if iterations == 0 {
		output = inspect(sources)
	} else if output, err = measure(sources, iterations); err != nil {
		return err
	}
	return json.NewEncoder(os.Stdout).Encode(output)
}

// The driver compares multisets. esbuild records static imports and calls in separate passes.
func inspect(sources []logger.Source) []result {
	results := make([]result, len(sources))
	for i := range sources {
		records, err := parse(&sources[i])
		if err != nil {
			results[i] = result{Edges: []edge{}, Error: err.Error()}
			continue
		}
		results[i] = result{OK: true, Edges: collect(records)}
	}
	return results
}

func measure(sources []logger.Source, iterations int) (timing, error) {
	for range warmPasses {
		if _, err := pass(sources); err != nil {
			return timing{}, err
		}
	}

	count := 0
	start := time.Now()
	for range iterations {
		n, err := pass(sources)
		if err != nil {
			return timing{}, err
		}
		count += n
	}
	return timing{NS: time.Since(start).Nanoseconds(), Count: count}, nil
}

func pass(sources []logger.Source) (int, error) {
	count := 0
	for i := range sources {
		records, err := parse(&sources[i])
		if err != nil {
			return 0, err
		}
		count += len(collect(records))
	}
	return count, nil
}

func parse(source *logger.Source) ([]ast.ImportRecord, error) {
	log := logger.NewDeferLog(logger.DeferLogNoVerboseOrDebug, nil)
	options := js
	if filepath.Ext(source.KeyPath.Text) == ".jsx" {
		options = jsx
	}
	tree, ok := js_parser.Parse(log, *source, options)
	if ok && !log.HasErrors() {
		return tree.ImportRecords, nil
	}
	for _, msg := range log.Done() {
		if msg.Kind != logger.Error {
			continue
		}
		if at := msg.Data.Location; at != nil {
			return nil, fmt.Errorf("%s:%d:%d: %s", source.KeyPath.Text, at.Line, at.Column, msg.Data.Text)
		}
		return nil, fmt.Errorf("%s: %s", source.KeyPath.Text, msg.Data.Text)
	}
	return nil, fmt.Errorf("%s: cannot be parsed", source.KeyPath.Text)
}

func collect(records []ast.ImportRecord) []edge {
	edges := make([]edge, 0, len(records))
	for i := range records {
		record := &records[i]
		// Imports that esbuild adds itself have no string in the source, or are glob patterns.
		if record.Range.Len == 0 || record.GlobPattern != nil || record.Flags.Has(ast.IsUnused) {
			continue
		}

		var kind string
		switch record.Kind {
		case ast.ImportStmt:
			kind = "static"
		case ast.ImportDynamic:
			kind = "dynamic"
		case ast.ImportRequire:
			kind = "require"
		default:
			continue
		}
		edges = append(edges, edge{Kind: kind, Path: record.Path.Text})
	}
	return edges
}
