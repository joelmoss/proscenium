package main

import (
	"fmt"
	"path/filepath"
	"time"

	"github.com/joelmoss/esbuild-internal/api"
)

// The emit trial prints each file as standalone ESM through esbuild's public Transform call. Imports
// are left alone, and `readable` and `compact` differ only in whitespace and identifier mangling.
func emit(inputs []input, iterations int, mode string) (any, error) {
	if mode == "differential" && iterations == 0 {
		type outcome struct {
			Readable string `json:"readable"`
			Error    string `json:"error,omitempty"`
		}
		results := make([]outcome, len(inputs))
		for i, in := range inputs {
			code, err := transform(in.Source, emitOptions(in.Path, false))
			if err != nil {
				results[i].Error = err.Error()
			} else {
				results[i].Readable = string(code)
			}
		}
		return results, nil
	}
	if mode != "readable" && mode != "compact" {
		return nil, fmt.Errorf("invalid mode %q", mode)
	}
	options := make([]api.TransformOptions, len(inputs))
	for i, in := range inputs {
		options[i] = emitOptions(in.Path, mode == "compact")
	}

	if iterations == 0 {
		outputs := make([]string, len(inputs))
		for i, in := range inputs {
			code, err := transform(in.Source, options[i])
			if err != nil {
				return nil, err
			}
			outputs[i] = string(code)
		}
		return outputs, nil
	}

	for range warmPasses {
		if _, err := emitPass(inputs, options); err != nil {
			return nil, err
		}
	}
	count := 0
	start := time.Now()
	for range iterations {
		n, err := emitPass(inputs, options)
		if err != nil {
			return nil, err
		}
		count += n
	}
	return timing{NS: time.Since(start).Nanoseconds(), Count: count}, nil
}

func emitOptions(path string, compact bool) api.TransformOptions {
	loader := api.LoaderJS
	if filepath.Ext(path) == ".jsx" {
		loader = api.LoaderJSX
	}
	return api.TransformOptions{
		Sourcefile:        path,
		Loader:            loader,
		Target:            api.ESNext,
		Format:            api.FormatESModule,
		Charset:           api.CharsetUTF8,
		TreeShaking:       api.TreeShakingFalse,
		JSX:               api.JSXAutomatic,
		JSXImportSource:   "react",
		MinifyWhitespace:  compact,
		MinifyIdentifiers: compact,
	}
}

func emitPass(inputs []input, options []api.TransformOptions) (int, error) {
	count := 0
	for i := range inputs {
		code, err := transform(inputs[i].Source, options[i])
		if err != nil {
			return 0, err
		}
		count += len(code)
	}
	return count, nil
}

func transform(source string, options api.TransformOptions) ([]byte, error) {
	result := api.Transform(source, options)
	if len(result.Errors) == 0 {
		return result.Code, nil
	}
	msg := result.Errors[0]
	if at := msg.Location; at != nil {
		return nil, fmt.Errorf("%s:%d:%d: %s", options.Sourcefile, at.Line, at.Column, msg.Text)
	}
	return nil, fmt.Errorf("%s: %s", options.Sourcefile, msg.Text)
}
