package proscenium_test

import (
	"encoding/json"
	"fmt"
	b "joelmoss/proscenium/internal/builder"
	"joelmoss/proscenium/internal/types"
	"joelmoss/proscenium/internal/utils"
	. "joelmoss/proscenium/test/support"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	. "github.com/onsi/ginkgo/v2"
	. "github.com/onsi/gomega"
)

// The first error of a failed build, decoded from the JSON the builder returns.
func firstBuildError(result string) (pluginName string, text string) {
	var e struct{ PluginName, Text string }
	_ = json.NewDecoder(strings.NewReader(result)).Decode(&e)

	return e.PluginName, e.Text
}

var _ = Describe("BuildToString", func() {
	Describe("source maps", func() {
		EntryPoint("lib/foo.js.map", func() {
			AssertCode(`"sources": ["../../../lib/foo.js"]`)
			AssertCode(`"sources": ["../../../lib/foo.js"]`, Unbundle)
		})

		EntryPoint("lib/foo.js", func() {
			AssertCode("//# sourceMappingURL=foo.js.map")
			AssertCode("//# sourceMappingURL=foo.js.map", Unbundle)
		})

		EntryPoint("lib/foo.css", func() {
			AssertCode("/*# sourceMappingURL=foo.css.map */")
			AssertCode("/*# sourceMappingURL=foo.css.map */", Unbundle)
		})

		// Inlining is what lets one build hand back code and map together. Asking for the map
		// separately is a second complete build of the same module.
		Describe("inlined", func() {
			BeforeEach(func() {
				testConfig.SourcemapInline = true
			})

			It("embeds the map in the code", func() {
				_, result, _ := b.BuildToString("lib/foo.js", testConfig)

				Expect(result).To(ContainSubstring("//# sourceMappingURL=data:application/json;base64,"))
				Expect(result).NotTo(ContainSubstring("sourceMappingURL=foo.js.map"))
			})

			It("embeds the map in CSS too", func() {
				_, result, _ := b.BuildToString("lib/foo.css", testConfig)

				Expect(result).To(ContainSubstring("sourceMappingURL=data:application/json;base64,"))
				Expect(result).NotTo(ContainSubstring("sourceMappingURL=foo.css.map"))
			})

			It("refuses a request for the map on its own", func() {
				success, result, _ := b.BuildToString("lib/foo.js.map", testConfig)

				Expect(success).To(BeFalse())
				Expect(result).To(ContainSubstring("Source maps are inlined"))
			})
		})
	})

	EntryPoint("lib/importing/rjs.js", func() {
		AssertCode(`import "/constants.rjs";`)
		AssertCode(`import "/constants.rjs";`, Unbundle)
	})

	EntryPoint("lib/importing/replacements.js", func() {
		AssertCode(`= Object.assign;`)
		AssertCode(`= Object.assign;`, Unbundle)
	})

	EntryPoint("lib/importing/application.js", func() {
		Describe("import '..'", func() {
			AssertCode(`console.log("/lib/index.js");`)
		})

		Describe("import '.'", func() {
			AssertCode(`console.log("/lib/importing/index.js");`)
		})

		Describe("import absolute path", func() {
			AssertCode(`console.log("/lib/importing/app/one.js");`)
			AssertCode(`import "/lib/importing/app/one.js";`, Unbundle)

			Describe("without extension", func() {
				AssertCode(`console.log("/lib/importing/app/two.js");`)
				AssertCode(`import "/lib/importing/app/two.js";`, Unbundle)
			})

			Describe("without filename", func() {
				AssertCode(`console.log("/lib/importing/app/index.js");`)
				AssertCode(`import "/lib/importing/app/index.js";`, Unbundle)
			})
		})

		Describe("import relative path", func() {
			AssertCode(`console.log("/lib/importing/app/three.js");`)
			AssertCode(`import "/lib/importing/app/three.js";`, Unbundle)

			Describe("without extension", func() {
				AssertCode(`console.log("/lib/importing/app/four.js");`)
				AssertCode(`import "/lib/importing/app/four.js";`, Unbundle)
			})

			Describe("without filename", func() {
				AssertCode(`console.log("/lib/importing/app/five/index.js");`)
				AssertCode(`import "/lib/importing/app/five/index.js";`, Unbundle)
			})
		})
	})

	// A bare "." and ".." are the importing directory's index and its parent's, never package names
	// (PROS-106). Unbundled, both used to go out as `/node_modules/.` and `/node_modules/..`. The
	// output is checked, not success alone: the wrong builds succeeded too.
	Describe("an app file importing bare '.' and '..'", func() {
		const entry = "lib/importing/application.js"

		// Quoted, so a `/node_modules/.pnpm/` path does not match.
		bareSpecifiers := []string{`"."`, `".."`, `"/node_modules/."`, `"/node_modules/.."`}

		contextModes := []struct {
			name  string
			setup func()
		}{
			{"without dependency contexts", func() {}},
			{"with dependency contexts", func() {
				testConfig.DependencyContexts = map[string]string{
					"gem_npm": utils.JoinFsPath(testConfig.RootPath, ".proscenium", "packages", "gem_npm"),
				}
			}},
		}

		for _, mode := range contextModes {
			When(mode.name, func() {
				BeforeEach(mode.setup)

				It("bundles each index module", func() {
					ok, code, _ := b.BuildToString(entry, testConfig)

					Expect(ok).To(BeTrue(), code)
					Expect(code).To(ContainCode(`console.log("/lib/index.js");`))
					Expect(code).To(ContainCode(`console.log("/lib/importing/index.js");`))
					for _, s := range bareSpecifiers {
						Expect(code).NotTo(ContainSubstring(s))
					}
				})

				It("imports each index module by its URL path when unbundling", func() {
					testConfig.Bundle = false
					ok, code, _ := b.BuildToString(entry, testConfig)

					Expect(ok).To(BeTrue(), code)
					Expect(code).To(ContainCode(`import "/lib/index.js";`))
					Expect(code).To(ContainCode(`import "/lib/importing/index.js";`))
					for _, s := range bareSpecifiers {
						Expect(code).NotTo(ContainSubstring(s))
					}
				})
			})
		}
	})

	EntryPoint("lib/importing/url.js", func() {
		AssertCode(`import "https://proscenium.test/foo.js";`)
		AssertCode(`import "https://proscenium.test/foo.js";`, Unbundle)
	})

	EntryPoint("lib/importing/package.js", func() {
		Describe("import absolute path", func() {
			AssertCode(`console.log("pkg/one.js");`)
			AssertCode(`import "/node_modules/pkg/one.js";`, Unbundle)

			Describe("without extension", func() {
				AssertCode(`console.log("pkg/two.js");`)
				AssertCode(`import "/node_modules/pkg/two.js";`, Unbundle)
			})

			Describe("without filename", func() {
				AssertCode(`console.log("pkg/index.js");`)
				AssertCode(`import "/node_modules/pkg/index.js";`, Unbundle)
			})
		})

		Describe("import pkg dependency", func() {
			AssertCode(`console.log("pkg_dep/index.js");`)
		})

		Describe("import app dependency", func() {
			AssertCode(`console.log("pnpm-file/one.js");`)
			AssertCode(`console.log("pnpm-file-ext/one.js");`)
			AssertCode(`console.log("pnpm-link/one.js");`)
			AssertCode(`console.log("pnpm-link-ext/one.js");`)
		})

		Describe("import app path", func() {
			AssertCode(`console.log("/lib/importing/app/one.js");`)
		})
	})

	EntryPoint("pkg/dependency", func() {
		AssertCode(`console.log("pkg_dep/index.js");`)
		AssertCode(`import "/node_modules/.pnpm/pkg@git+https+++git@gist.github.com`, Unbundle)
	})

	EntryPoint("lib/importing/pnpm_link.js", func() {
		Describe("import absolute path", func() {
			AssertCode(`console.log("pnpm-link/one.js");`)
			AssertCode(`import "/node_modules/pnpm-link/one.js";`, Unbundle)

			Describe("without extension", func() {
				AssertCode(`console.log("pnpm-link/two.js");`)
				AssertCode(`import "/node_modules/pnpm-link/two.js";`, Unbundle)
			})

			Describe("without filename", func() {
				AssertCode(`console.log("pnpm-link/three/index.js");`)
				AssertCode(`import "/node_modules/pnpm-link/three/index.js";`, Unbundle)
			})
		})
	})

	EntryPoint("lib/importing/pnpm_link_external.js", func() {
		Describe("import absolute path", func() {
			AssertCode(`console.log("pnpm-link-ext/one.js");`)
			AssertCode(`import "/node_modules/pnpm-link-ext/one.js";`, Unbundle)

			Describe("without extension", func() {
				AssertCode(`console.log("pnpm-link-ext/two.js");`)
				AssertCode(`import "/node_modules/pnpm-link-ext/two.js";`, Unbundle)
			})

			Describe("without filename", func() {
				AssertCode(`console.log("pnpm-link-ext/three/index.js");`)
				AssertCode(`import "/node_modules/pnpm-link-ext/three/index.js";`, Unbundle)
			})
		})
	})

	EntryPoint("lib/importing/pnpm_file.js", func() {
		Describe("import absolute path", func() {
			AssertCode(`console.log("pnpm-file/one.js");`)
			AssertCode(`import "/node_modules/pnpm-file/one.js";`, Unbundle)

			Describe("without extension", func() {
				AssertCode(`console.log("pnpm-file/two.js");`)
				AssertCode(`import "/node_modules/pnpm-file/two.js";`, Unbundle)
			})

			Describe("without filename", func() {
				AssertCode(`console.log("pnpm-file/three/index.js");`)
				AssertCode(`import "/node_modules/pnpm-file/three/index.js";`, Unbundle)
			})
		})

		Describe("import pkg dependency", func() {
			AssertCode(`console.log("pkg_dep/index.js");`)
			AssertCode(`import "/node_modules/pnpm-file/dependency.js";`, Unbundle)
		})
	})

	EntryPoint("lib/importing/pnpm_file_external.js", func() {
		Describe("import absolute path", func() {
			AssertCode(`console.log("pnpm-file-ext/one.js");`)
			AssertCode(`import "/node_modules/pnpm-file-ext/one.js";`, Unbundle)

			Describe("without extension", func() {
				AssertCode(`console.log("pnpm-file-ext/two.js");`)
				AssertCode(`import "/node_modules/pnpm-file-ext/two.js";`, Unbundle)
			})

			Describe("without filename", func() {
				AssertCode(`console.log("pnpm-file-ext/three/index.js");`)
				AssertCode(`import "/node_modules/pnpm-file-ext/three/index.js";`, Unbundle)
			})
		})

		Describe("import pkg dependency", func() {
			AssertCode(`console.log("pkg_dep/index.js");`)
			AssertCode(`import "/node_modules/pnpm-file-ext/dependency.js";`, Unbundle)
		})
	})

	Describe("aliases", func() {
		EntryPoint("lib/aliases/absolute_paths.js", func() {
			Describe("to unbundle: prefix", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{
						"/lib/foo2.js": "unbundle:/lib/foo3.js",
					}
				})

				AssertCode(`import foo from "/lib/foo3.js";`)
				AssertCode(`import foo from "/lib/foo3.js";`, Unbundle)
			})

			Describe("to absolute path", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{
						"/lib/foo2.js": "/lib/foo3.js",
					}
				})

				AssertCode(`console.log("/lib/foo3.js");`)
				AssertCode(`import foo from "/lib/foo3.js";`, Unbundle)
			})
		})

		EntryPoint("lib/aliases/relative_paths.js", func() {
			Describe("to unbundle: prefix", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{
						"/lib/foo2.js": "unbundle:/lib/foo3.js",
					}
				})

				AssertCode(`import "/lib/foo3.js";`)
				AssertCode(`import "/lib/foo3.js";`, Unbundle)
			})

			Describe("to absolute path", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{
						"/lib/foo2.js": "/lib/foo3.js",
					}
				})

				AssertCode(`console.log("/lib/foo3.js");`)
				AssertCode(`import "/lib/foo3.js";`, Unbundle)
			})
		})

		EntryPoint("lib/aliases/bare.js", func() {
			Describe("bare to unbundle: prefix", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{
						"bare": "unbundle:/lib/foo.js",
					}
				})

				AssertCode(`import foo from "/lib/foo.js";`)
				AssertCode(`import foo from "/lib/foo.js";`, Unbundle)
			})

			Describe("bare to absolute path", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{
						"bare": "/lib/foo4.js",
					}
				})

				AssertCode(`console.log("/lib/foo4.js");`)
				AssertCode(`import foo from "/lib/foo4.js";`, Unbundle)
			})

			// esbuild answers an external module with no namespace, as it does a module a
			// `browser` field disables; the alias must still reach it.
			Describe("bare to an external package", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{"bare": "external-target"}
					testConfig.External = []string{"external-target"}
				})

				AssertCode(`import foo from "external-target";`)
			})
		})

		// EntryPoint("lib/aliases/packages.js", func() {
		// 	Describe("catches all with package prefix", func() {
		// 		BeforeEach(func() {
		// 			testConfig.Aliases = map[string]string{
		// 				"pkg/*": "unbundle:pkg/*",
		// 			}
		// 		})

		// 		AssertCode(`import "/node_modules/@rubygems/gem2/lib/gem2/gem2.js";`)
		// 		AssertCode(`import "/node_modules/@rubygems/gem2/lib/gem2/gem2.js";`, Unbundle)
		// 	})
		// })

		EntryPoint("lib/aliases/url.js", func() {
			Describe("bare to url", func() {
				BeforeEach(func() {
					testConfig.Aliases = map[string]string{
						"msw": "https://esm.sh/msw@1.3.2?bundle&dev",
					}
				})

				AssertCode(`import "https://esm.sh/msw@1.3.2?bundle&dev";`)
				AssertCode(`import "https://esm.sh/msw@1.3.2?bundle&dev";`, Unbundle)
			})
		})

		EntryPoint("lib/aliases/rubygems.js", func() {
			Describe("bare to unbundle: prefix", func() {
				BeforeEach(func() {
					addGem("gem2", "external")

					testConfig.Aliases = map[string]string{
						"@rubygems/gem2": "unbundle:@rubygems/gem2/lib/gem2/gem2.js",
					}
				})

				AssertCode(`import "/node_modules/@rubygems/gem2/lib/gem2/gem2.js";`)
				AssertCode(`import "/node_modules/@rubygems/gem2/lib/gem2/gem2.js";`, Unbundle)
			})

			Describe("@rubygems scope", func() {
				BeforeEach(func() {
					addGem("gem2", "external")

					testConfig.Aliases = map[string]string{
						"@rubygems/gem2": "@rubygems/gem2/lib/gem2/gem2.js",
					}
				})

				AssertCode(`console.log("gem2");`)
				AssertCode(`import "/node_modules/@rubygems/gem2/lib/gem2/gem2.js";`, Unbundle)
			})
		})

		EntryPoint("lib/aliases/bare_to_rubygems.js", func() {
			Describe("bare module to @rubygems path", func() {
				BeforeEach(func() {
					addGem("gem2", "external")

					testConfig.Aliases = map[string]string{
						"my-gem-alias": "@rubygems/gem2/lib/gem2/console.js",
					}
				})

				AssertCode(`console.log("gem2");`)
				AssertCode(`import "/node_modules/@rubygems/gem2/lib/gem2/console.js";`, Unbundle)
			})
		})

		EntryPoint("lib/aliases/bare_to_rubygems.css", func() {
			Describe("bare module to @rubygems CSS path", func() {
				BeforeEach(func() {
					addGem("gem2", "external")

					testConfig.Aliases = map[string]string{
						"gem-blue-alias": "@rubygems/gem2/lib/gem2/blue.css",
					}
				})

				AssertCode(`external/gem2/lib/gem2/blue.css`)
				AssertCode(`@import "/node_modules/@rubygems/gem2/lib/gem2/blue.css";`, Unbundle)
			})
		})

		// The aliased route into @rubygems resolution used to be a hand-copied branch that had
		// drifted from the top-level handler. These are the three gaps it had; each one is a
		// behaviour an alias could not reach but a directly-written specifier could.
		Describe("to an @rubygems path, via the shared resolver", func() {
			BeforeEach(func() {
				addGem("gem2", "external")
			})

			It("treats an aliased gem css module imported from js as a css module", func() {
				testConfig.Aliases = map[string]string{
					"my-gem-alias": "@rubygems/gem2/lib/gem2/styles.module.css",
				}

				_, result, _ := b.BuildToString("lib/aliases/rubygems_css_module.js", testConfig)

				// `new Proxy` is the class-name object. Without `PluginData.ImportedFromJs` the css
				// plugin never builds one, and the import received nothing usable.
				Expect(result).To(ContainCode(`new Proxy`))
				Expect(result).To(ContainCode(`.foo_`))
			})

			It("resolves an aliased gem path that has no extension", func() {
				testConfig.Aliases = map[string]string{
					"my-gem-alias": "@rubygems/gem2/lib/gem2/gem2",
				}

				success, result, _ := b.BuildToString("lib/aliases/bare_to_rubygems.js", testConfig)

				// Previously esbuild was handed the unresolved specifier itself and failed the build
				// with `Plugin "bundler" returned a non-absolute path`. Now the extensionless path
				// goes through esbuild, which finds `gem2.js` and bundles it.
				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(`console.log("gem2");`))
			})

			It("honours the unbundle import attribute on an aliased gem path", func() {
				testConfig.Aliases = map[string]string{
					"my-gem-alias": "@rubygems/gem2/lib/gem2/console.js",
				}

				success, result, _ := b.BuildToString("lib/aliases/unbundle_attr.js", testConfig)

				// The attribute was not consumed, so esbuild rejected the build outright with
				// `Importing with the "unbundle" attribute is not supported`.
				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(
					`import "/node_modules/@rubygems/gem2/lib/gem2/console.js";`))
			})

			// `IsRubyGem` tested the scope without stripping the optional prefixes first, so this
			// alias failed the guard, skipped gem resolution altogether, and left the browser a
			// bare `@rubygems/...` specifier it cannot resolve.
			It("resolves an alias onto an unbundle-prefixed gem path", func() {
				testConfig.Aliases = map[string]string{
					"my-gem-alias": "unbundle:@rubygems/gem2/lib/gem2/console.js",
				}

				success, result, _ := b.BuildToString("lib/aliases/bare_to_rubygems.js", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(
					`import "/node_modules/@rubygems/gem2/lib/gem2/console.js";`))
			})

			// An alias whose target is itself aliased, onto a DIFFERENT gem. The gem used to be
			// resolved before the alias was applied, so the first gem's root was joined with the
			// second gem's suffix, and the build failed on a path belonging to neither:
			// `<gem2-root>/@rubygems/gem1/lib/gem1/gem1.js`.
			It("follows an alias chain onto another gem", func() {
				addGem("gem1", "dummy/vendor")
				testConfig.Aliases = map[string]string{
					"my-gem-alias":                       "@rubygems/gem2/lib/gem2/console.js",
					"@rubygems/gem2/lib/gem2/console.js": "@rubygems/gem1/lib/gem1/gem1.js",
				}

				success, result, _ := b.BuildToString("lib/aliases/bare_to_rubygems.js", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(`console.log("gem1");`))
			})

			// Same chain, with the unbundle attribute on the import. Re-reading the prefix after
			// the alias used to ASSIGN the flag rather than raise it, clearing the attribute the
			// importer had set - and esbuild then rejected the build for an attribute nothing
			// had consumed.
			It("keeps the unbundle attribute across an alias chain", func() {
				testConfig.Aliases = map[string]string{
					"my-gem-alias":                       "@rubygems/gem2/lib/gem2/console.js",
					"@rubygems/gem2/lib/gem2/console.js": "@rubygems/gem2/lib/gem2/gem2.js",
				}

				success, result, _ := b.BuildToString("lib/aliases/unbundle_attr.js", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(
					`import "/node_modules/@rubygems/gem2/lib/gem2/gem2.js";`))
			})
		})

		// The same alias-onto-another-gem cases when NOT bundling, which goes through a separate
		// plugin (bundless) with its own copy of the resolution. It resolved the gem BEFORE the
		// alias, so once an alias named a different gem, `gemName` and `gemPath` still described the
		// first one: an import got the URL `/node_modules/@rubygems/gem2@rubygems/gem1/...`, and the
		// request for an aliased URL joined gem2's root with gem1's path and then panicked when the
		// file was not there - which aborts the process that loaded the library.
		Describe("to an @rubygems path when unbundled, via an alias onto another gem", func() {
			BeforeEach(func() {
				addGem("gem2", "external")
				addGem("gem1", "dummy/vendor")
				testConfig.Bundle = false
			})

			It("imports the URL of the gem the alias names", func() {
				testConfig.Aliases = map[string]string{
					"@rubygems/gem2": "@rubygems/gem1/lib/gem1/gem1.js",
				}

				success, result, _ := b.BuildToString("lib/aliases/rubygems.js", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(
					`import "/node_modules/@rubygems/gem1/lib/gem1/gem1.js";`))
			})

			It("imports the URL of an alias target with a node_modules/ prefix", func() {
				testConfig.Aliases = map[string]string{
					"@rubygems/gem2": "node_modules/@rubygems/gem1/lib/gem1/gem1.js",
				}

				success, result, _ := b.BuildToString("lib/aliases/rubygems.js", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(
					`import "/node_modules/@rubygems/gem1/lib/gem1/gem1.js";`))
			})

			It("resolves an alias target that has no extension", func() {
				testConfig.Aliases = map[string]string{
					"@rubygems/gem2": "@rubygems/gem1/lib/gem1/gem1",
				}

				success, result, _ := b.BuildToString("lib/aliases/rubygems.js", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(
					`import "/node_modules/@rubygems/gem1/lib/gem1/gem1.js";`))
			})

			// Serving an entry whose path matches an alias must build the alias target's file.
			It("builds the file the alias names when the aliased URL is requested", func() {
				testConfig.Aliases = map[string]string{
					"@rubygems/gem2/lib/gem2/console.js": "@rubygems/gem1/lib/gem1/gem1.js",
				}

				success, result, _ := b.BuildToString(
					"node_modules/@rubygems/gem2/lib/gem2/console.js", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainCode(`console.log("gem1");`))
				// gem1 has another file that prints the same thing.
				Expect(result).To(ContainSubstring("rubygems:@rubygems/gem1/lib/gem1/gem1.js"))
			})

			// A CSS entry is not read by this plugin's loader, so it takes a different route.
			It("builds the css file the alias names when the aliased URL is requested", func() {
				testConfig.Aliases = map[string]string{
					"@rubygems/gem2/lib/gem2/blue.css": "@rubygems/gem1/table.css",
				}

				success, result, _ := b.BuildToString(
					"node_modules/@rubygems/gem2/lib/gem2/blue.css", testConfig)

				Expect(success).To(BeTrue(), result)
				Expect(result).To(ContainSubstring("rubygems:@rubygems/gem1/table.css"))
			})

			// The gem the rest of the resolution is built from comes from the aliased path, so an
			// alias has to name another gem. The old lookup read the second path segment of anything,
			// which gave the wrong URL for a target whose second segment happens to be a gem's name
			// (`lib/gem1/gem1.js` gave `.../@rubygems/gem1lib/gem1/gem1.js`), and blamed the Gemfile
			// for the rest (`could not resolve Ruby gem "lib"`).
			DescribeTable("fails the build, naming the alias, for a target that is not an @rubygems path",
				func(target string) {
					testConfig.Aliases = map[string]string{"@rubygems/gem2": target}

					success, result, _ := b.BuildToString("lib/aliases/rubygems.js", testConfig)

					Expect(success).To(BeFalse())
					plugin, text := firstBuildError(result)
					Expect(plugin).To(Equal("bundless"))
					Expect(text).To(Equal(fmt.Sprintf(
						"alias %q maps to %q, which is not an @rubygems path", "@rubygems/gem2", target)))
				},
				Entry("an app path", "/lib/foo.js"),
				Entry("a relative path", "./gem1.js"),
				Entry("a bare package", "lodash"),
				Entry("a URL", "https://esm.sh/x"),
				Entry("nothing", ""),
				Entry("an unbundled path", "unbundle:/lib/foo.js"),
				Entry("a path whose second segment names a gem", "lib/gem1/gem1.js"),
				Entry("a scoped package whose second segment names a gem", "@scope/gem1/x.js"),
			)

			// Whatever path ends up wrong, a missing file must fail the build, not the process. The
			// error has to come from the loader reading the file: a resolver error would also fail the
			// build, and so would a loader that swallowed the read error. It names the gem file by its
			// virtual path and never by where the gem is installed, because the build error is shown
			// to whoever asked for the file.
			It("fails the build, and does not panic, for a gem file that does not exist", func() {
				success, result, _ := b.BuildToString(
					"node_modules/@rubygems/gem2/lib/gem2/does_not_exist.js", testConfig)

				Expect(success).To(BeFalse())
				plugin, text := firstBuildError(result)
				Expect(plugin).To(Equal("bundless"))
				// The tail is the OS's own words for a missing file, and Windows uses different
				// ones ("The system cannot find the file specified."). What this spec is about is
				// the head: that the error names the gem file by its virtual path.
				Expect(text).To(HavePrefix(
					"could not read @rubygems/gem2/lib/gem2/does_not_exist.js: "))
				if runtime.GOOS != "windows" {
					Expect(text).To(HaveSuffix("no such file or directory"))
				}
				Expect(result).NotTo(ContainSubstring(testConfig.RubyGems["gem2"]))
			})
		})
	})

	EntryPoint("lib/env_vars.js", func() {
		Describe("proscenium.env.* variables", func() {
			AssertCode(`console.log("testtest");`)
			AssertCode(`console.log("testtest");`, Unbundle)
			AssertCode(`console.log((void 0).UNKNOWN);`)
			AssertCode(`console.log((void 0).UNKNOWN);`, Unbundle)
		})
	})

	// Reads every seeded and configured env define - RAILS_ENV, NODE_ENV, process.env.NODE_ENV and
	// a configured var - so dropping any one of them fails the spec rather than passing unseen.
	EntryPoint("lib/env_vars_all.js", func() {
		// The defaults used to be seeded only when no env vars were given at all, so env vars
		// without RAILS_ENV left an empty define, which esbuild rejects - failing every build.
		// Through Rails this is latent: the railtie sets ENV['RAILS_ENV'], so Ruby always sends
		// it. It bites any caller whose ENV has lost RAILS_ENV, or that builds the config itself.
		Describe("with env vars that do not include RAILS_ENV", func() {
			BeforeEach(func() {
				testConfig.EnvVars = map[string]string{"API_KEY": "x"}
			})

			AssertCode(`console.log("test", "test", "test", "x");`)
			AssertCode(`console.log("test", "test", "test", "x");`, Unbundle)
		})

		Describe("with an explicit RAILS_ENV", func() {
			BeforeEach(func() {
				testConfig.EnvVars = map[string]string{"RAILS_ENV": "staging", "API_KEY": "x"}
			})

			AssertCode(`console.log("staging", "test", "staging", "x");`)
			AssertCode(`console.log("staging", "test", "staging", "x");`, Unbundle)
		})

		// A configured NODE_ENV sets proscenium.env.NODE_ENV only: process.env.NODE_ENV always
		// follows RAILS_ENV, which is what README.md documents.
		Describe("with an explicit NODE_ENV", func() {
			BeforeEach(func() {
				testConfig.EnvVars = map[string]string{"NODE_ENV": "production"}
			})

			AssertCode(`console.log("test", "production", "test", (void 0).API_KEY);`)
		})

		// A blank RAILS_ENV or NODE_ENV would replace the seeded default with "", so
		// process.env.NODE_ENV would be "" and libraries checking it for "production" would take
		// their development branch. The defaults stand instead.
		Describe("with blank RAILS_ENV and NODE_ENV", func() {
			BeforeEach(func() {
				testConfig.EnvVars = map[string]string{"RAILS_ENV": "", "NODE_ENV": "", "API_KEY": "x"}
			})

			AssertCode(`console.log("test", "test", "test", "x");`)
		})

		// Only an empty name is skipped; a set but blank var is still defined, as an empty string.
		Describe("with an empty env var value", func() {
			BeforeEach(func() {
				testConfig.EnvVars = map[string]string{"API_KEY": ""}
			})

			AssertCode(`console.log("test", "test", "test", "");`)
		})

		// An empty name used to become the define key `proscenium.env.`, which esbuild rejects.
		Describe("with an empty env var name", func() {
			BeforeEach(func() {
				testConfig.EnvVars = map[string]string{"": "ignored", "API_KEY": "x"}
			})

			AssertCode(`console.log("test", "test", "test", "x");`)
		})

		// Values were wrapped in single quotes unescaped, so a quote or a newline failed every
		// build with an invalid define, and a backslash sequence was decoded: `C:\new` gained a
		// real newline.
		Describe("with an env var value that needs escaping", func() {
			BeforeEach(func() {
				testConfig.EnvVars = map[string]string{"API_KEY": "it's C:\\new\nline"}
			})

			AssertCode(`console.log("test", "test", "test", "it's C:\\new\nline");`)
			AssertCode(`console.log("test", "test", "test", "it's C:\\new\nline");`, Unbundle)
		})
	})

	Describe("__filename and __dirname", func() {
		EntryPoint("lib/dirname_test.js", func() {
			AssertCode(`"/lib/dirname_test.js"`)
			AssertCode(`"/lib"`)
			AssertCode(`"/lib/dirname_test.js"`, Unbundle)
			AssertCode(`"/lib"`, Unbundle)
		})

		EntryPoint("lib/importing/app/dirname_nested.js", func() {
			AssertCode(`"/lib/importing/app/dirname_nested.js"`)
			AssertCode(`"/lib/importing/app"`)
			AssertCode(`"/lib/importing/app/dirname_nested.js"`, Unbundle)
			AssertCode(`"/lib/importing/app"`, Unbundle)
		})
	})

	Describe("bundle = true", func() {
		BeforeEach(func() {
			testConfig.Bundle = true
		})

		assertCommonBuildBehaviour(func(path string) (bool, string, string) { return b.BuildToString(path, testConfig) })
	})

	Describe("bundle = false", func() {
		BeforeEach(func() {
			testConfig.Bundle = false
		})

		assertCommonBuildBehaviour(func(path string) (bool, string, string) { return b.BuildToString(path, testConfig) })
	})

	Describe("Write", func() {
		// Esbuild writes output files to OutputDir even though BuildToString only reads the
		// in-memory result, so every build leaves hashed files behind. Callers that just want the
		// string can turn that off.
		var outputPath = func() string {
			return utils.JoinFsPath(testConfig.RootPath, testConfig.OutputDir)
		}

		var outputFileCount = func() int {
			entries, err := os.ReadDir(outputPath())
			if err != nil {
				return 0
			}
			return len(entries)
		}

		BeforeEach(func() {
			os.RemoveAll(outputPath())
		})

		It("writes output files by default", func() {
			success, _, _ := b.BuildToString("lib/foo.js", testConfig)

			Expect(success).To(BeTrue())
			Expect(outputFileCount()).To(BeNumerically(">", 0))
		})

		It("writes nothing when Write is false, and still returns the code", func() {
			no := false
			testConfig.Write = &no

			success, code, _ := b.BuildToString("lib/foo.js", testConfig)

			Expect(success).To(BeTrue())
			Expect(code).To(ContainCode(`console.log("/lib/foo.js")`))
			Expect(outputFileCount()).To(Equal(0))
		})
	})

})

func BenchmarkBuildToString(bm *testing.B) {
	_, filename, _, _ := runtime.Caller(0)
	cfg := &types.ConfigT{
		RootPath:        utils.JoinFsPath(filepath.ToSlash(filepath.Dir(filename)), "..", "fixtures", "dummy"),
		OutputDir:       "public/assets",
		Environment:     types.TestEnv,
		InternalTesting: true,
		CodeSplitting:   true,
		Bundle:          true,
	}

	for bm.Loop() {
		success, result, _ := b.BuildToString("lib/foo.js", cfg)

		if !success {
			panic("Build failed: " + result)
		}
	}
}

// A CSS module imported from JS by a relative path that climbs out of the app root. The css plugin
// used to derive the module's URL path by trimming the app root off the file path, which did
// nothing here, and then build that as if it were root-relative: the error named a path like
// `Users/.../outside.module.css` that exists nowhere.
var _ = Describe("BuildToString(css module outside the app root)", func() {
	EntryPoint("lib/outside_root.js", func() {
		It("fails naming the file and why", func() {
			success, result, _ := b.BuildToString(fileToAssertCode, testConfig)

			Expect(success).To(BeFalse())
			Expect(result).To(ContainSubstring("outside.module.css is outside the app root and every bundled gem"))
			// The error reaches browsers and error trackers; the machine path stays out of it.
			Expect(result).NotTo(ContainSubstring(fixturesRoot))
		})
	})
})
