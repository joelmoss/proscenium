# Replacing esbuild in Proscenium

Research note, 28 December 2026. No implementation or new measurements.

The [Flyrail design proposal](asset-compiler.md) supersedes the recommendations below on ownership
and production builds. The alternatives and measurements here remain the basis for comparison.

## Development requirement

After installing dependencies, start Rails. Nothing else should be needed. Rails must serve every
asset on demand, even the first request with an empty cache and no build manifest. Run the engine
inside the Rails process. No separate asset server, watcher process, daemon or compiler subprocess
is allowed, even if Rails starts it automatically.

Do not compile assets or prebundle dependencies at install time or boot. Build only what a request
needs. Caches can speed up later requests, but deleting them must never require a setup step.
Precompilation remains optional for production only.

## Recommendation

Proscenium should own the dependency graph, CSS behaviour and decisions about what to build for
each Rails request. Keep the Go fork as the first JavaScript linker. Compare it with a Rust engine
using Oxc and Lightning CSS before taking on a new linker. There is no evidence yet that switching
languages would make a Rails page faster.

The most useful target is a CSS edit. Change a button's colour and the browser should get the new
style without Proscenium parsing the JavaScript again. An unchanged reload should need no compiler
at all. Both goals depend on how we separate and reuse outputs.

### Has esbuild been abandoned?

The evidence shows a pause, not an announcement of abandonment. Evan Wallace's
[roadmap](https://esbuild.github.io/faq/#upcoming-roadmap) says he has paused active feature work
but still maintains esbuild. He describes himself as the
[one main developer](https://esbuild.github.io/faq/#production-readiness).
The [latest release](https://api.github.com/repos/evanw/esbuild/releases/latest) was
[0.28.2 on 8 August](https://github.com/evanw/esbuild/releases/tag/v0.28.2). It fixed, among other
things, a CSS nesting minification error and a JavaScript cycle involving top-level `await`.
The [latest commit on main](https://api.github.com/repos/evanw/esbuild/commits/main) was on
[9 August](https://github.com/evanw/esbuild/commit/f6058f8364fe7ab91ca57a83e02577ed74c9cae4).
A [21 December question about maintenance](https://github.com/evanw/esbuild/issues/4700) had no
reply when checked. Plan for gaps in maintenance without assuming upstream fixes have ended.

## What we have today

### The boundary is small

Ruby loads one shared library and calls three working functions, `build_to_string`, `resolve` and
`compile` ([main.go](../../main.go), [request.rb](../../lib/proscenium/builder/request.rb)). Settings
go in as JSON, and results come back as C strings that Ruby must free. Another engine could keep the
same functions, so the Ruby side is not the main obstacle.

The behaviour behind those functions is larger. The [build pipeline](../../internal/builder/build.go)
uses [internal plugins](../../internal/plugin/) for gem paths, aliases, `unbundle`, translations,
SVG components, CSS mixins and npm replacements. Keep those as built-in operations. There is no
need for a public plugin API, dynamic hook registration or a JavaScript runtime to call user code.
Keep [on-demand production builds](../../README.md#pre-compilation) and
[optional precompilation](../../internal/builder/compile.go), with the same Rails helpers in both.

### The fork is a small change to a large program

The [Go dependency](../../go.mod) examined here, `esbuild-internal` at `v0.28.2-9b682755`, comes
from [12 commits on top of esbuild 0.28.2](https://github.com/joelmoss/esbuild/compare/v0.28.2...9b682755).
They cover deterministic CSS names, directory caching, panic recovery, safe writes and Windows paths.
The [generated package](https://github.com/joelmoss/esbuild-internal#readme) is a copy. Changes
belong in the fork. Its [MIT license](https://github.com/joelmoss/esbuild/blob/9b682755/LICENSE.md)
allows a separate distribution with the copyright and permission notice.

### Known costs

- File system work was the largest measured cost. Before a fix in the fork, about 46% of one real build
  was spent reading directories and 10% in `lstat` ([TODOS.md](../../TODOS.md)).
- That fix cut the two largest measured builds from 149.7 ms to 63.2 ms and from 138.3 ms to 67.0 ms,
  with byte-identical output ([original measurements](https://github.com/joelmoss/proscenium/commit/91b500574233d0192f76fbbd6899180c25cd26b5)).
  Those are past results from one app, not a new baseline. We found no profile taken after the fix.
- A `304 Not Modified` response still costs a full build. The
  [middleware](../../lib/proscenium/middleware/esbuild.rb) builds first, and the
  [freshness check](../../lib/proscenium/middleware/base.rb) then compares the resulting hash.
- A CSS Module imported from JavaScript starts a second esbuild build inside a plugin callback
  ([css.go](../../internal/plugin/css.go)).
- With external maps, [one build emits code and map](../../internal/builder/build.go) but
  [only one is returned](../../internal/builder/build_to_string.go). Fetching both through the
  middleware means building twice. Inline maps already avoid that cost.
- Some [uncached resolutions](../../lib/proscenium/resolver.rb) of bare or extensionless paths
  [build and parse the entry to get its path from the metafile](../../internal/resolver/resolve.go).
  A direct resolver could avoid that work. Decide whether parse errors should then wait until build.

## Comparison

| Option | Main benefit | Main risk | Position |
|---|---|---|---|
| Current Go fork | Known behaviour and small fork | Plugin and Go runtime limits remain | Keep as the baseline |
| Leaner Go fork | Reuse the parser and linker with direct resolution | Harder to take upstream fixes | First comparison |
| Rust with Oxc and Lightning CSS | Choose the work per file and control CSS | We need a linker for bundled output | Strongest replacement candidate |
| Rust with Rolldown | Existing JavaScript linker | No stable Rust API or CSS bundling | Evaluate as the linker only |
| Blood | Native code with no garbage collector | Pre-alpha, and no JS or CSS compiler found | Review again later |
| Browser-native modules | Little or no linking | Many requests, and JSX still needs a compiler | Development experiment |

## Option 1: the Go fork, and a leaner one

[Proscenium calls the Go API](../../internal/builder/build.go), not the CLI or dev server. Removing
their source would not remove work from a request. The fork already emits ES modules, targets ES2022
and uses Go callbacks. [esbuild combines several transforms in the same
pass](https://esbuild.github.io/faq/#why-is-esbuild-fast), so dropping legacy syntax conversions
does not necessarily remove a pass either. Measure binary size and latency separately.

Proposal: make these three changes instead.

- Replace the general `OnResolve` and `OnLoad` callbacks with one internal Rails resolver. The
  directory cost above came from plugin calls to `build.Resolve`, which made about 2,800 directory reads
  against 75 for esbuild's own resolver ([TODOS.md](../../TODOS.md)).
- Build an imported CSS Module as part of the current module graph, without a nested build.
- Keep code, map, CSS, chunks and their dependencies as one result. Skip writing temporary outputs
  that only Ruby consumes. [Writes are on by default](../../internal/types/types.go), so keep every
  file that the browser fetches independently.

esbuild's `Context` and `Rebuild` API is not an automatic win. It keeps file contents and parsed files,
but the fork's directory cache applies only to one-shot builds. Each context also has fixed entry
points, while Proscenium serves many entry points. A context per entry and configuration could
duplicate memory and lose the [one-shot cache](https://github.com/joelmoss/esbuild/commit/d551d879af57c2a351a8ddc905a998069416e4d1).
Compare a bounded set of contexts against one-shot builds before choosing
([existing investigation](../../TODOS.md#persistent-esbuild-contextrebuild)).

The strongest case against this option is that it keeps the Go runtime. Go libraries of this type
[can't be loaded on musl](https://github.com/golang/go/issues/54805), which rules out Alpine gems. Go
also [doesn't survive a fork](https://github.com/golang/go/issues/15538) once it has started, and
[main.go](../../main.go) needs special code to release idle threads. Moreover, each deep change to
the fork makes the next esbuild upgrade harder.

## Option 2: a Rust engine for Rails

### The available parts

[Oxc](https://github.com/oxc-project/oxc/blob/main/crates/oxc/README.md) supplies JavaScript and
TypeScript parsing, transforms, minifying and printing. It doesn't supply a bundler.
[oxc_resolver](https://github.com/oxc-project/oxc-resolver) resolves npm packages and accepts a custom
file system, but Proscenium would still own the rules for gems, aliases and dependency contexts.

Use [Lightning CSS](https://lightningcss.dev/transpilation.html) to parse, transform and print CSS
per file. It does no legacy transpilation by default. Start without its
[default `nodejs` and `bundler` features](https://docs.rs/crate/lightningcss/1.0.0-alpha.72/features)
and enable source maps explicitly. Proscenium needs to control imports and scoping, as shown below.

For browser-ready JavaScript, try keeping the original bytes and rewriting only import locations
when safe. [Oxc can record imports during parsing](https://github.com/oxc-project/oxc/blob/main/crates/oxc_parser/src/lib.rs#L321-L327).
Use the full transform for JSX, TypeScript, environment substitution or other edits. Do not skip
[syntax checks](https://docs.rs/oxc_parser/latest/oxc_parser/struct.ParserReturn.html) or treat
every dynamic expression as a known path. Reuse [parser arenas](https://docs.rs/oxc_allocator/latest/oxc_allocator/struct.Allocator.html)
per worker, but store compact dependency records and results rather than keeping every parse tree alive.

### The missing part is the linker

A linker joins modules into output files. It must handle export matching, CommonJS, circular imports,
execution order, unused code, shared chunks and source maps. esbuild's
[architecture document](https://github.com/evanw/esbuild/blob/main/docs/architecture.md) describes most
of this work. A browser-only target eliminates the need to emit CommonJS, not the need to read it.

[Rolldown](https://github.com/rolldown/rolldown) is the closest existing linker, and its
[Rust API](https://docs.rs/rolldown/1.6.0/rolldown/struct.Bundler.html) can generate output in memory.
Its [crate policy](https://github.com/rolldown/rolldown/blob/868b716f945484c5e682400dd485c84dee2b0350/docs/apis/rust-crates.md)
says that the crates don't follow semver, that breaking changes may come in any version, and that no
crate documentation will be provided. Issues that affect only the Rust crates will be closed.

Rolldown also doesn't bundle CSS. The project [removed its experimental CSS
support](https://github.com/rolldown/rolldown/issues/4271), and the current source
[returns an error for CSS modules in the graph](https://github.com/rolldown/rolldown/blob/868b716f945484c5e682400dd485c84dee2b0350/crates/rolldown/src/module_loader/module_task.rs).
Proscenium would need its own CSS graph beside it, including the order of styles across shared chunks.

Proposal: give Rolldown a private resolver and replace CSS imports with small JavaScript modules
that expose class names and identify the stylesheet. Keep the CSS edges in Proscenium. Verify that
the linker preserves side effects and reports exactly which styles each lazy chunk needs. Do not
parse and print all the JavaScript with Oxc first and then have Rolldown parse the result again.
If the adapter needs a second resolver or a permanent fork, count that cost against the Go fork.
Rolldown's [incremental Rust methods](https://github.com/rolldown/rolldown/blob/v1.6.0/crates/rolldown/src/bundler/impl_bundler_incremental_build.rs#L16-L77)
are behind an experimental feature.

### Integration problems to expect

- **Versions.** Rolldown 1.6.0 [uses Oxc 0.164](https://github.com/rolldown/rolldown/blob/v1.6.0/Cargo.toml#L293-L310).
  Match that version where types cross the boundary. Pin the
  [Lightning CSS Rust crate](https://docs.rs/crate/lightningcss/1.0.0-alpha.72) too. It is still an alpha.
- **Panics.** A Rust panic that reaches a normal C function boundary
  [aborts the process](https://doc.rust-lang.org/nomicon/ffi.html#ffi-and-unwinding). Each exported
  function needs `catch_unwind`, which
  [can't catch a panic when Rust is built to abort](https://doc.rust-lang.org/std/panic/fn.catch_unwind.html).
- **Memory.** A string made with `CString::into_raw`
  [must be returned to Rust](https://doc.rust-lang.org/std/ffi/struct.CString.html#method.from_raw) and
  must not be freed with C's `free`. The existing `free_cstr` function gives us a place to do so.
- **Ruby's lock.** The `ffi` gem already
  [releases Ruby's global lock](https://github.com/ffi/ffi/blob/master/ext/ffi_c/Call.c) for calls marked
  `blocking`. A plain C interface can keep that behaviour, so a Ruby-specific Rust binding is optional.
- **Forking.** Rust does not remove the fork problem. A forked child
  [has only the calling thread](https://man7.org/linux/man-pages/man2/fork.2.html), and Rayon's
  [global thread pool lasts until the process exits](https://github.com/rayon-rs/rayon/blob/main/rayon-core/src/lib.rs).
  Thread pools must still start after Puma forks.
- **Async code.** Rolldown's [build methods are
  async](https://github.com/rolldown/rolldown/blob/868b716f945484c5e682400dd485c84dee2b0350/crates/rolldown/src/bundler/impl_bundler_build.rs),
  so our library would have to run them and own the threads behind them.
- **License.** Lightning CSS uses [MPL 2.0](https://github.com/parcel-bundler/lightningcss/blob/master/Cargo.toml).
  A gem that ships it must [make the covered source available and say how to get
  it](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities), including changes to those files.

The strongest case against this option is that faster parts may not make a faster product. We would
replace a tested linker, or depend on one whose authors don't support Rust users. Many years of
JavaScript edge cases would become our bugs, and file system work could still take most of the time.

## Option 3: Blood

Blood is more capable at this boundary than its age suggests. It can
[build C shared libraries](https://github.com/anomalyco/blood/blob/HEAD/docs/targets.md) for macOS on
Arm, glibc Linux and Windows. It can also [generate a C
header](https://github.com/anomalyco/blood/blob/HEAD/docs/guide/ffi.md).

Its maturity rules it out for a shipped gem today.

- The project calls itself [early pre-alpha](https://github.com/anomalyco/blood/blob/HEAD/README.md) with
  no backward compatibility before 1.0.
- Its security policy says the [ownership checker still accepts some unsafe
  programs](https://github.com/anomalyco/blood/blob/HEAD/.github/SECURITY.md).
- [Issue 2472](https://github.com/anomalyco/blood/issues/2472) reports a host crash when a thread
  exits after the shared library has been unloaded. Proscenium
  already works around a similar Go crash on Windows
  ([request.rb](../../lib/proscenium/builder/request.rb)).
- Blood's [FFI guide](https://github.com/anomalyco/blood/blob/HEAD/docs/guide/ffi.md) describes
  caller-owned state or opaque handles between calls. A shared cache would need to account for
  thread affinity and exclusive access.

Platform support has gaps too. Shared libraries are [not listed for musl
Linux](https://github.com/anomalyco/blood/blob/HEAD/docs/targets.md), and Windows is experimental. The
Windows target uses the MSVC ABI, while our gem targets `x64-mingw-ucrt`, so loading it from Ruby needs a
test. The [toolchain](https://github.com/anomalyco/blood/blob/HEAD/README.md) also lists a
macOS 15 minimum and architecture-specific Linux CPU requirements.

[Blood's benchmarks](https://blood-lang.org/#bench) cover work such as JSON, compression and images,
not Rails asset builds. The [results page](https://github.com/anomalyco/blood-benchmarks) labels its
v0.0.17 measurements "exploratory" because they came from a shared virtual machine. The
[package catalogue](https://github.com/anomalyco/blood/blob/HEAD/pkg/README.md) lists syntax
highlighting and Tree-sitter, but we found no comparable JS, TS or CSS compiler.

That leaves writing the compilers or calling them across another language boundary. Revisit Blood
when the toolchain is stable and shared library lifecycle tests pass on all gem platforms.

## Option 4: different designs

### Let the browser load modules

[Import maps](https://github.com/rails/importmap-rails) and [Propshaft](https://github.com/rails/propshaft)
show how Rails can serve browser-ready modules. Proscenium's [unbundled
mode](../../internal/plugin/bundless.go) still [calls the bundler](../../internal/builder/build.go)
and handles some assets inside the build. It is a useful baseline, not the same as skipping linking.

Proposal: in development serve app files as ES modules with resolved URLs. Transform TS and JSX
on demand. When a request first needs a CommonJS package or one with hundreds of imports, bundle
it inside Rails. Reuse the result across components with the same dependency version, peer context
and build configuration. Treat editable linked packages as source.
[Vite's dependency strategy](https://vite.dev/guide/dep-pre-bundling) explains the CommonJS problem
and the browser cost of too many requests. Borrow the grouping, not the startup scan or prebundle.
Keep a single URL for a shared
peer, but never merge genuinely different versions ([existing identity problem](../../TODOS.md#one-url-for-an-apps-own-package-that-a-gem-also-peers-on)).

Compare this with [Turbopack's approach](https://nextjs.org/docs/app/api-reference/turbopack#why-turbopack)
of bundling only what is requested, even in development. Keep linked output for production unless
browser measurements show a better result. An improvement in server time can disappear in a long
chain of browser requests.

### Use the rendered view to choose the work

Proposal: use the assets [Rails already collects during rendering](../../lib/proscenium/importer.rb)
as the entry points. When [SideLoad emits tags](../../lib/proscenium/side_load.rb), look up known
CSS dependencies and shared scripts for just those entries. Emit styles in cascade order and
preload only measured, critical script dependencies. Preserve fragment responses and lazy imports.
Never delay a cold HTML response to compile the whole page or generate a separate bundle for
every combination of partials.

For example, two components can share the same icon module and each import a button stylesheet.
Resolve the icon once per compatible context. Parse the stylesheet once, but keep each occurrence's
scope and position. In development, give the CSS a stable URL and keep the class name lookup in a
small JS module. Changing only a colour changes the CSS and its ETag. No JS bytes need change.
A class rename, changed import or new layer requires checking the affected consumers.

For optional production precompilation, extend the [manifest](../../lib/proscenium/manifest.rb) to associate each entry
and lazy chunk with its ordered styles, as in [Vite's backend integration](https://vite.dev/guide/backend-integration).
Let Rails link known styles without waiting for JS. On a cold miss or dynamic import, load any
missing CSS before revealing the component. Keep the existing [injection behaviour](../../internal/plugin/css.go)
as the comparison for timing, duplicate suppression, CSP nonces and tests without a DOM.
Content-hashed URLs in production can still invalidate a referring file, unlike a stable dev URL.

## CSS and browser policy

The policies in this section are proposals.

### CSS Modules

Class names are a contract between Ruby and the engine, because a view emits a name without reading the
stylesheet. Ruby and Go calculate the same suffix separately
([utils.rb](../../lib/proscenium/utils.rb), [css.go](../../internal/plugin/css.go)). Any new engine must
do the following.

- Use the served URL for both the digest and the readable suffix on app and gem files so that a
  change of install directory does not rename classes. Test the [Ruby importer](../../lib/proscenium/importer.rb)
  and the engine against the same app and gem paths and [suffix cases](../../test/css_module_suffixes.json).
  Keep the naming rule computable without a build manifest.
- Keep CSS usable without JS. Keep the [JS proxy](../../internal/plugin/css.go) for dynamic lookups.
  Do not remove selectors merely because JS never reads them. Rails can emit them. Leave
  [`composes`](../../README.md#css-modules) out unless Ruby can look up all composed names.
- Test two module entries that import the same third module, separately and together. The
  [fork's linker](https://github.com/joelmoss/esbuild/blob/9b682755/internal/linker/linker.go#L479-L513)
  uses the entry's identity when exactly one CSS Module is an entry, and each source's own
  identity otherwise. Decide the intended result before caching renamed CSS. Key emitted names
  by effective scope, not just source bytes.

Lightning CSS is not a drop-in replacement. These are the first cases to check against its source:

| Case | What to do |
|---|---|
| Ruby suffix after the class | Supply `[local]` plus the literal Proscenium suffix for each scope. The [pattern parser](https://github.com/parcel-bundler/lightningcss/blob/84315f2c/src/css_modules.rs#L104-L137) accepts literals. Its own `[hash]` is not our contract. |
| Named grid lines | Test with grid scoping off. The [grid printer](https://github.com/parcel-bundler/lightningcss/blob/84315f2c/src/properties/grid.rs#L400-L423) rejects suffix patterns when grid scoping is on. |
| Bare `:global .x` and `:local` | [esbuild accepts both forms](https://esbuild.github.io/content-types/#global-css). [Lightning CSS](https://github.com/parcel-bundler/lightningcss/blob/84315f2c/src/selector.rs#L202-L244) accepts the functional forms but rejects the bare ones. Normalize selector syntax with a parser or declare a breaking change. |
| Mixed `.css` and `.module.css` imports | Select scope per source. The [bundler](https://github.com/parcel-bundler/lightningcss/blob/84315f2c/src/bundler.rs#L443-L463) copies one set of parser options across files. |
| Same file imported into two cascade layers | Preserve both occurrences. The [bundler rejects different layers](https://github.com/parcel-bundler/lightningcss/blob/84315f2c/src/bundler.rs#L366-L407) for the same file. Preserve `media`, `supports()`, `url()` bases and order when combining files. |

[Native CSS module scripts](https://html.spec.whatwg.org/multipage/webappapis.html#creating-a-css-module-script)
export a `CSSStyleSheet`, not class names. They also cannot replace our import graph since
[stylesheet replacement removes `@import` rules](https://drafts.csswg.org/cssom-1/#synchronously-replace-the-rules-of-a-cssstylesheet).

### Mixins

Proscenium's `@mixin name` uses a mixin, and `@define-mixin` creates one ([README](../../README.md)). The
draft CSS standard gives [`@mixin`](https://drafts.csswg.org/css-mixins-1/#mixin-rule) the opposite
meaning, because it creates a mixin that `@apply` then uses. Standard names start with `--`, so the
engine can tell them apart. We should pass the standard form through unchanged and avoid giving our own
syntax any new meanings.

### Browsers

Set an explicit minimum rather than inheriting [`allow_browser versions: :modern` from Rails
8.1](https://github.com/rails/rails/blob/v8.1.0/actionpack/lib/action_controller/metal/allow_browser.rb#L73-L76).
Rails accepts Chrome 120, Firefox 121 and Safari 17.2. They support nesting, but older implementations
[move declarations above nested rules](https://web.dev/blog/css-nesting-cssnesteddeclarations).
A colour after a nested media rule can lose when it should win.

For native nesting with declarations in source order, start with
[Chromium 130](https://developer.chrome.com/release-notes/130),
[Firefox 132](https://developer.mozilla.org/en-US/docs/Mozilla/Firefox/Releases/132) and
[Safari 18.2](https://webkit.org/blog/16301/webkit-features-in-safari-18-2/).
Test the oldest supported engines, including mobile. This is a proposed floor for that behaviour,
not a guarantee for all future CSS or Web APIs.

Emit browser ES modules and preserve native nesting instead of
[always lowering it](../../internal/builder/build.go). Do not inject runtime polyfills or add a
legacy bundle. Keep newer syntax intact where possible and document what the app must feature-test.
Announce the browser change because the [current CSS documentation](../../README.md#css) promises
older browser support.

## Freshness and Rails

Proposal: store a dependency record for each entry point and set of options, and check it before
starting a build. A valid record can answer a matching request with `304` or reuse the stored output.
The record needs these inputs:

- File contents used by the build, with modification times only as a quick first check.
- Paths that were looked for and not found, and directory listings that affected resolution. Without
  them, a new file that should win resolution would be missed.
- Engine version, browser minimum, environment values, aliases and other build settings.
- Rails inputs, meaning gem paths, dependency contexts, lockfiles, locale files and mixin files.

Some pieces already exist. Dependency contexts have a [generation
number](../../lib/proscenium/contexts/mapping_generation.rb) that changes when watched files change. The
test server caches by the entry file's modification time and
[notes that it should use every build input](../../lib/proscenium/runtime/server.rb). Remote files and
`.rjs` routes need their own rules, because no local file describes them.

[Oxc's resolver](https://github.com/oxc-project/oxc-resolver/blob/v11.25.1/src/lib.rs#L112-L120)
can record both found and missing paths. Track reads outside the resolver too. A mixin, SVG or
translation can affect the output even when it isn't a JS import. Keep
[install and stale-context checks](../../lib/proscenium/builder.rb) ahead of every cache hit.
Discard results if inputs change during a build. Leave [Rails-rendered `.rjs`](../../internal/plugin/rjs.go)
external and bypass reuse for remote inputs without reliable freshness information.

Start with one bounded cache per Puma worker after fork. Combine concurrent requests for the same
work, including code and map, without serializing unrelated entries. When a request validates an
ETag, return only the status and metadata across the Ruby boundary. A shared disk cache needs
atomic publication, a size limit and keys that isolate app roots. Each Rails worker must be able
to handle a cache miss independently.

## Packaging

The gem ships for macOS on Arm, two glibc Linux targets and Windows UCRT ([Rakefile](../../Rakefile)).
A replacement must pass the same install, load and exit checks on all four
([release workflow](../../.github/workflows/release.yml)).

Rust could make musl gems possible, because the known blocker is specific to Go. We have not tested it.
Rust's [C runtime linking rules](https://doc.rust-lang.org/reference/linkage.html#static-and-dynamic-c-runtimes)
and the thread storage used by any custom memory allocator must be checked with a real `dlopen` on Alpine.

Don't ship Go and Rust engines together for long. Two runtimes would add gem size, threads and release
work. Proposal: keep any Rust trial as a separate development build until it can replace a whole path.

## Fair measurements

Run the Flyrail baseline with Node 22.13 or later, pnpm 10.34.6 and the repository's Ruby and Go
toolchains. Install the development and test gems, including Puma. The browser runs headlessly.

```sh
bundle install
GOWORK=off bundle exec rake compile:local
cd benchmarks/flyrail
pnpm install --frozen-lockfile
pnpm exec playwright install chromium --only-shell
cd ../..
bundle exec ruby bench.rb flyrail --samples 5 --idle --json baseline.json
```

The driver creates disposable Rails roots, starts Puma on loopback and checks five pages in Chromium:
a disclosure, a product catalogue, a React counter, a React task board with a lazy panel and a Rails
workshop schedule. Each cold sample is the first navigation on a new worker after boot. Warm reuses
the worker, not the browser cache. Neither flushes the OS cache. Page time ends at the app's first
ready mark, not at paint. The browser checks styles and interactions separately. Page request
counts and transfer sizes exclude HTML and subsequent interactions.

HTTP samples include response bodies over loopback. Edit timings begin after writing the file.
The shared mixin case requests twelve affected sheets concurrently. Builder timings include Ruby
and FFI but not HTTP. Full precompile starts with an empty output directory and includes writing
the manifest. Output bytes count JS and CSS without maps. All five pages must also work from
fingerprinted outputs. `--idle` adds one process sample after 36 seconds without work on macOS or
Linux. `--json` saves raw samples to a new file. Use at least 20 samples to interpret p95.

The [Ruby build benchmark](../../benchmarks/build.rb) uses one small file. The
[Go benchmarks](../../test/benchmark_test.go) cover CSS and a JS import of a CSS Module. Use them
to explain results, but make decisions from complete Rails requests and browser loads.

- **Inputs.** Use a public fixture with many modules, a CSS-heavy page, a CommonJS-heavy page and a gem
  with its own packages. Results from private apps may be added without names.
- **Cases.** Separate a fresh worker from a cold filesystem. Measure an unchanged `200`, a `304`,
  a source map fetch, JS and shared CSS edits, a gem reinstall and a full precompile. Test concurrent
  requests for the same and different entries.
- **Method.** Pin hardware, toolchains, lockfiles and settings. Alternate run order. Compare engines
  with the same caching policy, browser target, minification and maps before changing delivery mode.
  Report median, 95th percentile and spread over repeated runs.
- **Costs.** Record resolution, file access, parsing, CSS, linking, printing and Ruby time. Count builds,
  reads, transferred bytes and browser requests. Measure time to styled content and usable JS as well
  as peak and idle memory, idle threads and gem size across Puma workers.

Check output before timing it. Different engines won't match byte for byte, so compare class names,
style order, module execution order and browser test results.

## Decision gates

Reject any design that fails this development check, regardless of speed. Start Rails alone with
empty caches and no compiled assets. Request a stylesheet directly before visiting any page, then
load a page that uses a gem, a CSS Module and a lazy JS import. Edit a dependency and add a new
entry while Rails is running. The next request must serve each change without a restart, a build
command or another process. Include all work on the first request in the cold timing.

1. **Can we avoid the build?** Require zero compiler calls for a validated unchanged request and
   no stale results after edits, deletions, newly resolvable imports or installs. Compare this first
   with today's fork. Do not credit Rust for a cache that Go could use.
2. **Where is the remaining time?** If the profile still points at resolution and reads, change
   those in the fork. If CSS dominates, compare per-file Lightning CSS with a Go path that also
   avoids nested builds. Reject either if styles or diagnostics change unexpectedly.
3. **Is a different linker worth owning?** Only pursue a Rust linker if linking or JS transforms
   still account for a material share of page latency, or a platform need independently justifies
   the cost. Test Rolldown before considering a new linker. Require correct lazy chunks, cycles,
   shared packages, source maps and CSS order, plus a plan for upstream changes.
4. **Would users notice?** Agree on a minimum worthwhile improvement in milliseconds from the
   baseline before comparing candidates. Require repeatable improvements on representative pages
   at the median and 95th percentile without trading them for worse cold starts, browser load times
   or unbounded memory. If the simpler fork meets the target, stop there.
