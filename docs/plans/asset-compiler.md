# Flyrail: Proscenium's asset compiler

Design proposal. No implementation language has been chosen. The [options research](asset-engine-options.md)
records the existing engine, earlier alternatives and measurements. This proposal changes two of those
recommendations. Proscenium would own the compiler, and production would use `assets:precompile`.

## Where the compiler lives

Treat it as a separate project inside this repository. Give it its own source directory, build
target, conformance suite and benchmarks. Keep the engine independent of Ruby and Rails. The Rails
adapter supplies the logical roots, package contexts and output policy. The first detailed design
is the [CSS compiler](css-compiler.md).

One change can then update both sides of the native interface, the Ruby helpers, the dummy app and
the [platform gem checks](../../.github/workflows/release.yml). A compiler checkout, runtime or
separate install must never be a prerequisite for an app. Reconsider a separate repository when
another consumer needs a versioned compiler interface or the two projects have to release separately.

## The contract

Compiling an entry on its own must produce the same observable behaviour as compiling it among all
entries. In particular, opening a second page must not change which copy of a store the first page
uses, how often a module runs, or which CSS rule wins. A warm cache must give the same answer as
an empty one.

Development starts with Rails and installed dependencies. No boot scan, manifest, prebuild, daemon,
watcher process or compiler subprocess is required. The first request can be for a stylesheet, a
script or its source map. Another Puma worker with an empty cache must be able to serve the next URL.

Production discovers entries, runs the same compiler and publishes static files and a manifest.
No asset compiler runs in the serving process. Rails still serves dynamic routes such as `.rjs`.
The two modes may differ in URL spelling, caching, debug names, maps and minification. Environment
values and JSX development mode are explicit inputs. Neither mode gets a different resolver, CSS
order, linker or component loader. Test both ways of delivering the same profile as well as the
actual development and production profiles.

## The interface Rails needs

Keep the existing [Ruby extension points](../../README.md#extending-proscenium). Rails knows what
it rendered. The compiler knows what each asset imports. A view should never have to name a bundle.

| Operation | What the caller supplies | What the caller gets |
| --- | --- | --- |
| Resolve | Importer, specifier, import kind and settings | A logical identity, an external reference or a diagnostic. No build to find a path. |
| Plan | A logical entry and settings | Its public target, ordered styles, static dependencies and ways to reach lazy targets. No printing is required. |
| Emit | An output named by a plan | Bytes, type, validator, source map and diagnostics from one consistent set of inputs. |

These are responsibilities, not three mandatory FFI calls. Batch work at the [native interface](../../main.go).
An asset request can resolve, plan and emit in one call. A validated `304` needs no output buffer.
The production publisher consumes plans in batches. A production Rails helper reads the published
index instead of calling the compiler. Keep the existing return shapes of [Resolver](../../lib/proscenium/resolver.rb)
and [Importer](../../lib/proscenium/importer.rb) at the Ruby seam. Replace their reliance on an
[esbuild metafile](../../lib/proscenium/manifest.rb) inside that seam.

## What to remember about a file

Keep separate records for things that change for different reasons.

| Record | Identity or inputs | What it contains |
| --- | --- | --- |
| Source | Contents and grammar | Immutable bytes, line starts and syntax facts with source spans. |
| Resolved module | Logical path, owning package instance, peer context, loader and relevant conditions | Bindings, ordered dependencies, resolution decisions and the inputs used to make them. |
| Entry plan | Root, relevant module facts and compiler policy | What must execute, what can wait, CSS occurrences in order and output groups. |
| Output | Plan, transformed contents, referenced URLs, compiler version and output settings | Code or CSS, map, diagnostics and validator. |

Two identical files can share syntax facts without sharing relative imports, CSS scope or runtime
state. Conversely, two import spellings that resolve to the same installed instance must share one
runtime identity. Use logical app paths and `@rubygems/` paths, never an installation directory, as
public names. Keep filesystem paths private. Preserve the [gem dependency context](../../lib/proscenium/contexts/)
when resolving bare imports. An app and a gem using the same peer must agree on the same instance.
Two versions of the same package must not collapse into one.

Record each dependency at its source location, with its kind and original order. A static import,
a lazy import, a CSS `@import`, a mixin read and a URL reference require different work. A mixin can
invalidate the output without becoming a browser request. The same sheet can occur twice under
different conditions. A set of filenames cannot represent either case.

## Starting an entry without scanning the app

Define one public entry rule with two operations. Given a logical path, decide whether it is an
entry. Given the installed app and gems, enumerate all paths that pass the same rule. The first is
for a development request. The second is for publication. Neither operation requires developers to
partition their code into bundles.

Start with assets beside Rails views, layouts, partials and component sources, including inherited
assets. Include standalone CSS Modules, conventional `*.entry.js` and `*.entry.jsx` targets, and
public assets exposed by participating gems. Keep explicit imports and existing
[precompile declarations](../../README.md#pre-compilation) as additional roots for nonstandard
locations. An arbitrary Ruby expression is not statically discoverable. A public lookup outside the
rules must give the same actionable error in development as a missing manifest entry in production.
Do not publish every file under a gem or `node_modules` to make this work.

Distinguish three ways to load JavaScript:

1. A literal import resolves relative to its importer. A literal dynamic import names another plan,
   not work that the browser must fetch now.
2. A bounded pattern such as `./answers/${type}/index.jsx` defines a family of allowed targets.
   Keep the fixed directory and suffix. Validate a concrete member on demand. Enumerate the same
   family for publication. Reject traversal and ambiguous matches. Track directory membership for
   new and removed files. Do not expand the entire family when compiling the development caller.
3. With `import(path)` the compiler cannot infer the target from the expression. When Rails provides
   the path, its helper returns the public entry URL. When JS computes a logical app path, use the
   same entry lookup through a generated index scoped to the relevant family. In development a
   lookup can resolve one key. In production the index maps allowed keys to fingerprinted URLs.
   Load the index on demand, not a list of every component in every page. Already resolved external
   URLs keep native import semantics. An unbounded local expression with no known family needs a
   declared entry source or a change at the producer. Report it rather than guessing.

For example, a Rails view can send a component path in a data attribute. The React mount code can
still call `lazy(() => import(path))`. It receives the canonical module URL. The compiler turns the
managed call into a lookup of that target's plan and an import of that same URL. One mount, a group
of mounts and a route selected by client code all agree. No `PRECOMPILED` branch is needed.

## Parsing and transformation

Build a compiler for modern browsers with ESM output. Do not build a general plugin interface,
legacy output variants or a separate browser development server. The proposed minimum for native
nesting is in the [browser analysis](asset-engine-options.md#browsers). Keeping TypeScript and TSX
is a compatibility decision, not a consequence of choosing a language. They are
[public inputs today](../../README.md#side-loading). Do not silently treat them as JavaScript or
remove them because a sample of apps does not use them.

**JavaScript and JSX.** Parse the grammar once per source revision. Record imports, reexports,
scopes, references, effects and spans as part of parsing and binding. Start independent resolution
as facts become available. A token search cannot distinguish every regular expression, template,
shadowed `require` or JSX expression. Only schedule dependencies that survive applicable constant
folding. Do not visit a dead import pattern just to discard its results.

Keep original bytes for regions that need no change. Print edits against source spans for simple
URL substitutions. Build and use a full syntax tree when binding, JSX lowering, linking or
minification requires it. Keep compact facts after printing and evict large trees under memory
pressure. Preserve JSX import source directives, JSON, SVG components, translations, `__filename`,
`__dirname` and explicitly allowed environment substitutions. Carry source locations through every
edit, including generated code and mixin expansion. Emit code and map together.

**CSS.** Tokenise according to [CSS Syntax](https://www.w3.org/TR/css-syntax-3/). Parse selectors,
blocks, declarations, imports and the values the compiler changes. Copy untouched value ranges,
including unfamiliar functions and custom properties. Respect escapes, strings, comments and
whitespace that separates tokens. Never infer that a dot in a string, URL or decimal starts a class.
Preserve native nesting in authored order. Minify only when the result has equivalent tokens and
cascade behaviour. A future property need not wait for a compiler release.

## Linking and automatic splitting

The unit of compilation is a source revision. The unit of delivery is a group chosen by the linker.
Do not decide whether a module is private by counting consumers seen so far. A future independent
entry can import it. Adding a second root during precompilation must not change the first root's
execution semantics.

Use browser ESM as the reference for [module evaluation](https://tc39.es/ecma262/#sec-modules).
Give each independently addressable module one canonical implementation URL. Keep stateful modules,
externals, lazy targets and modules with uncertain ownership separate. Preserve live bindings,
namespace identity, side effects, cycles and top level `await`. An entry must not inline a second
copy of a shared store. Native ESM handles cycles that remain separate. Analyse each cycle as a group
when linking and naming files. Never wait recursively on an unfinished copy of the same module.

Start with conservative automatic grouping. Fold local declarations and remove unused, effect free
code within a module. Inline a helper across modules only when its use is proven equivalent, such as
a primitive constant with no observable initialisation. Preserve the import for side effects when
needed. Retain public exports, computed namespace reads and unknown effects. Reject CommonJS
with the importer chain. Leave dependency changes and aliases to the application. Keep browser
import map entries external, including any configured JSX runtime subpaths.

For instance, if two entries import the same stateful store, both refer to the same output even
when built separately. If the first also imports a pure constant, it may contain the value directly.
If it opens an editor on click, the editor is another entry, never part of the initial evaluation.

The cost of this choice is more JS requests than whole application packing might need. Measure the
waterfall and use the plan to preload critical dependencies. Do not assume one request per file is
fast. More aggressive grouping has to beat this baseline without duplicating state or depending on
which request ran first. Do not add a second JavaScript module runtime just to reduce request count.

## CSS Modules and delivery

An import of `./button.module.css` produces a class lookup and a stylesheet dependency. It never
starts a nested compilation. Preserve the [current dynamic lookup behaviour](../../internal/plugin/css.go)
for `styles[variant]`, including access without a DOM. Substitute a literal for `styles.button` only
when binding and use analysis prove that the lookup cannot be observed or changed. Removing unused
JS bindings must not remove the stylesheet. Ruby can use a class that JS never mentions.

Define the effective scope before printing. A directly loaded CSS Module owns its scope. A module
included by CSS `@import` into a module root uses that root's scope for that occurrence. Under a
plain CSS root each module keeps its own scope. A separate JS import starts its own root. Plain CSS
stays global. Preserve functional and bare `:global` and `:local`, scoped keyframes and their
animation references. Test a shared stylesheet under two roots, then reverse the order in which the
roots are built. A scope must never change because another root joined a build.

Use the same logical scope key for Ruby, JS and CSS. Keep readable suffix rules paired with the
[shared examples](../../test/css_module_suffixes.json). Moving the digest from an absolute path to a
logical key changes [existing names](../../lib/proscenium/utils.rb). Change all producers together,
version the naming rule and invalidate incompatible cached output and rendered fragments. A colour
edit must not change a class name.

Expand [Proscenium mixins](../../README.md#css-mixins) with their existing limits and diagnostics.
Preserve the draft CSS `@mixin` block syntax. Follow the [resource base rules](css-compiler.md#resource-urls)
before assembly. Keep every authored `@import` occurrence with its position, layer, media and
`supports()` conditions. Follow [CSS Cascade](https://www.w3.org/TR/css-cascade-5/#at-import).
Do not flatten across an import that must stay first, a namespace conflict or another construct
whose meaning would change. Split there instead.

### Fewer requests without a bundle configuration

For each JS entry, walk static dependencies in source evaluation order. Record the first occurrence
of each JS stylesheet dependency in that walk. Do not apply this rule to authored CSS `@import`.
Keep Rails' [side load order](../../lib/proscenium/side_load.rb) and options for independent sheets.
Expand the styles for a script at its registration position. Lazy entries contribute nothing until
 requested. Never sort by filesystem traversal, compiler completion or response time.

Compile each stylesheet root to a reusable fragment. Emit a combined file for each compatible
contiguous run in an entry plan, plus individual fallbacks for overlaps. Reuse identical runs across
entries. A direct stylesheet request needs no JS. An isolated development request for the combined
file names the entry and run, so a fresh worker can derive the plan. Production writes the same
choices ahead of time. No arbitrary per page combination needs a new URL.

Suppose booking needs `[button, calendar, booking]` and payment needs `[button, payment]`. With
neither entry loaded, booking needs one stylesheet request. If payment opens next, load just
`payment` because `button` already has a position. If payment came first, booking can use the
individual `calendar` and `booking` files. Do not append another copy of `button` after `payment`.
The fallback can cost more requests. Measure overlap, compressed bytes and the extra published
files before introducing further combinations.

Reserve positions before fetching styles. Reuse a registration only when scope, conditions and link
options match. Check that existing positions respect the incoming order. Insert missing sheets in
the gaps between those positions. If a combined link would prevent insertion, replace it with the
equivalent individual links once they are ready, keeping its place until then. If two plans require
opposite orders for the same sheets, report both paths. Do not silently reorder live styles or
invent a cascade layer to resolve the conflict.

### When styles are ready

Rails writes stylesheet links for known eager entries. A cold development render can request a plan
without printing JS. Count that work in page latency. Include the covered fragment identities on
managed links so the loader recognises what Rails already supplied. Use external links under the
app's content security policy. A fragment response uses the same registration rules.

For a managed dynamic import, reserve a position when the caller requests the entry, before loading
its plan. If the second plan arrives first, it cannot claim a shared sheet ahead of the first plan.
Resolve reservations in request order, without waiting for the sheets to download. Propagate a
failed plan and release its place. When Rails already knows the order, use its reserved positions.

Look up CSS by target, not by guessing at the caller. The loader can preload the canonical JS in
parallel, but must wait for the styles before invoking native `import()` and return that import's
namespace. An entry that reexports the same bindings would still create a second namespace object.
A static import and a managed dynamic import of the same target must agree on object identity.

For an eager page, Rails registers the plan before the scripts. Before a module body reads layout,
it must have passed its stylesheet prerequisites. Use the fragment identities to await existing
registrations, or start missing ones for a direct module load outside a managed page. Never wait
for the importing JS to finish before resolving those registrations. That would deadlock a cycle.
A DOM free test can read class names without inserting styles, but cannot establish browser ordering.

Concurrent mounts share pending loads. A failed link rejects the entry with the URL and importing
path. Do not mark a failed reservation as loaded or assume that repeating an import of a failed
ES module will reexecute it. Test both a top level layout read and the first React render.

## Reuse and publication

The cache is bounded by bytes per worker and initialises after fork. Combine simultaneous requests
for the same output, including its map, without locking unrelated entries. Release temporary memory
after each job. Keep stable dependency facts ahead of disposable syntax trees. A persistent cache
for precompilation is optional and must never be needed for correctness.

Check the [dependency context generation](../../lib/proscenium/contexts/mapping_generation.rb) and
stale install rules before accepting a hit. Record file contents, paths tried but absent, relevant
directory membership, package metadata, aliases, locale inputs, environment and compiler settings.
Use reliable change notifications where available. Without them, validate recorded inputs on demand,
including contents when metadata cannot establish freshness. An unresolved remote input without a
freshness guarantee prevents reuse. A failed lookup must recover when a file appears. If inputs
change during a build, discard the affected result before publication.

For a button colour edit, reuse JS facts, resolution and class bindings. Reprint the CSS fragment,
its map and containing runs. A stable development URL needs a new validator. A production URL that
contains a fingerprint can require rewriting references, even when no JS needs parsing. If the
class, import list or scope changes, reconsider binding and ordering too. An unchanged request should
reach the conditional response check without a compiler call. [Today the build comes first](../../lib/proscenium/middleware/esbuild.rb).

On `assets:precompile`, enumerate entries, follow static and lazy edges and emit each required output
once. Name cyclic groups from their ordered logical members, transformed contents and outgoing group
identities before substituting internal URLs. Include the member key to distinguish files. Do not
try to hash a file containing its own final hash. Record validators from final bytes separately.

Publish a versioned manifest mapping logical entries to JS, ordered CSS runs, fallback sheets,
allowed lazy targets, maps and output URLs. Include the lookup data needed by Ruby helpers without
opening a native library or probing `node_modules`. Validate every internal reference in staging and
publish the manifest last. A failed build must leave the previous release usable. Missing production
entries are errors, never a request to compile or a fallback to a source URL. Publish new assets
before new HTML and retain old assets for the supported lifetime of open pages. A CDN cache miss
must still have an origin. Deployment retention is separate from compiler caching.

## How to decide whether to ship it

Use the same cases against an empty Rails worker, a warm worker and the published files. Compare
observable results, not minified text. These are proposed checks, not measured results.

| Case | Failure that rules out the design |
| --- | --- |
| Request CSS first, then fetch the JS map on another worker | Either request needs a previous build, an extra process or a warm cache. |
| Mount a React entry from a Rails path, then a second lazy entry with overlapping CSS | A target is absent, a store runs twice, styles arrive after render, or reversed network timing changes computed styles. |
| Load two roots in either order, together and alone | Scope depends on the build batch, an authored layer disappears, or a live binding becomes a snapshot. |
| Use `import * as ns from './x.js'` and `await import('./x.js')` in one module | The two namespace objects are not strictly equal. |
| Edit a colour, rename a class, add a higher priority file, reinstall a gem and remove a lazy target | Any result stays stale, or a colour change reparses unchanged JS. |
| Publish, remove sources and disable native loading for serving | A public target needs compilation, a map points at the wrong source, or a failed second publication damages the first. |

Compare original Go, Rust and Blood implementations against the existing fork with equal cache
rules and browser targets. First compare the CSS path, the resolver and a JSX entry through the Ruby
interface. Measure cold and warm page latency, p95 edit latency, requests, transferred bytes, peak
and idle memory, threads and full and incremental precompile time. Include the cost of checking
freshness. Use the [measurement protocol](asset-engine-options.md#fair-measurements). No speedup is
assumed. A faster tokenizer does not justify a slower page or an unreliable shared library.

The current compiler remains the comparison during development. A new JS parser can run separately
for comparison, but switch the parser and linker together. Feeding printed JS back through esbuild
would parse it again. Choose the language after measuring the same work and checking library loading,
concurrent calls, fork and shutdown on every supported gem platform.

## First JavaScript and JSX parser trial

**The trial does not justify a separate dependency scan before a full parse.** On ten JSX
files the Rust prototype saved 2.73 microseconds over Oxc at the median, but it kept no
syntax tree for transforming those files. Parsing them again would spend that saving.
The larger gap with esbuild includes work that Flyrail has not done yet.

### What ran

The [driver](../../benchmarks/flyrail/trials/javascript/run.mjs) reads the JS and JSX from
the five [public pages](../../benchmarks/flyrail/app), five tiny Rails side loads and six
files from the [pinned packages](../../benchmarks/flyrail/package.json). These are source
files, not complete page loads or private application code. All three parsers saw the same
bytes. Each returned literal static imports and reexports, dynamic imports and direct
calls to an unbound `require`. The comparison preserves duplicate paths and import kinds,
but not source order. It cannot establish evaluation order or the CSS cascade.

- [Flyrail](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) uses a handwritten
  [lexer](../../benchmarks/flyrail/trials/javascript/src/lexer.rs) and a recursive descent
  parser in Rust. It parses expressions by precedence and switches between JavaScript,
  JSX text, regular expressions and templates. It keeps the facts needed for module
  strings and `require` shadowing, not a tree or a general symbol table.
- [Oxc](../../benchmarks/flyrail/trials/javascript/src/oxc.rs) builds a tree and a module
  record. It reuses an arena, visits nested expressions when necessary and resolves
  scopes when a local binding might hide a `require` call. This is not a full semantic
  check on every file.
- [Proscenium's esbuild fork](../../benchmarks/flyrail/trials/javascript/esbuild/main.go)
  calls `js_parser.Parse` in bundle mode to get `require` records, preserves JSX and reads
  the resulting import records. The parser also binds symbols and simplifies expressions.
  The trial does not run a bundle.

### Correctness before timing

All three agreed on 53 dependencies across 32 files and passed 29 separate cases with
explicit answers. These include comments, regular expressions beside division, nested
templates, escaped specifiers, JSX attributes and children, later declarations that shadow
`require`, parameter defaults and six malformed inputs. React DOM's production file
initially exposed missing support for `do` loops and labels. All three now find its two
dependencies, `react` and `scheduler`.

Seven additional examples in the driver show why the implementations are not equivalent.
They are reported separately and never timed.

| Input | Observed difference |
| --- | --- |
| `if (false) require('dead')` | Only esbuild skipped the dependency. |
| `import('./a' + '.js')` | Only esbuild found `./a.js`. |
| `require(flag ? 'a' : 'b')` | Only esbuild found both alternatives. |
| An identifier named `café` or a private class field containing an import | Flyrail rejected both valid files. |
| `let a; let a;` | Only esbuild rejected the duplicate binding in this configuration. |
| `const f = (1) => 2` | Only Flyrail accepted the invalid parameter. |

The first three are differences in how much analysis runs before returning a dependency.
The last four concern syntax coverage and validation. The prototype must not be used to
decide which files a production build can omit.

### Native time

Apple M5 Pro, Darwin 27.3.0 arm64, Rust 1.100.1, Oxc 0.165.1, Go 1.27.5 and
`esbuild-internal v0.28.2-9b682755`. Each cell is median / p95 in microseconds for one
pass over the entire row, not one file. Each of 24 samples starts a new process, warms it
with three passes, then averages the timed passes. The driver rotates engine order.
The [Rust timer](../../benchmarks/flyrail/trials/javascript/src/lib.rs) and Go timer
exclude process startup, JSON and file reads. No parsed results are cached.

| Input | Files | Bytes | Passes per sample | Flyrail | Oxc | esbuild |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Application JS | 11 | 9,170 | 44 | 15.37 / 16.75 | 16.35 / 19.85 | 171.37 / 186.18 |
| Application JSX | 10 | 8,114 | 50 | 13.76 / 15.64 | 16.49 / 19.18 | 160.02 / 173.98 |
| Rails side loads | 5 | 262 | 1,527 | 0.43 / 0.47 | 1.24 / 1.32 | 10.72 / 11.38 |
| React and match-sorter | 5 | 21,455 | 19 | 40.47 / 49.32 | 38.17 / 48.32 | 438.41 / 467.19 |
| React DOM production | 1 | 131,685 | 4 | 578.30 / 719.78 | 719.31 / 847.91 | 4,945.06 / 5,298.18 |

The React DOM samples ranged from 507 to 724 microseconds for Flyrail and 647 to 853 for
Oxc. The median difference was 141 microseconds on a full reparse. That is not a saving
on every edit. An unchanged dependency should not be parsed at all.

### Reproduce

Install the [benchmark dependencies](../../benchmarks/flyrail/pnpm-lock.yaml) with
`pnpm --dir benchmarks/flyrail install --frozen-lockfile`. From the repository root run:

```sh
bundle exec ruby bench.rb flyrail --javascript --samples 24 --json tmp/flyrail-js.json
```

Use a new output filename for each run. The driver builds the native programs under
`tmp/flyrail-js` with the [Cargo lock](../../benchmarks/flyrail/trials/javascript/Cargo.lock)
and [Go module](../../go.mod), without starting a browser or a Rails server.

**Next question:** can a single parse retain enough information to lower JSX, preserve
source locations and report errors without losing the measured advantage? Compare that
work with Oxc on the same components before choosing a parser. None of these timings
includes resolution, transformation, linking, printing, Rails requests or browser execution.

## What minification is worth

**Build a compact printer and record lexical bindings first.** On the five public fixtures,
Oxc's compact printer and local name mangling saved 10,589 Brotli bytes. That was 91.5% of
the saving from its full minifier, for 2.96 ms instead of 7.26 ms. Full compression saved a
further 980 bytes, 791 of them in the largest shared chunk. This is evidence about which
work to prioritise, not a prediction of Flyrail's speed.

### Common inputs

The [fixture builder](../../benchmarks/flyrail/trials/minify/corpus.mjs) uses npm esbuild
0.28.2 to build the disclosure, catalogue, counter, board and roster together. The input is
11 unminified ESM files with automatic splitting, the production React 18.3.1 packages and
a lazy details panel. The largest shared chunk accounts for 230,941 of 292,394 input bytes.
The React distribution already contains minified code. These are not 292 KB of handwritten
application code. The totals count each chunk once, not once per page.

The [Rails worker](../../benchmarks/flyrail/trials/minify/inputs.rb) renders the actual
bodies and prepares one ordered sheet per page. The board includes the details styles up
front. The Rust trial expands the CSS Modules. Proscenium resolves the other two sheets,
including the catalogue's layered imports, before any timed pass. Those two inputs have
already been through esbuild's printer.

The [adapters](../../benchmarks/flyrail/trials/minify/engines.mjs) process identical files
individually without source maps, property mangling or a second bundle. The
[driver](../../benchmarks/flyrail/trials/minify/run.mjs) compresses each output separately
using gzip level 9 and Brotli quality 9. It checks byte stability across seven timed runs.
Times are warm medians for all files, serially, including the Node API boundary but excluding
bundling, file reads, transport compression and the browser. npm esbuild uses a service
process, Oxc and SWC use native bindings, and Terser runs in JavaScript. These times do not
compare native compiler cores or the cost of minifying inside Proscenium's Go build.

### JavaScript

Compact means printing without optional spacing or ordinary comments. Names adds identifier
mangling to compact. Syntax adds the engine's compressor to compact without mangling. Full
enables both. Printers also change quotes, punctuation and sometimes syntax. They do not
offer identical passes. The names of exported bindings and object properties are not targets.

| Engine and options | Raw bytes | gzip | Brotli | ms |
| --- | ---: | ---: | ---: | ---: |
| Input | 292394 | 70309 | 65019 | |
| esbuild compact | 184523 | 60725 | 56665 | 12.016 |
| esbuild names | 174741 | 59218 | 55270 | 12.281 |
| esbuild syntax | 179011 | 59926 | 55996 | 13.047 |
| esbuild full | 169426 | 58452 | 54767 | 11.953 |
| Oxc compact | 184506 | 60709 | 56658 | 1.790 |
| Oxc names | 174262 | 58419 | 54430 | 2.958 |
| Oxc syntax | 176325 | 59250 | 55416 | 6.407 |
| Oxc full | 166809 | 57132 | 53450 | 7.263 |
| SWC compact | 184519 | 60621 | 56598 | 7.869 |
| SWC names | 174745 | 58712 | 54641 | 9.159 |
| SWC syntax | 176456 | 59535 | 55727 | 25.361 |
| SWC full | 167391 | 57502 | 53810 | 26.550 |
| Terser compact | 183634 | 60721 | 56619 | 37.888 |
| Terser names | 173860 | 58800 | 54818 | 87.253 |
| Terser syntax | 176837 | 59578 | 55704 | 157.126 |
| Terser full | 167741 | 57854 | 54085 | 193.511 |

Terser exposes narrower switches. Its compressor changes output even with its defaults
disabled, so the control runs the compressor with all optional passes off. Each other row
turns on just one group, without mangling.

| Pass group | Raw bytes | gzip | Brotli | ms |
| --- | ---: | ---: | ---: | ---: |
| Control | 183555 | 60691 | 56601 | 58.902 |
| Evaluate constant expressions | 183555 | 60691 | 56602 | 59.080 |
| Dead code, unused bindings and side effects | 183540 | 60685 | 56596 | 84.894 |
| Simplify expressions and control flow | 179239 | 60118 | 56112 | 65.277 |

These savings are not additive. Folding a condition may enable a later pass to remove a
branch. The bundler had already selected the production branches and shaken the graph.
In a separate comparison, switching off esbuild's graph tree shaking produced 65,197
Brotli bytes instead of 65,019, although the raw output was 898 bytes smaller. Bundle
times were 11.403 and 11.262 ms respectively. That comparison includes changes to chunk
layout and references. It says little about a library with many unused exports.

### CSS

| Engine and options | Raw bytes | gzip | Brotli | ms |
| --- | ---: | ---: | ---: | ---: |
| Input | 13382 | 3320 | 2893 | |
| esbuild compact | 10114 | 2931 | 2479 | 1.400 |
| esbuild full | 10076 | 2918 | 2469 | 1.783 |
| Lightning CSS full | 9239 | 2853 | 2430 | 0.437 |

Lightning CSS saved another 49 Brotli bytes over compact esbuild. It does not expose an
equivalent independent whitespace switch here. These results do not justify reordering
rules or merging distant selectors. Start with the [CSS printing rules](css-compiler.md#5-print-once-and-keep-the-origin-of-every-edit).

All engines kept the same CSS Module names. The roster uses names rendered by Ruby. The
board looks up `priority_${priority}` at runtime, including `priority_low`, which has no
selector. A shorter naming scheme would need the same deterministic rule for a scope and
local name in Ruby, JavaScript and CSS. A table of selectors in the current bundle cannot
satisfy that contract. No class shortening saving is included here.

### Browser and cache

The [browser trial](../../benchmarks/flyrail/trials/minify/browser.mjs) ran the five existing
interaction and computed style checks against 25 variants. All 125 passed. Each comparison
changes only JavaScript or only CSS. Seven fresh Chromium contexts per measured variant
loaded the board over loopback with Brotli. The figures below are medians in milliseconds.

| Changed from input | Background parsing | Module compilation | Module evaluation | CSS parsing | Board ready |
| --- | ---: | ---: | ---: | ---: | ---: |
| Neither | 2.542 | 0.060 | 2.267 | 0.064 | 13.1 |
| esbuild JS full | 2.239 | 0.056 | 2.168 | 0.061 | 12.5 |
| Oxc JS full | 2.204 | 0.056 | 2.151 | 0.059 | 12.3 |
| SWC JS full | 2.279 | 0.053 | 2.130 | 0.062 | 13.2 |
| Terser JS full | 2.230 | 0.055 | 2.168 | 0.059 | 12.4 |
| esbuild CSS full | 2.557 | 0.059 | 2.196 | 0.059 | 13.0 |
| Lightning CSS full | 2.554 | 0.059 | 2.207 | 0.057 | 14.6 |

Chromium's `V8CompileDuration` counter read zero for streamed modules. Instead the trial
sums the elapsed trace spans for `v8.parseOnBackgroundParsing`, `v8.compileModule`,
`v8.evaluateModule` and `ParseAuthorStyleSheet` separately in the page renderer. Spans
can overlap. Do not add them or equate module evaluation with all application work. The
board's own ready mark ranged from 12.5 to 18.5 ms without minification and 12.1 to
14.1 ms with Oxc. This does not establish a user visible winner.

The cache trial opened the lazy panel in four new tabs sharing each variant's HTTP cache.
It counts actual asset response bodies, not HTML or headers. esbuild used its own CSS
minifier. The other three used Lightning CSS.

| Full JS | Cold Brotli bytes | Repeat | Edited details label | Then edited badge colour |
| --- | ---: | ---: | ---: | ---: |
| esbuild | 50395 | 0 | 4668 | 680 |
| Oxc | 49163 | 0 | 4541 | 685 |
| SWC | 49518 | 0 | 4542 | 685 |
| Terser | 49766 | 0 | 4584 | 685 |

Changing the lazy panel fetched its new chunk and the board entry that referenced it.
Changing the colour fetched only the board stylesheet. All four reused the shared chunks.
The trial reused unmodified inputs, hashed entries by response and used esbuild's chunk
names within each variant. It did not test switching minifiers across releases.

### Implications for Flyrail

Retain token boundaries, line breaks that affect parsing, source spans, scopes, binding
sites and references. Resolve each reference before assigning a short name. Preserve
public names and handle observable function names, shadowing, shorthand properties and
direct `eval` before enabling mangling. A single parse does not require emitting text
before the scope is known. Keep effect and reachability analysis in the shared compiler
rather than relying on a production minifier to discover dependencies.

For the next JSX experiment, compare readable and compact output with identical bindings,
source locations and execution. Measure the cost of tracking scopes before taking on a
general expression optimiser.

### Reproduce the minifier trial

Apple M5 Pro, Darwin 27.3.0 arm64, Node 26.15.1, Chromium 161.0.8219.4, npm esbuild
0.28.2, Oxc 0.165.1, SWC 1.16.32, Terser 5.51.4 and Lightning CSS 1.33.0.
The [benchmark lock](../../benchmarks/flyrail/pnpm-lock.yaml) pins the packages.
Use the existing Rust CSS and Playwright prerequisites and a new JSON filename.

```sh
pnpm --dir benchmarks/flyrail install --frozen-lockfile
bundle exec rake compile:local
bundle exec ruby bench.rb flyrail --minify --samples 7 --json tmp/flyrail-minify.json
```

## One parse for readable and compact React modules

**Keep the shared parser and printer for the next trial.** Flyrail took 47 µs to turn
ten JSX files into compact JavaScript. Oxc took 94 µs. Flyrail's output cost an extra
211 bytes after Brotli. For readable plain JavaScript, the two took about the same time.
These are small application modules. We have not measured a complete replacement for
esbuild, or shown that anyone would notice the difference on a Rails request.

### What the parser keeps

The [Rust parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) can still
collect dependencies alone. When asked for output it records tokens with their source
offsets, the scope they belong to and the role each name plays. The
[JSX reader](../../benchmarks/flyrail/trials/javascript/src/flyrail/jsx.rs) replaces
elements with calls to the [automatic React runtime](https://react.dev/blog/2020/09/22/introducing-the-new-jsx-transform).
It chooses `jsx` or `jsxs` once it knows how many children the element has. A component
name is a reference. In `View.Header`, only `View` is a reference. In `styles[priority]`
both names can change, but in `styles.priority` the property must not change.

The [printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs) resolves names
after parsing so that a closure can refer to a declaration that comes later. It counts
121 bindings and 200 resolved references in JavaScript, 97 and 157 in JSX. Compact mode
keeps module names, expands shorthand where needed and leaves names alone in files that
reference `eval`. It keeps JavaScript line breaks rather than trying to infer which ones
can go. Both outputs use the same JSX calls, bindings and imports. Neither needs a full
syntax tree or a second parse. A normal request would print just one form.

### Native transformation times

The [driver](../../benchmarks/flyrail/trials/javascript/run.mjs) runs the 11 JavaScript
files (9,170 bytes) and 10 JSX files (8,114 bytes) from the five fixtures. Each time is
for a whole group, one file at a time. The compact rows include identifier shortening
but no separate expression compressor. Brotli uses quality 9 on each module separately.

| Input | Engine | Readable µs, median / p95 | Compact µs, median / p95 | Compact bytes | Compact Brotli |
| --- | --- | ---: | ---: | ---: | ---: |
| JS | Flyrail | 40.00 / 60.18 | 40.02 / 52.10 | 7254 | 3451 |
| JS | Oxc | 40.47 / 62.44 | 47.32 / 68.62 | 6635 | 3271 |
| JS | esbuild | 2189 / 3304 | 2315 / 3603 | 6676 | 3340 |
| JSX | Flyrail | 49.38 / 69.37 | 47.03 / 69.83 | 6612 | 3208 |
| JSX | Oxc | 74.15 / 103.83 | 94.46 / 136.34 | 5937 | 2997 |
| JSX | esbuild | 2723 / 3615 | 2780 / 3609 | 6003 | 3044 |

The [Oxc adapter](../../benchmarks/flyrail/trials/javascript/src/oxc_emit.rs) checks
syntax and semantics and reuses its allocator. The
[Go adapter](../../benchmarks/flyrail/trials/javascript/esbuild/emit.go) calls the pinned
fork's public `api.Transform` once per file. That includes setup and linking work the
two Rust trials do not do. Oxc and esbuild accept far more syntax and can shorten more
names. Do not apply the ratio against `Transform` to an esbuild bundle or an incremental
build.

| Flyrail work included | JS median µs | JSX median µs |
| --- | ---: | ---: |
| Discover dependencies | 16.47 | 14.82 |
| Also record tokens, lower JSX and resolve names | 30.40 | 33.18 |
| Also print both forms from that one parse | 48.71 | 65.21 |

These are separate measurements of cumulative work. Recording and resolving the plan
roughly doubled the cost of discovery. Printing both forms together cost less than
running the compiler once for each form. The driver checks that the bytes match.

### What ran

The [browser trial](../../benchmarks/flyrail/trials/javascript/browser.mjs) served each
compiler's emitted modules unchanged. Only the vendor packages went through npm esbuild.
All six variants passed both counter and board in Chromium. Each page requested one
stylesheet from the [Rails fixture](../../benchmarks/flyrail/trials/minify/inputs.rb).
The board kept the computed `priority_low` class even though the stylesheet does not
define it. The details module and its CSS Module proxy loaded only after the click.
Both modes used production React 18.3.1 to isolate the printer. This does not test
React's development warnings, a Flyrail linker or automatic chunk selection.

Nine JavaScript probes ran for every variant, including shadowing, default arguments,
destructuring, closures, direct `eval` and a line break inside a comment after `return`.
A separate React probe exercised fragments, spreads, keys, entities and a helper name
collision. Flyrail also checked inferred function names, a mismatched tag after a
multibyte character and generated byte offsets for a renamed component. Those offsets
are not browser source maps.

**Next test:** run more valid and invalid modules against a reference parser and execute
both outputs before adding more optimisations. The known gaps include Unicode identifiers,
class fields, invalid arrow parameters and duplicate declarations. The JSX reader handles
only a subset of named entities. The name allocator deliberately does not reuse short
names across scopes. The nine probes do not establish that every rename is safe.

### Reproduce the JSX trial

Apple M5 Pro, Darwin 27.3.0 arm64, Rust 1.100.1, Oxc 0.165.1, Go 1.27.5,
esbuild-internal v0.28.2-9b682755 and Chromium 161.0.8219.4. Use the same prerequisites
as the minifier trial. Each of 24 samples averages 32 warm passes for Rust or three for
Go after three warmups. The order rotates. Native timers exclude process startup, JSON,
file reads, producing offset tables, compression, Rails and browser checks.

```sh
bundle exec rake compile:local
bundle exec ruby bench.rb flyrail --jsx --samples 24 --json tmp/flyrail-jsx.json
bundle exec ruby bench.rb flyrail --javascript --samples 1
```

## Differential testing of Flyrail modules

**Class syntax is the next priority for application coverage.** Flyrail transformed
1,054 of 1,425 valid modules from eight local Rails and gem checkouts. Of the 371 it
rejected, 281 had their first diagnostic immediately after `class`. Another 44 stopped
after `get`, `set` or `async`, and 35 stopped at a JSX entity. These counts describe
the first failure in each file. They do not predict how many files will work once we
fix it.

### What Flyrail accepted

The [driver](../../benchmarks/flyrail/trials/javascript/differential.mjs) compared 10,376
inputs. The two error columns count valid inputs Flyrail rejected and invalid inputs it
accepted. An accepted input produced both outputs. Acceptance alone says nothing about
their behaviour.

| Source | Valid | Rejected valid | Invalid | Accepted invalid |
| --- | ---: | ---: | ---: | ---: |
| TC39 parser cases as modules | 1793 | 244 | 1587 | 970 |
| Generated JavaScript | 1937 | 415 | 1033 | 427 |
| Generated JSX | 2096 | 316 | 483 | 97 |
| Public application modules | 21 | 0 | 0 | 0 |
| Local JavaScript | 689 | 297 | 1 | 0 |
| Local JSX | 736 | 74 | 0 | 0 |

The [inputs](../../benchmarks/flyrail/trials/javascript/inputs.mjs) include `pass`, `fail`
and `early` from the [TC39 parser tests](https://github.com/tc39/test262-parser-tests/tree/0e808c74fbec780646434cad17bb22dc52461003).
We omitted `pass-explicit`, which repeats the valid programs with extra parentheses.
The 2021 corpus includes scripts. We asked [V8](https://nodejs.org/api/vm.html#class-vmsourcetextmodule)
to parse each input as a modern ES module, so the original directory names are not verdicts.
This is not a Test262 conformance score. A local file that fails module parsing may still
work as a script.

For JavaScript, the reference was V8. On generated JavaScript, Oxc differed from V8
on 22 inputs and esbuild on 75. For JSX, we required Oxc and the pinned esbuild fork
to agree on acceptance and, for execution, on the result. The generated JSX families
target their common behaviour. Disagreements are reported separately. We did not run
the TC39 programs or private application modules. We parsed both outputs for every
valid input Flyrail accepted.

### Why running both forms matters

The [JavaScript cases](../../benchmarks/flyrail/trials/javascript/js-cases.mjs) and
[JSX cases](../../benchmarks/flyrail/trials/javascript/jsx-cases.mjs) combine syntax
features in small programs. They test values, thrown errors, evaluation order and React
element properties. They are not a random sample of application code.

The first run found three kinds of output failure:

* Compact mode produced invalid syntax for 11 generated programs and two TC39 cases.
  It treated jump labels as lexical references, missed Unicode line breaks in comments
  and joined a regular expression to `instanceof`.
* Six more JavaScript programs changed results only in compact mode. Renaming changed
  inferred function names and the target of a `var` initializer inside `catch`.
  The lexer also read past a Unicode line separator at the end of a line comment.
* Both forms changed the same 36 JSX results. They replaced significant tabs with
  spaces or retained a line separator as a child. Comparing only the two forms with
  each other missed every one.

After correcting those cases, both forms matched the reference for all 1,522 JavaScript
and 1,780 JSX programs Flyrail could transform. All the valid inputs it accepted produced
syntactically valid modules in both modes. The separate Chromium run passed 12 application
checks, including lazy loading and CSS Modules. None of this covers the programs Flyrail
rejected. The driver fails on invalid output or changed results and reports parser
acceptance gaps separately.

### Native time on matching programs

| Input | Programs | Source bytes | Flyrail readable ms | Oxc readable ms | Flyrail compact ms | Oxc compact ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| JavaScript | 1521 | 346607 | 3.074 | 3.320 | 3.165 | 3.496 |
| JSX | 1780 | 1666197 | 10.628 | 13.267 | 11.138 | 18.138 |

These are medians of nine whole batches on the M5 Pro, with three warmups per sample
and rotating order. Only programs accepted by all three compilers with matching
observations qualify. One JavaScript program that ran under V8 did not qualify.
The JSX programs include repeated observation helpers. The timers exclude process
startup, JSON, compression, execution and linking. Flyrail still does fewer checks,
so these times do not predict performance with complete validation.

**Next experiment:** implement class declarations and expressions, including fields,
static blocks, methods and private names. Check computed keys and initialisation order
against V8. Rerun the same local corpus and measure how many complete files now pass.
Track invalid assignments, bindings and exports separately. Accepting invalid source
without a diagnostic is still a release blocker.

### Reproduce the differential trial

Use the previous trial's prerequisites and Node 26.15.1. The driver fetches the pinned
archive and verifies its SHA-256. Set `FLYRAIL_GRAMMAR` to a local copy to run offline.
Optionally set `FLYRAIL_APPS` to checkout roots separated by the host path delimiter.
That adds tracked `.js`, `.mjs` and `.jsx` files under `app` and `lib`, excluding
`node_modules` and `vendor`. The report uses numbered paths and fixed diagnostic
categories for local files. It includes the source of generated failures for replay.

```sh
bundle exec ruby bench.rb flyrail --differential --samples 9 --json tmp/flyrail-differential.json
```

## Native classes in Flyrail

The [class parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/members.rs)
keeps declarations, expressions, inheritance, fields, methods and static blocks in source
order. The browser runs [class initialisation](https://tc39.es/ecma262/#sec-runtime-semantics-classdefinitionevaluation).
Flyrail does not turn fields into constructor assignments or private names into helper calls.
It resolves forward references to private names, checks accessor pairs and distinguishes
a method's parameter defaults from its body. Object literals share the method parser.

### Application coverage

We repeated the previous trial on the same eight checkouts. A pass means Flyrail transformed
the complete file and both outputs parsed as modules. We did not execute application code.

| Valid local modules | Before | With classes | Total |
| --- | ---: | ---: | ---: |
| JavaScript | 392 | 689 | 689 |
| JSX | 662 | 694 | 736 |
| All | 1054 | 1383 | 1425 |

All 329 gains were new passes. No previously accepted valid file regressed. Six checkouts
passed in full. The other two had 42 JSX rejections. The first error was an unsupported
entity in 37 files and an attribute the parser could not read in five. Fixing the first
error may expose another. One more input failed the reference module parse and is not
in the table.

### Behaviour and errors

The [differential driver](../../benchmarks/flyrail/trials/javascript/differential.mjs)
now requires all 113 dedicated class programs to execute and all 90 invalid class heads
and elements to fail. Both outputs matched V8 on the class programs, including computed
names, static initialisation, inheritance and private access. All 86 generated JSX component
cases ran, including the 12 that previously failed to parse.

One wider case exposed a compact printing difference. Adding a value to `class {}` coerced
the class to a string. Removing the space before `{` changed the result. The printer now
keeps a word separator there. This does not guarantee identical `Function.prototype.toString()`
results for arbitrary minified programs.

Both outputs matched the references on all 1,921 JavaScript and 1,930 JSX programs that
ran. Across all 10,376 inputs, Flyrail rejected 268 of 7,272 valid modules and accepted
973 of 3,104 invalid ones, down from 1,494. It still accepted all 53 invalid assignment
targets, 10 of 48 invalid bindings and 45 of 101 invalid cases in the module family.
The separate runs passed 34 dependency probes, 72 scope checks and 12 Chromium checks.

### Native time with the larger sample

| Input | Programs | Source bytes | Flyrail readable ms | Oxc readable ms | Flyrail compact ms | Oxc compact ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| JavaScript | 1920 | 439032 | 3.740 | 3.899 | 3.930 | 4.372 |
| JSX | 1930 | 1839688 | 12.030 | 14.249 | 12.218 | 19.533 |

These are nine sample medians using the command above. The batches grew, so comparing
their totals with the earlier run would not measure the cost of class support. On the
unchanged fixtures with `--jsx --samples 24`, readable JavaScript took 42.15 µs in Flyrail
and 40.32 µs in Oxc. Compact JSX took 44.34 µs and 76.07 µs respectively. Neither trial
measures Rails request time, bundling or tree shaking.

**Next experiment:** close the JSX entity and attribute gaps, then run the same checkouts
again. Treat assignment target and module validation as separate correctness work before
using Flyrail in an application.

## JSX text and attributes in Flyrail

**Both outputs parsed for every valid module in all eight checkouts.** The same survey
now passes 689 of 689 JavaScript files and 736 of 736 JSX files. One additional file
still fails the reference ES module parse. We did not execute private code, resolve its
imports or build the applications.

The 37 entity failures needed more than the six names in the first parser. The
[JSX grammar](https://github.com/facebook/jsx/blob/main/spec.emu) uses the
[252 HTML 4 names](https://www.w3.org/TR/1999/REC-html401-19991224/sgml/entities.html),
not the full HTML 5 list. Flyrail also recognises `&apos;` like both reference compilers.
A separate probe put all 253 names in both a quoted attribute and a child. Both outputs,
Oxc and esbuild produced the same characters. Unknown names stay literal, `&amp;lt;`
decodes only once and strings inside JavaScript expressions do not undergo JSX decoding.

The other five files had lint comments inside start tags. The
[JSX parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/jsx.rs) now skips
comments between tokens in a tag but keeps comment text in quoted attributes and children.
It accepts elements and fragments as attribute values and checks tag and attribute names
separately. Component names and JavaScript bindings share Unicode identifier rules.

### Execution and validation

All 2,096 valid generated JSX programs ran, up from 1,930. Both forms agreed with Oxc
and esbuild in every case. The [driver](../../benchmarks/flyrail/trials/javascript/differential.mjs)
now requires that result and rejection of all 292 malformed element cases. Flyrail still
accepted 38 invalid JSX programs involving expressions or how an element was used.

Across the 10,376 inputs, 30 valid modules still failed to transform. Both forms matched
the references on all 4,020 generated programs that ran. Flyrail accepted 922 of 3,104
invalid inputs, down from 973. It rejected 52 more malformed JSX inputs but accepted
[one additional identifier](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/fail/c060a3014ad24dfd.js).
Flyrail and Oxc use [Unicode 18 tables](https://github.com/oxc-project/unicode-id-start/blob/main/CHANGELOG.md)
and accepted U+2B81E. Node 26.15.1 reported Unicode 17 and rejected it. We kept the
runtime's verdict. The separate runs passed 36 dependency probes, 72 scope checks and
12 Chromium checks.

### Native time

| Input | Programs | Source bytes | Flyrail readable ms | Oxc readable ms | Flyrail compact ms | Oxc compact ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| JavaScript | 1923 | 439214 | 3.801 | 3.726 | 4.008 | 4.253 |
| JSX | 2096 | 1972912 | 12.871 | 14.114 | 13.061 | 19.468 |

These are medians of nine samples on the larger common batches. On the unchanged
`--jsx --samples 24` fixtures, Flyrail's compact JSX median rose from 44.34 to 47.45 µs.
Oxc took 75.74 µs. Readable JavaScript took 44.16 µs in Flyrail and 39.56 µs in Oxc.
The application coverage gain did not make every transform faster.

**Next experiment:** reject invalid assignment targets, including destructuring,
updates and JSX in assignment positions. Require the valid equivalents to keep their
results in both modes. The current parser accepts all 53 invalid assignment targets in
the JavaScript family.

## Assignment targets in Flyrail

Flyrail rejected all 53 invalid JavaScript assignment targets, 48 invalid patterns
and 11 invalid JSX targets in the existing corpus. The JSX cases now have their own
group. No inputs were added or removed. Both forms still parsed for all 1,425 valid
modules across the eight checkouts. We did not run those applications.

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/targets.rs) keeps
enough information to tell a binding from a write without building an AST. For example,
`[box.value] = source` writes a property, but `let [box.value] = source` cannot declare
one. A shorthand default like `{ x = 1 }` needs a pattern context. A rest element must
come last in a pattern, even though a spread can appear anywhere in an array literal.

An optional chain cannot receive a write. Parentheses can end the chain, so
`obj?.child.count++` fails but `(obj?.child).count++` parses. The latter still throws
if the grouped expression returns `undefined`. Similarly, a JSX element cannot be a
target, but a property of the resulting value can be. The compiler leaves evaluation
and any runtime errors to JavaScript.

### Checks

* Both outputs matched the references for all 4,020 generated programs that ran,
  including 88 destructuring programs and 70 optional chain and assignment programs.
* A separate cross check paired 34 expressions with 16 assignment operators and six
  update, loop and destructuring contexts. Discovery and transformation each agreed
  with V8 on all 242 valid and 506 invalid combinations.
* The fixture runs passed 37 dependency probes, 90 scope checks and 12 Chromium checks.
  They also checked 19 invalid writes in both parser paths.

Across the same 10,376 inputs, Flyrail accepted 440 of 3,104 invalid inputs, down
from 922. It rejected 31 of 7,272 inputs that the references accepted, up from 30.
The difference was [a write to a call result](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/fail/a8beb1480f385441.js).
V8 parsed `func() = 4`. In a separate module with a defined function, V8 called it
once and then threw `ReferenceError`. Flyrail, Oxc and esbuild rejected the source.
We kept the V8 parse verdict in the denominator.

### Cost on the same programs

Median native times in milliseconds for nine samples, using the previous JSX trial's
1,923 JavaScript programs and 2,096 JSX programs.

| Batch | Flyrail before | Flyrail now | Oxc now |
| --- | ---: | ---: | ---: |
| JavaScript readable | 3.801 | 4.114 | 3.833 |
| JavaScript compact | 4.008 | 4.353 | 4.319 |
| JSX readable | 12.871 | 14.242 | 14.301 |
| JSX compact | 13.061 | 14.461 | 19.770 |

On the unchanged application fixtures with 24 samples, Flyrail's compact JSX time
rose from 47.45 to 49.71 µs. Oxc took 75.26 µs. These measurements include parsing
and printing, not linking or Rails requests. They do not isolate which checks cost most.

**Next experiment:** validate module declarations and exports. Flyrail still accepts
43 invalid programs in the JavaScript module family. Check duplicate exports, missing
local bindings and reexports before relying on that information for tree shaking.

## Module declarations and exports in Flyrail

Both dependency discovery and transformation passed all 162 dedicated module cases.
Flyrail rejected all 101 invalid declarations and all 21 misplaced declarations. All
40 valid modules ran in both modes, including four previously rejected programs that
export a binding under a quoted name before declaring it.

The [module parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/modules.rs)
checks the distinction between `export { item }` and `export { item } from './other.js'`.
The first needs a binding somewhere in the current module. The second needs no local
binding. Both introduce the public name `item`, which cannot be exported twice.
A plain `export *` does not name individual exports. The parser also checks import
bindings, names introduced by destructuring and duplicate import attribute keys.

The [linked probe](../../benchmarks/flyrail/trials/javascript/differential.mjs)
ran three modules together in V8. It read a counter through five paths, changed it
through a re-exported function and checked that all five reads saw the new value.
The original source, readable output and compact output agreed. V8 linked the modules,
not Flyrail. Detecting a missing export in another file or an ambiguous name from two
star exports still requires a linker. These checks do not implement tree shaking.

### Coverage and cost

Both outputs parsed for all 1,425 valid application modules across eight checkouts.
The survey did not execute private application code. Across the same 10,376 inputs,
Flyrail rejected 27 valid modules, down from 31, and accepted 242 invalid inputs,
down from 440. All 4,024 generated programs that ran matched the references.
The fixture runs passed 40 dependency probes, 90 scope checks and 12 Chromium checks.
Both parser paths also rejected 17 additional invalid modules.

Median native time over nine samples, excluding linking and execution:

| Input | Programs | Source bytes | Flyrail readable ms | Oxc readable ms | Flyrail compact ms | Oxc compact ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| JavaScript | 1927 | 439704 | 4.777 | 4.193 | 4.939 | 4.926 |
| JSX | 2096 | 1972912 | 16.959 | 15.099 | 16.395 | 21.218 |

On the unchanged fixtures with 24 samples, Flyrail's compact JavaScript median rose
from 46.72 to 49.93 µs and compact JSX from 49.71 to 53.69 µs. Oxc took 45.42 and
79.68 µs respectively. These runs do not isolate the cost of module validation.

**Next experiment:** profile binding lookup and allocation on the unchanged fixtures.
Measure discovery separately from transformation. Check whether the module parser and
compact printer can share binding information without making discovery build a print plan.
Keep the module and linked behaviour checks as requirements.

## Where Flyrail spends time on names and allocations

Keep discovery independent of the print plan. The parser and minifier do register
some of the same names, but sharing the parser's table did little for the fixtures
and slowed compact output on the JavaScript sample from the Rails apps.

### What changed before printing

The two 24 sample runs on either side of `b949108a4c` used the same application
fixtures. Each time below is the median for the whole group in microseconds.
Planning includes parsing and name resolution. Compact output includes planning.

| Group | Discovery before | Discovery after | Plan before | Plan after | Compact before | Compact after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 11 JavaScript files | 22.85 | 26.20 | 37.10 | 40.42 | 46.72 | 49.93 |
| 10 JSX files | 20.82 | 24.43 | 38.54 | 42.41 | 49.71 | 53.69 |

Discovery already took about 3.5 µs longer per group. It never calls
[`Plan::resolve`](../../benchmarks/flyrail/trials/javascript/src/emit.rs).
The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) builds
[module tables](../../benchmarks/flyrail/trials/javascript/src/flyrail/modules.rs)
in both paths. Replaying just the declarations and exports in order, including table
creation and disposal, took 1.29 µs for JavaScript and 1.42 µs for JSX. The replay
excluded parsing. Neither group had pending local export checks. The table costs
alone do not explain the full difference between runs.

### Binding work and heap use

A separate build timed the stages of one compact transform. Each row covers the same
group as above. The timers add overhead, so compare stages within this run only.

| Group | Parse and record tokens µs | Resolve names µs | Compact print µs |
| --- | ---: | ---: | ---: |
| JavaScript | 27.79 | 11.73 | 8.65 |
| JSX | 31.21 | 10.58 | 10.58 |

The parser recorded 44 module bindings in JavaScript and 53 in JSX. The resolver
entered all 97 again. It also handled 121 nested declarations. Looking up declarations
and reads took 525 probes in JavaScript and 472 in JSX, including 260 probes at module
scope across both groups. The printer itself reads the replacement from each token.
It does not parse again or look names up.

An allocation counter around the Rust system allocator measured successful fixture
runs without source maps. Calls include reallocations. Bytes count the full requested
size on each call, not peak memory or bytes copied.

| Group | Discovery calls | Discovery bytes | Compact calls | Compact bytes | Of which token buffers | Of which resolver table |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| JavaScript | 33 | 4,816 | 135 | 178,542 | 146,496 | 11,212 |
| JSX | 32 | 5,588 | 128 | 255,202 | 227,264 | 8,112 |

Token buffers accounted for 82% and 89% of requested bytes but grew only three times,
all in JSX. Doubling their starting capacity removed those three reallocations and
made both groups slower. Reserving eight scopes instead of one saved 36 allocation
calls across the fixtures without a consistent time saving.

### What helped on the fixtures and in applications

Each cell shows the median percentage change in compact time from the matching
control in the same round. Negative means faster. The application columns use a
fixed random sample of 64 files of each kind from the eight checkouts. They cover
429,485 bytes of JavaScript and 105,599 bytes of JSX.

| Change tested alone | Fixture JS | Fixture JSX | Application JS | Application JSX |
| --- | ---: | ---: | ---: | ---: |
| Reuse module locals in the resolver | −1.3% | −2.0% | +5.8% | −2.3% |
| Search a list of names in each scope | −8.9% | −7.9% | +14.7% | −4.2% |
| Switch each list to a hash table at its ninth binding | −8.2% | −5.0% | −0.8% | −4.1% |
| Reserve eight scopes | −2.4% | +0.3% | 0.0% | −1.1% |
| Double initial token capacity | +12.7% | +6.2% | Not timed | Not timed |

A function that declared and then read 512 locals took 6.9 times as long with a
linear search as with the current hash table. Switching to hashing limited the
slowdown to 5.8% there, but cost 15.6% at nine names. The switch beat the control
in only 13 of 21 application JavaScript rounds and 15 of 21 JSX rounds. Neither
application result rules out noise. Replacing the module hash tables with ordered
trees also gave small fixture changes, about 2% faster in discovery.

### Method and checks

The profile used temporary Rust release builds of `b949108a4c` on an Apple M5 Pro
with Rust 1.100.1, one code generation unit and full link time optimisation.
The [existing runner](../../benchmarks/flyrail/trials/javascript/run.mjs) supplied
the files. The smaller profiling executable omitted the other engines. Its control
differed from the normal binary by about 3% on compact output, so all comparisons
use the same profiling harness. The timing builds had no allocation counters.
Each round randomised variant order. Fixture comparisons used 32 rounds of 64
passes, application comparisons 21 rounds of three passes, and the isolated table
replay 25 rounds of 1,024 passes. Times exclude input decoding, linking and Rails.

All variants in the table matched the original dependency lists, both outputs,
location maps and counts on the 21 fixtures. The bounded lookup matched the control
on all 5,549 generated cases and all 1,426 checkout inputs, including rejections.
Sharing module locals changed one binding count on an already misclassified invalid
program, `if (1) async function f() {}`. Private application code was never executed.

**Next experiment:** reduce the size of each recorded token without changing how
the parser resolves names. Measure requested bytes and elapsed time separately.
Keep the wide scope cases and the Rails samples. A smaller buffer alone does not
prove a faster transform.

## Smaller tokens in Flyrail

Keep the 40 byte token in the JavaScript trial. It reduced the bytes requested
during compact transformation by about a third on the Rails samples without adding
allocation calls. The 24 byte token saved more bytes but made several transforms
slower.

The [print plan](../../benchmarks/flyrail/trials/javascript/src/emit.rs) still keeps
a direct reference to the token text. It now stores the original byte offset, the
length of the preceding whitespace and comments, and the scope index as 32 bit
values. The printer reads that gap from the source, even when it moves a JSX key.
Two flags share a byte. Another byte holds the replacement letter, or zero if the
name stays unchanged. The trial rejects modules over 4,294,967,295 bytes or scope
indices outside that range rather than truncating them. Discovery builds no plan.

The 24 byte alternative also replaced source text references with lengths. It used
a separate array for generated JSX, quoted text and indentation. On the Rails JSX
sample that array added 326 allocation calls for a saving of just 64,832 bytes
compared with the 40 byte version.

### Allocation and time

Each row covers the same files as the previous profile. The byte columns count all
heap requests during compact transformation, including the full size requested on
each reallocation. They do not measure peak memory. Time columns show the median
change relative to the 64 byte control in the same round. Negative means faster.

| Input | Original bytes | 40 byte layout | 24 byte layout | Time change at 40 | Time change at 24 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Fixture JS | 178,542 | 123,606 | 87,246 | −1.2% | +6.3% |
| Fixture JSX | 255,202 | 169,978 | 167,930 | −9.1% | +1.4% |
| Rails JS | 15,500,473 | 10,215,145 | 6,693,129 | −3.0% | +1.3% |
| Rails JSX | 2,008,594 | 1,375,522 | 1,310,690 | −2.3% | +2.5% |

The 40 byte layout beat the control in 19 of 21 compact Rails JS rounds and 15 of
21 Rails JSX rounds. The middle half of the JSX changes ranged from 5.9% faster to
0.2% slower. Readable output took 3.4% less time on Rails JS and 2.3% less on JSX.
The function with 512 locals took 4.8% less time in compact mode. Discovery requested
the same number of bytes in every layout. The timings do not establish that CPU
cache behaviour caused the differences.

The isolated Rust builds used the preceding profile's machine, compiler and release
settings. Timed builds ran without allocation counters. Each round randomised build
order. The fixtures used 32 rounds of 64 passes, the Rails samples 21 rounds of three
passes and the wide scopes 17 rounds of 64 passes. No Rails request was timed.

### Behaviour checks

Both alternatives matched the control on all 10,376 inputs. The comparison included
dependency lists, diagnostics, binding and reference counts, both output strings
and their byte location maps. Five extra cases covered Unicode, moved JSX keys,
long comments, long strings and 65,540 sibling blocks. The application files were
not executed. The regular differential run had the same 27 valid inputs rejected
and 242 invalid inputs accepted. All 4,024 executed programs matched the references.
The fixture runs passed 40 dependency probes, 90 scope probes and 12 Chromium checks.

**Next experiment:** measure the cost of allocating a fresh token buffer for each
file against reusing storage within one batch. Include a single file and a large
file followed by small files. A large allocation retained for the rest of a batch
can raise peak memory even if the allocator receives fewer requests.

## Reusing token storage within a batch

Keep one empty token buffer of at most 128 KiB between files in the Flyrail trial.
Reusing storage reduced allocation traffic on every group of files measured. The
time saving was smaller and depended on the input. A single file gets no benefit.

The [runner](../../benchmarks/flyrail/trials/javascript/src/lib.rs) starts each
pass with an empty [batch](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs).
After printing, the [plan](../../benchmarks/flyrail/trials/javascript/src/emit.rs)
drops the tokens and returns only the storage. Each module gets fresh scopes,
bindings, helpers and diagnostics. A failed parse or failed name resolution drops
the unfinished plan. Discovery never requests a token buffer. Nothing survives
the batch or needs a separate process.

### Cost on the existing samples

The table compares fresh allocation with capped reuse for compact output. Requested
bytes include the full new size of each reallocation. The last column is the median
time change within paired rounds. Negative means faster.

| Input | Calls before | Calls after | Bytes before | Bytes after | Time change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Single JS file | 11 | 11 | 16,942 | 16,942 | +0.6% |
| Single JSX file | 16 | 16 | 18,772 | 18,772 | +0.8% |
| 11 fixture JS files | 135 | 127 | 123,606 | 74,926 | +0.6% |
| 10 fixture JSX files | 128 | 119 | 169,978 | 87,258 | 0.0% |
| 64 Rails JS files | 946 | 899 | 10,215,145 | 9,502,465 | −0.8% |
| 64 Rails JSX files | 1,057 | 999 | 1,375,522 | 588,282 | −2.9% |

The Rails JSX batch was faster in 18 of 21 compact rounds. Readable output took
3.8% less time on Rails JSX and 0.8% more on Rails JS. Across eight more shuffled
batches of 64 application files, requested bytes fell by 22.8% to 61.7%. Six had
faster compact medians. Changes ranged from 4.4% faster to 0.7% slower.

### Why cap the buffer

With the largest sampled JS file first (225,314 bytes), followed by the 21 fixtures,
all three policies peaked at 4,979,704 live bytes. Moving the large file to the end
gave the same overall peak. The difference was how much storage stayed live during
the small files when the large one came first.

| Policy | Peak live bytes after the large file | Total requested bytes for the batch |
| --- | ---: | ---: |
| Fresh allocation | 31,325 | 7,972,826 |
| Unlimited reuse | 4,508,437 | 7,739,226 |
| Reuse up to 128 KiB | 32,396 | 7,812,346 |

The cap limits capacity carried into the next file. It does not limit the file size
or guarantee a lower peak. For example, peak live bytes on the JSX fixtures rose
from 31,325 to 31,516. At 40 bytes per token, the cap admits 3,276 slots and rejects
3,277. The trial checked both sides of that boundary. It did not tune the threshold.

### Method and checks

The isolated release builds used the preceding trial's machine and settings.
Each timed pass started empty and dropped its buffer before the next pass. The
single files and fixtures used 32 randomised rounds of 64 passes. Rails and file
order comparisons used 21 rounds of three passes. The eight additional batches
used 15 rounds of three passes. A separate counting build measured live requested
bytes after each allocation, resize and free. It excluded decoded input and dropped
each output after counting its bytes. It did not measure process memory or the
allocator's internal copies. Live bytes returned to zero at the end of each batch.

Both reuse policies matched fresh allocation on all 10,376 inputs, including
dependency lists, output strings, byte location maps, diagnostics and binding
counts. The integrated runner also matched on empty input and on valid modules
mixed with syntax, export and scope errors in both orders. The regular checks
passed all 4,024 execution comparisons, 40 dependency probes, 90 scope probes
and 12 Chromium checks. The 27 valid inputs rejected and 242 invalid inputs
accepted were unchanged. Private application files were not executed.

**Next experiment:** return to parser correctness. The generated JavaScript
corpus still has 26 invalid regular expression cases that Flyrail accepts.
Separate errors in finding the end of a literal from errors in the pattern
or flags before deciding how much validation belongs in the compiler.

## Regular expression literals in Flyrail

Keep literal validation in both discovery and transformation. Of the 30 invalid
generated literals, the old scanner already rejected four. Four more had invalid
flags and the remaining 22 had invalid patterns. Finding the closing slash alone
could not catch those errors.

The [Flyrail lexer](../../benchmarks/flyrail/trials/javascript/src/lexer.rs) finds
the end of a literal and checks its flags. The expression parser still decides
whether `/` starts a literal or means division. In a literal starting with `/=`,
the `=` is part of the pattern. Escaped slashes and slashes in character classes
do not close the literal. All four JavaScript line terminators end the scan with an
error, even after a backslash. See the [ECMAScript lexical grammar](https://tc39.es/ecma262/multipage/ecmascript-language-lexical-grammar.html#sec-literals-regular-expression-literals).

For the [pattern grammar](https://tc39.es/ecma262/multipage/text-processing.html#sec-patterns),
the trial now depends directly on Oxc's standalone
[`LiteralParser`](https://docs.rs/oxc_regular_expression/0.165.1/oxc_regular_expression/struct.LiteralParser.html).
The comparison build already included this crate. Flyrail still parses and prints
the JavaScript itself, but it no longer has an independent implementation of every
syntax check. V8 is the reference for acceptance.

Plain characters, dots, anchors and alternatives need no pattern tree. For more
complex literals, Flyrail passes the body and Unicode mode to the pattern parser,
then discards the tree. It reuses the allocation arena within the file. The compiler
does not evaluate a pattern or try to validate strings passed to `new RegExp()`.

### Coverage and cost

Both paths rejected all 30 invalid generated literals. The 107 valid slash cases
ran in both output modes with unchanged emitted bytes, location maps and dependency
lists. The [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
also checks 30 boundary, flag and pattern examples outside the timing corpus.

Across 10,376 inputs the number of invalid programs accepted fell from 242 to 208.
The other eight corrections came from the TC39 corpus. The same 27 valid inputs
were rejected. All 1,425 valid modules from the eight checkouts still transformed.
No private application code ran. All 4,024 execution comparisons, 40 dependency
probes, 90 scope probes and 12 Chromium checks passed.

The table shows the median percentage change in time within 21 paired rounds
against `bb04a3dac4`. Each round randomised binary order. Negative means faster.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | +1.1% | −1.3% |
| 10 fixture JSX files | 64 | +0.6% | −1.4% |
| 64 Rails JS files | 3 | +1.0% | −1.3% |
| 64 Rails JSX files | 3 | −1.8% | +1.0% |
| 50 generated regexp files | 16 | +48.9% | +26.2% |

On the 50 regexp programs, discovery rose from 32.55 to 48.63 µs and compact
transformation from 60.70 to 77.12 µs. Validation took longer in every round on
that input. The Rails samples do not show a consistent change. These are native
parser and printer times, not request times.

**Next experiment:** check escapes in strings and templates. The generated
JavaScript corpus still has seven invalid string cases and five invalid template
cases that Flyrail accepts. Invalid escapes can be legal inside tagged templates,
so a check that rejects them in every template would break valid programs.

## String and template escapes in Flyrail

The [lexer](../../benchmarks/flyrail/trials/javascript/src/lexer.rs) now checks each
escape in quoted strings and ordinary templates without allocating a decoded string.
The same reader decodes module names and paths. It accepts a lone UTF-16 surrogate
in a JavaScript string, but a path must still be representable as UTF-8. A backslash
followed by CRLF consumes both line break bytes and adds nothing to the string.

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) keeps the
original spelling of a tagged template. A malformed escape makes that segment's
cooked value `undefined`. The tag still receives the raw text. Expressions inside
`${…}` follow ordinary JavaScript rules, including when they contain another
template. See the ECMAScript rules for [string literals](https://tc39.es/ecma262/multipage/ecmascript-language-lexical-grammar.html#sec-literals-string-literals)
and [template literals](https://tc39.es/ecma262/multipage/ecmascript-language-expressions.html#sec-template-literals).

### Coverage and cost

Both parser paths now reject all 12 invalid generated strings and all 14 invalid
templates. Seven strings and five templates previously passed. The change also
caught three strict mode errors, three errors in JSX expressions and 65 invalid TC39
inputs. Two valid TC39 strings with CRLF continuations now pass.

Across 10,376 inputs, invalid programs accepted fell from 208 to 125. Valid programs
rejected fell from 27 to 25. No previously correct classification changed. The
71 valid generated literal cases kept identical dependency lists, output bytes,
location maps and binding counts.

Outside the timing corpus the [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
checks 25 spellings in nine contexts against V8. For valid inputs it compares the
original result with both printed versions, including the raw and cooked segments
and substitution values seen by a tag. All 4,024 regular execution comparisons,
41 dependency probes, 90 scope probes and 12 Chromium checks passed. All 1,425
valid modules across eight Rails checkouts transformed without executing them.

Median time change relative to `371fe7d2fe` within 21 paired rounds, with binary
order randomised in each round. Positive means slower.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | +1.3% | +0.4% |
| 10 fixture JSX files | 64 | +1.7% | +0.7% |
| 64 Rails JS files | 3 | +3.1% | +0.5% |
| 64 Rails JSX files | 3 | +4.5% | 0.0% |
| 71 generated literal files | 16 | +6.7% | +2.6% |

Discovery took longer in all 21 rounds on the literal sample. The middle half of
the paired compact timings on both Rails samples included changes in both directions.
The measurements cover native parsing and printing, not Rails request latency.

**Next experiment:** finish the literal checks with numeric syntax. Flyrail still
accepts eight invalid generated numbers. Check separators, radix prefixes, BigInt
suffixes and where the next token can start without changing how valid numbers print.

## Numeric literals in Flyrail

The [lexer](../../benchmarks/flyrail/trials/javascript/src/lexer.rs) checks digit
runs without converting the source to a number. A separator needs a digit of the
same radix on each side. In module code an initial zero completes the decimal
integer part, so `0.5`, `0e2` and `0n` are legal but `01`, `0_1` and `01n` are not.
A BigInt suffix can only follow an integer. The lexer checks the boundary after
the suffix too, so `1n in obj` cannot be written as `1nin obj`. See the
[ECMAScript numeric grammar](https://tc39.es/ecma262/multipage/ecmascript-language-lexical-grammar.html#sec-literals-numeric-literals).

Both discovery and transformation rejected all 28 invalid generated numbers.
Seven misplaced separators and one BigInt with a leading zero previously passed.
The same change caught three other strict mode cases and 22 TC39 cases with
leading zeros. Across 10,376 inputs, invalid programs accepted fell from 125 to
92. The same 25 valid inputs were rejected. No correct classification changed.

The [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
also compares 137 numeric examples with V8 outside the timing corpus. They include
both cases of each radix prefix, separators within fractions and exponents, BigInts,
property access and a conditional followed by a decimal fraction. For valid examples
it compares the value of the original program with both printed versions.

### Cost and checks

Median change in native time relative to `d03f047373` within 21 paired rounds.
Binary order was randomised in each round. Negative means faster.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | 0.0% | −0.6% |
| 10 fixture JSX files | 64 | −0.4% | −0.9% |
| 64 Rails JS files | 3 | −0.6% | −1.0% |
| 64 Rails JSX files | 3 | −0.9% | −1.1% |
| 71 generated literal files | 16 | +0.4% | −0.3% |

The small differences do not establish a speedup. All five samples kept identical
dependency lists, output bytes, location maps and binding counts. All 1,425 valid
modules from eight Rails checkouts still transformed. Private code was not executed.
The regular checks passed 4,024 execution comparisons, 41 dependency probes,
90 scope probes and 12 Chromium checks.

**Next experiment:** check the 13 invalid generated expressions that Flyrail still
accepts. Five mix `??` with `&&` or `||` without the required parentheses. Seven
put a unary expression on the left of `**`. The last uses `new import("x")`.
Preserve valid grouping and evaluation order in both output modes.

## Expression grouping and constructors in Flyrail

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) now rejects
`a ?? b || c` and `a && b ?? c`. Parentheses must group one of the operations,
not just the middle operand. `a ?? (b || c)` and `(a ?? b) || c` are both valid
and can produce different results. See [binary logical operators](https://tc39.es/ecma262/multipage/ecmascript-language-expressions.html#sec-binary-logical-operators).

A unary expression on the left of `**` needs parentheses. `-x ** 2` is invalid,
but `(-x) ** 2`, `-(x ** 2)`, `++x ** 2` and `x ** -2` are valid. See
[the exponentiation grammar](https://tc39.es/ecma262/multipage/ecmascript-language-expressions.html#sec-exp-operator).

`new import("x")` is invalid. To construct an exported class, use
`new (await import("x")).C()`. Discovery still records `x` as a dynamic dependency.
`new import.meta.C()` does not load a module.

V8 14.6 accepted both `new import("x").C()` and `new import("x")[C]`. Under
[ECMAScript §13.3](https://tc39.es/ecma262/multipage/ecmascript-language-expressions.html#sec-left-hand-side-expressions),
accessing a property of an import call still gives a `CallExpression`. A constructor
there requires a `MemberExpression`. Flyrail and Oxc rejected both examples. The
[differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
checks these two cases against the grammar separately from 78 additional V8 probes.
The operator probes compare values, call order and side effects in both output modes.
The constructor probes parse the examples without loading any modules.

### Coverage and cost

Discovery and transformation rejected all 75 invalid JavaScript expression cases
and all 135 invalid JSX expression cases. This corrected 13 JavaScript and six JSX
cases. Two more invalid programs, `await a ** 2` and `new await x`, now fail too.
Across 10,376 inputs, invalid programs accepted fell from 92 to 71. The same 25 valid
inputs were rejected. No previously correct classification changed.

Median change in native time relative to `2d990f91c6` within 21 paired rounds,
with binary order randomised in each round. Negative means faster.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | −4.7% | −3.0% |
| 10 fixture JSX files | 64 | −4.9% | −3.1% |
| 64 Rails JS files | 3 | −5.3% | −0.6% |
| 64 Rails JSX files | 3 | −3.5% | −2.2% |
| 292 generated printing cases | 16 | −8.1% | −3.5% |

Discovery was faster in 20 of 21 rounds on each Rails sample. These timings compare
two native binaries, not Rails request latency. All five samples kept identical
dependency lists, output bytes, location maps and binding counts. All 1,425 valid
modules from eight Rails checkouts transformed without executing them. The regular
checks passed 4,024 execution comparisons, 42 dependency probes, 90 scope probes
and 12 Chromium checks.

**Next experiment:** check `switch` and `throw`. The parser accepts statements
before the first `case` or `default`, duplicate `default` clauses and `throw;`.
The first of those also accounts for the last invalid JSX input that still passes.

## Switch clauses and throw statements in Flyrail

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) now reads
a `case` or `default` before the statements in each clause. An empty switch is
valid. A switch can have one `default` anywhere in the list, and a nested switch
can have its own. Clauses still share a scope and can fall through. `throw` needs
an expression that starts on the same line, even when a comment separates the two.
See the ECMAScript rules for [switch](https://tc39.es/ecma262/multipage/ecmascript-language-statements-and-declarations.html#sec-switch-statement)
and [throw](https://tc39.es/ecma262/multipage/ecmascript-language-statements-and-declarations.html#sec-throw-statement).

Both discovery and transformation rejected all 117 invalid generated JavaScript
statements and all 483 invalid JSX inputs. The last JSX miss was `switch (1) { <a/> }`.
All 2,096 valid JSX inputs executed with matching results in both print modes.
The [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
now requires every JSX family to reject all its invalid inputs.

Across 10,376 inputs, invalid programs accepted fell from 71 to 64. Three generated
JavaScript cases, three TC39 cases and one JSX case changed. The same 25 valid
inputs were rejected. No previously correct classification changed.

### Coverage and cost

The 34 additional V8 probes check clause order, nested defaults, fallthrough,
missing throw arguments and line breaks in whitespace and comments. A dependency
probe covers the switch expression, case tests, a nested throw and a JSX callback.
All 4,024 regular execution comparisons, 43 dependency probes, 90 scope probes
and 12 Chromium checks passed. All 1,425 valid modules across eight Rails checkouts
transformed without executing them.

Median change in native time relative to `8ff55b2e75` within 21 paired rounds,
with binary order randomised in each round. Negative means faster.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | +2.1% | −3.9% |
| 10 fixture JSX files | 64 | −3.8% | +2.7% |
| 64 Rails JS files | 3 | −2.0% | +0.5% |
| 64 Rails JSX files | 3 | −10.8% | −5.8% |
| 149 control flow, switch scope and throw cases | 16 | +3.4% | +0.9% |

The middle half of paired compact timings included changes in both directions on
every sample. These results do not establish a speedup. All five samples kept
identical dependency lists, output bytes, location maps and binding counts.

**Next experiment:** check the six remaining generated strict mode cases. Reject
`return` outside functions and `delete` on a bare identifier, even inside nested
parentheses. Keep function returns and property deletion valid.

## Return and delete in Flyrail modules

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) rejects
`return` at module level, including inside blocks, loops and `switch` clauses.
A class static block cannot return, even inside a function. An arrow or method
inside the class can return. The trial parses modules, not a CommonJS function
wrapper. See the ECMAScript rules for [return statements](https://tc39.es/ecma262/multipage/ecmascript-language-statements-and-declarations.html#sec-return-statement).

In strict code, `delete ((x))` is invalid because parentheses preserve the
identifier reference. `delete ((x).key)` removes a property and `delete (0, x)`
evaluates a value. Both are valid. The [grouping rules](../../benchmarks/flyrail/trials/javascript/src/flyrail/targets.rs)
also preserve calls through `((require))` without turning a grouped identifier
into a legal arrow parameter. See [the delete operator](https://tc39.es/ecma262/multipage/ecmascript-language-expressions.html#sec-delete-operator).

### Coverage and cost

Discovery and transformation rejected all 21 generated strict mode cases and the
nine TC39 cases that previously passed. Across 10,376 inputs, invalid programs
accepted fell from 64 to 49. Six generated JavaScript cases and nine TC39 cases
changed. The same 25 valid programs were rejected. No correct classification changed.

The [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
compares 86 extra examples with V8. Valid examples check the observed result in
both print modes, including property removal and computed key side effects. All
4,024 regular execution comparisons, 44 dependency probes, 90 scope probes and
12 Chromium checks passed. All 1,425 valid modules from eight Rails checkouts
transformed without executing them.

Median change in native time relative to `49dec91b93` within 21 paired rounds,
with binary order randomised in each round. Negative means faster.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | +4.7% | +1.0% |
| 10 fixture JSX files | 64 | −0.8% | +2.7% |
| 64 Rails JS files | 3 | +0.3% | −3.0% |
| 64 Rails JSX files | 3 | −0.9% | +3.9% |
| 74 restricted production and optional chain cases | 16 | +1.2% | −1.2% |

The middle half of paired compact timings spanned both faster and slower runs
on every sample. All five samples kept identical dependency lists, output bytes,
location maps and binding counts.

**Next experiment:** check duplicate `__proto__` setters in object literals.
Two generated cases and 13 TC39 cases still pass. Distinguish a second setter
from a computed key, a method, a shorthand property or a destructuring pattern.

## Prototype setters in Flyrail object literals

A second `__proto__: value` in the same object literal is a syntax error, even
when one key is quoted or contains an escape. The same pair of keys is legal in
a destructuring pattern. The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/targets.rs)
waits until it knows whether the braces form a pattern or a value. Each nested
object has its own check. Computed keys, methods, accessors and shorthand
properties do not count as setters. See the ECMAScript [object initializer rules](https://tc39.es/ecma262/multipage/ecmascript-language-expressions.html#sec-object-initializer).

The [compact printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs) also
needed a fix. When it shortened a local named `__proto__` to `a`, it expanded the
shorthand `{ __proto__ }` to `{ __proto__: a }`. That sets the prototype instead
of creating an own property. If the object already had a setter, the printed
program was invalid. The printer now emits `{ ["__proto__"]: a }` for that rename.

### Coverage and cost

Both discovery and transformation rejected all 39 invalid generated object cases
and the 13 targeted TC39 cases. Across 10,376 inputs, invalid programs accepted
fell from 49 to 34. Two generated cases and 13 TC39 cases changed. The same 25
valid inputs were rejected. No previously correct classification changed.

The [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
compares 96 extra examples with V8, including eight spellings of the setter key.
The checks distinguish inherited values from own properties and exercise repeated
keys in declarations, assignments, loops and arrow parameters. The new escape
handling covers explicit property names, not escaped variable bindings.

All 4,024 regular execution comparisons, 45 dependency probes, 90 scope probes and
12 Chromium checks passed. All 1,425 valid modules across eight Rails checkouts
transformed without executing them.

Median change in native time relative to `bee7d3ea7b` within 21 paired rounds,
with binary order randomised in each round. Positive means slower.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | −0.3% | +1.1% |
| 10 fixture JSX files | 64 | −1.3% | +1.7% |
| 64 Rails JS files | 3 | +1.7% | +1.7% |
| 64 Rails JSX files | 3 | +1.5% | +2.9% |
| 153 object and destructuring cases | 16 | +1.8% | +1.2% |

Compact median times rose on all five samples, but the middle half of the paired
changes included both faster and slower runs on each. The five timing samples
kept identical dependency lists, output bytes, location maps and binding counts.
The local shorthand example that changed output is outside the timing samples.

**Next experiment:** check `yield` and `await` in arrow parameters, `yield` as a
label or a binary operand, and a line break before the `*` in `yield*`. These
account for four generated cases and 13 TC39 cases.

## Yield and await in Flyrail

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/targets.rs)
waits for `=>` before treating parentheses as arrow parameters. That lets
`async(await x)` call a function named `async`, but rejects `async (a = await x) => a`.
It tracks `yield` and `await` in the enclosing function. A nested function body
can use them without invalidating an outer parameter list. Computed property keys
in a parameter still belong to the outer context. See the ECMAScript rules for
[arrows](https://tc39.es/ecma262/multipage/ecmascript-language-functions-and-classes.html#sec-arrow-function-definitions)
and [async arrows](https://tc39.es/ecma262/multipage/ecmascript-language-functions-and-classes.html#sec-async-arrow-function-definitions).

A generator can use `1 + (yield 2)` but not `1 + yield 2`. A line break between
`yield` and `*` ends the yield expression, even inside a comment. A line break
after `*` is legal. The parser also rejects `yield` as a label in modules. See
[generator syntax](https://tc39.es/ecma262/multipage/ecmascript-language-functions-and-classes.html#sec-generator-function-definitions).

The [compact printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs)
now keeps a space before an escaped property name after `get`, `set`, `async`
or `static`. Without it, `get \u0061()` would become a method named `geta`
instead of a getter for `a`.

### Coverage and cost

Both discovery and transformation rejected the four generated and 13 TC39
programs that previously passed. Across 10,376 inputs, invalid programs accepted
fell from 34 to 17. The same 25 valid inputs were rejected. No previously correct
classification changed.

The [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
checks 98 additional generator and async examples and four escaped property names
against V8. All 4,024 regular execution comparisons, 46 dependency probes, 90 scope
probes and 12 Chromium checks passed. All 1,425 valid modules across eight Rails
checkouts transformed without executing them.

Median change in native time relative to `621897c3c9` within 21 paired rounds,
with binary order randomised in each round. Positive means slower.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | +3.4% | +0.4% |
| 10 fixture JSX files | 64 | +2.0% | +0.1% |
| 64 Rails JS files | 3 | +1.5% | +0.6% |
| 64 Rails JSX files | 3 | +1.0% | +0.8% |
| 86 generator and async cases | 16 | +2.0% | +0.4% |

Discovery took longer in 16 of 21 rounds on the generator and async sample.
The middle half of paired compact timings included both faster and slower runs
on all five samples. Those samples kept identical dependency lists, output bytes,
location maps and binding counts.

**Next experiment:** check declaration conflicts in blocks, switch clauses and
catch bodies, and reject an async function declaration as the unbraced body of
an `if`. These account for all eight remaining invalid generated JavaScript
inputs and five TC39 cases.

## Block, switch and catch declarations in Flyrail

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/modules.rs)
now checks names in each block and in every block a `var` crosses on the way to
its function. Declaration order does not matter. All clauses of a `switch` share
a scope, but separate braces around the clauses allow each to declare the same
name. An unbraced `if` body cannot be an async function declaration. An async
call or arrow expression is still legal. See the ECMAScript rules for
[blocks](https://tc39.es/ecma262/multipage/ecmascript-language-statements-and-declarations.html#sec-block)
and [switch statements](https://tc39.es/ecma262/multipage/ecmascript-language-statements-and-declarations.html#sec-switch-statement).

`catch (e) { var e = 3 }` is valid. The initializer writes to the catch parameter,
not the outer variable. The [printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs)
keeps both names intact. A destructured parameter cannot share a name with a
`var` in the catch body, so the printer can shorten its name independently.
Defaults in the parameter cannot see lexical declarations in the body. See
[try statement early errors](https://tc39.es/ecma262/multipage/ecmascript-language-statements-and-declarations.html#sec-try-statement-static-semantics-early-errors).

### Coverage and cost

Discovery and transformation rejected all 13 targeted inputs. Across 10,376
inputs, invalid programs accepted fell from 17 to four. The same 25 valid inputs
were rejected. No previously correct classification changed. The transformer now
rejects all 1,033 invalid generated JavaScript cases and all 483 invalid JSX cases.
The [differential runner](../../benchmarks/flyrail/trials/javascript/differential.mjs)
requires that result for every generated family. Discovery does not run the
printer's full binding resolution pass.

The 144 additional V8 probes cover both declaration orders, shadowing, nested
functions, catch defaults and async statements. All 4,024 regular execution
comparisons, 48 dependency probes, 90 scope probes and 12 Chromium checks passed.
All 1,425 valid modules from eight Rails checkouts transformed without executing
them.

The shared switch probe uses an explicit export. Without it, Oxc's automatic
source type treated a function named `require` in the switch as visible after
the switch. Flyrail uses module rules with or without an export. A separate
probe checks that it still finds the dependency after the switch in both cases.

Median change in native time relative to `5c9ad7c277` within 21 paired rounds,
with binary order randomised in each round. Positive means slower.

| Input | Passes per round | Discovery | Compact |
| --- | ---: | ---: | ---: |
| 11 fixture JS files | 64 | +1.0% | +0.7% |
| 10 fixture JSX files | 64 | +0.5% | +0.3% |
| 64 Rails JS files | 3 | +1.9% | +3.1% |
| 64 Rails JSX files | 3 | +0.5% | −2.3% |
| 276 unchanged scope cases | 16 | +4.0% | +4.4% |

Compact transformation took longer in 19 of 21 rounds on the scope sample. The
middle half of paired compact changes on both Rails samples included faster and
slower runs. The fixture and Rails samples kept identical output and dependency
lists. Nine of the 285 scope examples printed shorter names for destructured
catch parameters. Compact output across the group fell from 62,785 to 62,699
bytes. All 285 ran against V8. Only the 276 with unchanged output were timed.

**Next experiment:** investigate the four remaining TC39 disagreements before
changing the lexer. Three contain `<!--` and one uses U+2B81E in an identifier.
Compare script and module grammar and the Unicode versions in the two parsers.

## Why Flyrail accepts four modules that V8 rejects

Keep the module grammar and Unicode tables. None of the four disagreements
establishes a Flyrail parser bug. One exposes a risk in compact output.

### Three operators can look like an HTML comment

The [TC39 corpus](https://github.com/tc39/test262-parser-tests/tree/0e808c74fbec780646434cad17bb22dc52461003#sample-consumer)
treats these files as scripts. Its `pass-explicit` files show what remains when
the parser reads `<!--` as a comment to the end of the line. The Flyrail
[trial](../../benchmarks/flyrail/trials/javascript/inputs.mjs) reads modules instead.

| Original input | Equivalent script in the corpus | Module expression |
| --- | --- | --- |
| [`a<!--b`](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/pass/40215319424a8227.js) | [`a;`](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/pass-explicit/40215319424a8227.js) | `a < !(--b)` |
| [`var a = 1<!--foo`](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/pass/47094fe8a994b7de.js) | [`var a = (1);`](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/pass-explicit/47094fe8a994b7de.js) | `var a = 1 < !(--foo)` |
| [`a <!--bar\n+b`](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/pass/8c56cf12f007a392.js) | [`a + b;`](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/pass-explicit/8c56cf12f007a392.js) | `a < (!(--bar) + b)` |

The third input has a real newline. The module readings follow from the
[lexical grammar](https://tc39.es/ecma262/#sec-ecmascript-language-lexical-grammar)
and [operator precedence](https://tc39.es/ecma262/#sec-relational-operators).
[Annex B](https://tc39.es/ecma262/#sec-html-like-comments) and the
[rule for modules](https://tc39.es/ecma262/#sec-forbidden-extensions) forbid the
comment rule in modules. They do not forbid the three tokens `<`, `!` and `--`
in an expression. [TC39 discussed `a<!--b` specifically](https://github.com/tc39/notes/blob/749ff7411c34689dd86df2f8f31fda74018bb312/meetings/2019-10/october-1.md#L811-L814).
A [standalone `<!--` at the start of a module](https://github.com/tc39/test262/blob/3bdf15a6e251c469fea90cc613486b84272785a7/test/language/module-code/comment-single-line-html-open.js)
still fails because `<` cannot start a JavaScript statement.

In the recorded run, Flyrail, Oxc and esbuild accepted all three inputs.
Node 26.15.1's [V8 scanner](https://github.com/nodejs/node/blob/v26.15.1/deps/v8/src/parsing/scanner.cc#L419-L431)
recognises the sequence even inside an expression and
[rejects it in a module](https://github.com/nodejs/node/blob/v26.15.1/deps/v8/src/parsing/scanner.cc#L226-L232).
[JavaScriptCore](https://github.com/WebKit/WebKit/blob/0a5d08ebfbcba13603f1e234a7ca5a41bdbf4a60/Source/JavaScriptCore/parser/Lexer.cpp#L2211-L2220)
only takes the comment branch for a classic script.

The [printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs#L384-L402)
preserves an existing gap between `<` and `!` in compact output. Its
[separator check](../../benchmarks/flyrail/trials/javascript/src/emit.rs#L451-L464)
does not cover a gap between `!` and `--`. By inspection, `a<! --b` risks
becoming `a<!--b` only in production. Input with no gap needs a separator in
both outputs for V8. The [comparison](../../benchmarks/flyrail/trials/javascript/differential.mjs#L137-L166)
skips output checks when V8 rejects the input, so the previous run could not
establish whether both outputs work.

### A Unicode version difference

The [fourth input](https://github.com/tc39/test262-parser-tests/blob/0e808c74fbec780646434cad17bb22dc52461003/fail/c060a3014ad24dfd.js)
starts a variable name with U+2B81E. The relevant `ID_Start` range ends at
U+2B81D in [Unicode 17](https://www.unicode.org/Public/17.0.0/ucd/DerivedCoreProperties.txt)
and U+2B81E in [Unicode 18](https://www.unicode.org/Public/18.0.0/ucd/DerivedCoreProperties.txt).
[ECMAScript](https://tc39.es/ecma262/#sec-names-and-keywords) uses the latest
Unicode properties. The character first appeared in
[18.0](https://www.unicode.org/Public/18.0.0/ucd/DerivedAge.txt).

Flyrail and Oxc accepted the name. The [lockfile](../../benchmarks/flyrail/trials/javascript/Cargo.lock#L1022-L1025)
pins `unicode-id-start` 1.5.0, which uses
[Unicode 18](https://github.com/oxc-project/unicode-id-start/blob/40f21b9f931a59b49a72eff3ec263028ed831d76/README.md#changelog).
[V8 asks ICU for `ID_Start`](https://github.com/nodejs/node/blob/v26.15.1/deps/v8/src/strings/char-predicates.cc#L16-L23).
Node 26.15.1 reported [Unicode 17](https://github.com/nodejs/node/blob/v26.15.1/deps/icu-small/source/common/unicode/uchar.h#L52-L65)
and rejected the name. A [Unicode escape](https://tc39.es/ecma262/#sec-identifier-names)
must satisfy the same identifier rules, so escaping the name would not help.

**Next experiment:** test both printers with generated expressions that vary the
spacing around `<`, `!` and `--`. Compare the result and the decremented value
against an unambiguous expression in V8. Keep strings, regular expressions and
template text unchanged. Report the four V8 disagreements alongside output
compatibility and record the reference engine's Unicode version. Keep the raw
counts so earlier runs remain comparable.

## Operator spacing in readable and compact modules

We reproduced a production failure in the trial. V8 accepted `a<! --b` in
readable output but rejected the compact `a<!--b`. With no space in the source,
V8 rejected both outputs.

The [printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs#L402-L409)
now inserts a space before the `--` token whenever the output ends in `<!`.
It does so before recording the generated byte offset. The rule works even if
the input had no whitespace. It does not search or rewrite literal text.

The [spacing probes](../../benchmarks/flyrail/trials/javascript/differential.mjs#L597-L630)
combine no gap, a space, a comment and a newline at both operator boundaries.
All 16 combinations passed in JavaScript and inside a JSX attribute. For both
outputs V8 observed `[true, 0]`, the same comparison result and final variable
value as the spaced reference. All 64 byte mappings pointed to the original
decrement. Separate controls preserved string, regular expression and template
values, two unary minus operators and a postfix decrement before `>`.

### Reading the differential report

The [report](../../benchmarks/flyrail/trials/javascript/differential.mjs#L159-L176)
keeps the raw reference counts. Its `compatibility` table gives the independent
grammar verdict for the four reviewed modules and the V8 parse result for each
input and output. It does not execute corpus files. `environment.unicode`
records the runtime's Unicode version.

| Reviewed modules | Flyrail accepted | V8 accepted input | V8 accepted readable | V8 accepted compact |
| --- | ---: | ---: | ---: | ---: |
| Three operator expressions | 3 | 0 | 3 | 3 |
| Unicode 18 identifier | 1 | 0 | 0 | 0 |

Node 26.15.1 reported Unicode 17.0. The raw `acceptedInvalid` count remains
four, with no unexplained cases in that count. All 10,376 input classifications
matched the previous run. The 4,024 generated execution comparisons, 48 dependency
probes, 90 scope probes and 12 Chromium checks passed. All 1,425 valid Rails
modules transformed.

**Next experiment:** support escaped identifiers in declarations, property names
and private fields. Three of the nine remaining valid generated JavaScript
rejections involve escaped names. The other six use `using` or `await using`.

## Escaped identifiers and resource declarations

Flyrail now compares the decoded names of identifiers while retaining the
source spelling for printing. A parameter named `r\u0065quire` hides calls to
`require` in its scope. Escaping a reserved word does not make it a legal
variable name. Property names and private fields follow their own rules.

The parser accepts `using` and `await using` declarations and leaves disposal
to the runtime. The [generated examples](../../benchmarks/flyrail/trials/javascript/js-cases.mjs)
check disposal order, async disposal, loop iterations, returns and exceptions.
The [additional probes](../../benchmarks/flyrail/trials/javascript/differential.mjs#L634)
also check `using` as an ordinary variable, line breaks, invalid declarations,
escaped names and dependency shadowing.

Both outputs matched the reference on all 1,941 valid generated JavaScript
and 2,096 valid generated JSX programs. Flyrail rejected all 1,040 invalid
JavaScript and 483 invalid JSX programs. The trial now requires those outcomes
for every generated family. All 1,425 valid Rails modules transformed. The
48 dependency probes, 90 scope probes and 12 Chromium checks passed.

The 10,387 inputs include eleven new identifier cases. All 15 previously
rejected TC39 examples with escaped identifiers now parse. The only input V8
parsed that Flyrail rejected was `func() = 4`. A call result is not a
[valid assignment target](https://tc39.es/ecma262/#sec-assignment-operators-static-semantics-early-errors).
The report now records that disagreement alongside the four in the opposite
direction. No other TC39 acceptance differences remain in this corpus.

Median paired native time increased against `ac87b90978` over 21 rounds with
three passes per round. Positive numbers mean slower.

| Sample | Discovery | Compact |
| --- | ---: | ---: |
| 64 Rails JavaScript files | +7.2% | +5.0% |
| 64 Rails JSX files | +8.5% | +3.9% |

**Next experiment:** isolate the extra cost of checking ordinary identifiers
in files without escapes. Keep the complete generated execution checks and
compare the same Rails files before and after each change.

## Recovering identifier scanning time

The [lexer](../../benchmarks/flyrail/trials/javascript/src/lexer.rs) now starts
scanning an ordinary ASCII name at the second byte. It checks each subsequent
byte against a table and still validates Unicode and escapes separately. It
creates the name index only when comparing an escaped spelling.

Skipping the first byte check alone made little difference. Sampling the old
binary on Rails JavaScript found more samples in `skip_trivia` than in
`identifier_end`. The lexer now skips the whitespace and comment scan when
the next byte already starts an ordinary ASCII token. It consumes runs of
spaces together and handles single character delimiters directly. Slash and
non-ASCII bytes still go through the comment and whitespace checks.

Median change in native time within 21 paired rounds per comparison, with
binary order randomised. Negative means faster. Each Rails sample contained
64 files and ran three times per round. The two synthetic samples each ran
64 times per round. They used the same 24 functions with 28 local declarations
each, spelling the parameter reads as `value` or `\u0076alue`.

| Baseline | Sample | Discovery | Compact |
| --- | --- | ---: | ---: |
| `f75a5750e0` with escaped names | Rails JavaScript | −20.3% | −8.6% |
| `f75a5750e0` | Rails JSX | −22.3% | −9.5% |
| `f75a5750e0` | Plain reads | −16.3% | −7.9% |
| `f75a5750e0` | Escaped reads | −12.3% | −6.6% |
| `ac87b90978` before escaped names | Rails JavaScript | −8.1% | −2.4% |
| `ac87b90978` | Rails JSX | −11.2% | −5.5% |

The last two rows compare binaries directly rather than combining percentages
from different runs. Compact time beat the older binary in 17 of 21 JavaScript
rounds and 16 of 21 JSX rounds. These timings exclude Rails and file I/O.

Against `f75a5750e0`, discovery and differential records matched byte for byte
on all 10,387 inputs. Both outputs and their byte maps matched on all 7,279
accepted inputs. The trial passed all 4,037 generated execution comparisons,
48 dependency probes, 90 scope probes and 12 Chromium checks.

## Indexing bindings by scope

The [resolver](../../benchmarks/flyrail/trials/javascript/src/emit.rs) used to
hash the name and scope together at every step from a read to its declaration.
We first tried indexing by name, with a separate table for each name declared
in multiple scopes. In seven paired rounds that cut planning time by 58% for
deep captures but added 25% for repeated shadowing and 7% for Rails JavaScript.
We discarded it.

The chosen index counts declarations during the existing scan for names that
the printer must preserve. Each scope with up to eight declarations links to
its own slots in a shared array. Wider scopes use one shared hash table to
bound the number of comparisons. We record each declaration's short name as
we assign it. Reads still need a separate pass because declarations may come
later. A `var` also needs that pass because its initializer can write to a
catch parameter rather than the variable it declares.

### Native time

Median change against `5f6323fd68` within 21 paired rounds, with binary and
workload order randomised. Negative means faster. Plan includes parsing and
resolution. Compact also includes printing. Neither measures Rails request time.

| Input | Passes per round | Plan | Compact |
| --- | ---: | ---: | ---: |
| 64 Rails JavaScript modules | 2 | −10.6% | −6.3% |
| 64 Rails JSX modules | 6 | −11.7% | −6.4% |
| 285 generated scope cases | 6 | −12.0% | −10.1% |
| 10 JSX fixtures | 48 | −11.1% | −8.5% |
| Reads through 40 nested blocks | 18 | −47.0% | −44.7% |
| 450 locals in one function | 16 | −9.5% | −6.8% |
| 220 sibling functions reusing the same names | 8 | −27.3% | −21.9% |

Both Rails samples took less time in 20 of 21 rounds in each mode. Discovery
does not run the resolver.

### Correctness

All 10,387 discovery and differential records matched the old binary byte for
byte. Both outputs, byte maps and binding and reference counts matched for all
7,279 accepted inputs and the three synthetic workloads. The
[declaration probes](../../benchmarks/flyrail/trials/javascript/differential.mjs#L588-L601)
now cover 7, 8, 9 and 260 declarations, including forward reads, shadowing,
a parameter shared with a `var` and an escaped duplicate. All 4,037 generated
execution comparisons, 48 dependency probes, 90 scope probes and 12 Chromium
checks passed.

## Flyrail, Oxc and esbuild after indexing bindings

Flyrail at `c8fc825b08` took the least time to compact the Rails modules. Oxc
found dependencies fastest and won all three stages on Three.js. Flyrail's
compact output was larger. Only esbuild ran the full builds from the
[esbuild FAQ](https://esbuild.github.io/faq/#benchmark-details).

### Full builds from the esbuild FAQ

We used the [Three.js](https://github.com/evanw/esbuild/blob/v0.28.2/Makefile#L959-L974)
and [Rome](https://github.com/evanw/esbuild/blob/v0.28.2/Makefile#L1013-L1070)
recipes with the published esbuild 0.28.2 native CLI on an Apple M5 Pro running
macOS 27.3. Each run started a new process and wrote one minified bundle and
a linked source map to disk. We did not clear the OS file cache. The FAQ
reports the fastest of three runs. Both source line counts matched the FAQ.

| Input | Lines | Wall time in run order (ms) | Best (ms) | Bundle bytes | Map bytes |
| --- | ---: | --- | ---: | ---: | ---: |
| Three.js r108, ten copies | 547,441 | 238.93, 155.99, 152.60 | 152.60 | 6,083,840 | 20,652,956 |
| Rome `d95a3a7`, TypeScript | 131,836 | 76.55, 54.34, 56.06 | 54.34 | 1,018,752 | 4,325,238 |

Both used `--bundle --minify --sourcemap --timing`. Three.js used
`--global-name=THREE` and Rome used `--platform=node`. Each bundle had the
same digest across its three builds. All ten exports had distinct `Vector3`
constructors, reported revision 108 and returned length 5 for `(3, 4, 0)`.
With `ROME_CACHE=0`, the Rome bundle built Rome itself and wrote an entry
and source map.

The original Flyrail and Oxc trials emitted individual modules. The
[Flyrail linker trial](#linking-static-es-modules) below now builds the
Three.js bundle and its source map. Flyrail still lacks a TypeScript parser
for Rome.

### Same modules, same stages

The [Rails corpus](../../benchmarks/flyrail/trials/javascript/inputs.mjs)
covered eight checkouts. We used all 689 JavaScript files accepted as modules
by Node 26.15.1 and all 736 JSX files. One JavaScript file failed module
parsing. We did not execute application code from the checkouts.

We used esbuild's metafile to select all 3,691 reachable JavaScript files from
the Three.js build, including the entry and all ten copies. The three engines
agreed on the kind, path and multiplicity of all 11,340 literal dependencies,
as well as the 1,328 in Rails JS and 4,154 in Rails JSX. We did not time
rejections or extrapolate the ten copies from a smaller run.

Median native milliseconds per batch follow. Each stage starts from source.
Discovery collects literal dependencies without resolving files. Readable and
compact both emit standalone ES modules with the automatic React runtime.
Compact requests whitespace and identifier minification. The engines differ
in which names and comments they retain.

| Input | Stage | Flyrail | Oxc | esbuild |
| --- | --- | ---: | ---: | ---: |
| Rails JS, 2,555,392 bytes | Discovery | 6.72 | 5.99 | 33.47 |
| | Readable | 14.57 | 14.48 | 124.78 |
| | Compact | 14.58 | 15.33 | 132.95 |
| Rails JSX, 1,150,864 bytes | Discovery | 3.27 | 2.67 | 19.19 |
| | Readable | 7.23 | 8.40 | 126.12 |
| | Compact | 7.16 | 11.23 | 131.52 |
| Three.js, 12,017,584 bytes | Discovery | 32.70 | 25.54 | 149.23 |
| | Readable | 74.11 | 66.77 | 554.77 |
| | Compact | 75.64 | 70.03 | 600.17 |

We rotated engine order and shuffled stage order over nine rounds per Rails
batch and three rounds for Three.js. Each process ran three warmup passes and
one timed pass. Every timed result matched the expected edge or output byte
count. Times exclude process startup, JSON, file I/O, compression and Rails.

The [Rust harness](../../benchmarks/flyrail/trials/javascript/src/lib.rs)
used Rust 1.100.1 and [Oxc 0.165.1](../../benchmarks/flyrail/trials/javascript/src/oxc_emit.rs).
The Go 1.27.5 adapter used Proscenium's esbuild fork `v0.28.2-9b682755`.
It calls the [parser](../../benchmarks/flyrail/trials/javascript/esbuild/main.go)
directly for discovery but calls the public
[Transform API](../../benchmarks/flyrail/trials/javascript/esbuild/emit.go)
once per file for emission. All adapters process files sequentially. That
distinction matters: esbuild took 600 ms for separate compact transforms on
Three.js, but just 153 ms for its fastest parallel build including the map.
The per-file ratios do not predict production build speed.

### Compact output size

We compressed each module separately at Brotli quality 9, then summed the bytes.
These are corpus totals, not a page download or a compressed bundle.

| Input | Engine | Raw bytes | Brotli bytes |
| --- | --- | ---: | ---: |
| Rails JS and JSX | Flyrail | 2,337,712 | 856,670 |
| | Oxc | 2,031,295 | 776,722 |
| | esbuild | 2,043,782 | 793,949 |
| Three.js | Flyrail | 8,190,133 | 2,429,421 |
| | Oxc | 6,834,312 | 2,243,462 |
| | esbuild | 6,896,801 | 2,286,869 |

V8 parsed readable and compact output from each engine for every Rails module,
the Three.js entry and one copy of the 369 reachable library files. We checked
the other nine copies had identical sources. The standard 21-sample
[fixture runs](../../benchmarks/flyrail/trials/javascript/run.mjs) also passed
48 dependency probes, 90 scope probes and 12 Chromium checks.

**Next experiment:** account for the 79,948 extra Brotli bytes over Oxc on
Rails modules. Measure the effects of retained line breaks and local name
reuse separately, with the same execution and scope checks.

## Smaller standalone modules

Flyrail removed **52,257 of the 79,948 extra Brotli bytes** on the same 689 JS
and 736 JSX files. The remaining gap is 3.6% against Oxc and 1.3% against
esbuild. As above, each file was compressed separately at Brotli quality 9.

| Cumulative change | Raw bytes | Brotli bytes | Brotli bytes saved in this step |
| --- | ---: | ---: | ---: |
| Previous printer | 2,337,712 | 856,670 | |
| Keep only required statement boundaries | 2,292,237 | 839,704 | 16,966 |
| Reuse short names in sibling scopes | 2,264,098 | 824,847 | 14,857 |
| Shorten private module bindings and import aliases | 2,177,971 | 806,933 | 17,914 |
| Reserve letters only for names eligible to change | 2,171,864 | 804,413 | 2,520 |

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs) marks
where a line break actually ended a statement or class field. The compact
printer writes a semicolon there. It leaves line breaks inside strings and
templates alone.

The [resolver](../../benchmarks/flyrail/trials/javascript/src/emit.rs) reserves
letters for enclosing scopes before naming a closure's locals. This includes
later declarations and hoisted variables. Sibling scopes can start at the
same letter. Reserving a letter for every declaration, even one that had to
keep its name, cost 2,719 Brotli bytes on one copy of Three.js alone.

The [module parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/modules.rs)
protects public names, including later exports of earlier variables. A default
import, namespace import or explicit alias can change without changing the
imported name. Named imports without an alias keep their spelling. We also
preserve inferred names on logical assignments and leave names alone in
modules that reference `eval`.

### Compact transforms

These are median native milliseconds over nine rounds rotating engine order.
Three.js here means **one copy** of the 369 reachable library files, without
the synthetic entry. No timing includes bundling or compression.

| Input | Flyrail | Oxc | esbuild | Flyrail Brotli | Oxc Brotli | esbuild Brotli |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rails JS | 14.67 | 15.41 | 133.95 | 456,620 | 439,561 | 449,962 |
| Rails JSX | 7.23 | 11.27 | 140.03 | 347,793 | 337,161 | 343,987 |
| Three.js | 7.61 | 7.06 | 76.89 | 228,676 | 224,335 | 228,675 |

We also alternated the previous and new release binaries for ten rounds,
timing two passes per batch. Compact medians changed by less than 1% in all
three batches. Readable medians rose by 1.4% to 2.1%. Both modes still pay
for resolving short names. Readable output and discovery results were
identical to the previous binary on all 1,794 files.

The [differential trial](../../benchmarks/flyrail/trials/javascript/differential.mjs)
kept the same classifications on 10,387 inputs. All 4,037 generated execution
comparisons passed. The linked module check now covers a repeated exported
`var`, a destructured export and an export list before its declaration.
The [fixture trials](../../benchmarks/flyrail/trials/javascript/run.mjs)
passed 48 dependency probes, 96 scope probes and 12 Chromium checks.

## Syntax and letter frequency in compact output

On the same 1,425 Rails modules, Flyrail saved another **5,138 Brotli bytes**.
The gap to esbuild fell from 1.3% to 0.7% and the gap to Oxc from 3.6% to
2.9%. On the 369 Three.js files Flyrail now uses 1,516 fewer compressed bytes
than esbuild. These are still separate modules at Brotli quality 9, not bundles.

### Which changes paid off?

Each row starts from the previous row. The last three compare two ways to
choose short names, then remove the numeric rewrite. Only the last row is the
current printer.

| Experiment | Rails raw bytes | Rails Brotli bytes | Three.js Brotli bytes |
| --- | ---: | ---: | ---: |
| Previous printer (`a5421e03be`) | 2,171,864 | 804,413 | 228,676 |
| Remove redundant parentheses | 2,170,103 | 802,719 | 228,672 |
| Omit final statement terminators | 2,170,088 | 802,708 | 227,640 |
| Shorten booleans and numbers | 2,160,954 | 802,105 | 227,326 |
| Rank slots and letters in each file | 2,160,954 | 798,759 | 226,761 |
| Replace those rankings with a fixed alphabet | 2,160,954 | 799,244 | 227,108 |
| Keep boolean rewrites but leave numbers alone | 2,161,222 | 799,275 | 227,159 |

Removing parentheses saved 1,496 Brotli bytes on Rails JSX alone. Removing
semicolons saved only 11 across Rails, but 1,032 on Three.js. The
[parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/targets.rs)
distinguishes a single arrow parameter from a call or a pattern. It also
recognises complete grouped return and throw expressions and standalone JSX
elements. A following operator or property access can make grouping necessary.
The [statement parser](../../benchmarks/flyrail/trials/javascript/src/flyrail.rs)
can omit a terminator before a closing brace or the end of the module. It never
drops the semicolon that forms an empty loop body.

In ten rotating rounds, ranking slots by use count and letters by source
frequency in every file added 12% to the JS median and 15% to the JSX median
over the literal rewrite alone. Instead, we counted ASCII letters once in the
sources of the 11 public JS and 10 JSX fixtures. The
[printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs) assigns common
letters first, giving them to the slots most scopes reuse. This saved 2,861 of
the 3,346 Brotli bytes from per-file ranking. In nine rotating rounds the
fixed order changed both Rails medians by less than 1% versus alphabetical order.

We kept `!0` and `!1` where a unary expression has the same meaning, including
implicit true values on JSX attributes. Dropping numeric separators and leading
zeroes and writing decimal thousands with exponents saved only 31 more Brotli
bytes on Rails. That did not justify a separate number printer.

### Cost of the retained changes

Median native milliseconds per batch on the M5 Pro. Twelve rounds alternated
the previous and final release binaries with two timed passes per sample.

| Input | Compact before | Compact after | Readable before | Readable after |
| --- | ---: | ---: | ---: | ---: |
| Rails JS | 14.863 | 15.264 | 15.251 | 15.116 |
| Rails JSX | 7.441 | 7.470 | 7.481 | 7.571 |
| Three.js | 7.704 | 7.855 | 7.982 | 7.890 |

Discovery and readable output matched the previous binary on all 1,794 modules.
Both printers produced increasing, in-range generated offsets and in-range
source offsets across 1,586,846 map entries. The
[differential trial](../../benchmarks/flyrail/trials/javascript/differential.mjs)
kept the same classifications on 10,387 inputs. All 4,037 generated execution
comparisons, 48 dependency probes, 96 scope probes and 12 Chromium checks passed.

## Parallel module compilation

On the M5 Pro, a warm pool of 18 threads transformed the 736 Rails JSX files
in 1.013 ms, down from 7.231 ms with one thread. The same pool took slightly
longer than one thread for the 21 small public fixtures. Four workers did
best there. One file always runs on the calling thread.

The [native trial](../../benchmarks/flyrail/trials/javascript/src/lib.rs)
splits each batch into contiguous groups of files. Rayon lets idle workers
take pending groups. Each job owns its parser scratch space. The caller
collects results in input order, so a later file that fails quickly cannot
hide an earlier error. No extra process or server is involved. This is a
compiler experiment, not a change to the Rails engine.

### Warm compact time

Median milliseconds per batch. Speedup compares one thread with 18. The
Three.js rows cover one library copy and all ten copies plus the synthetic
entry from the FAQ. These are **independent transforms**, not linking,
tree shaking, bundling or source map generation.

| Batch | Files | 1 | 2 | 4 | 8 | 18 | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Public fixtures | 21 | 0.086 | 0.062 | 0.044 | 0.052 | 0.087 | 0.98× |
| Rails JS | 689 | 14.371 | 7.463 | 4.480 | 3.070 | 2.612 | 5.50× |
| Rails JSX | 736 | 7.231 | 4.014 | 2.146 | 1.495 | 1.013 | 7.14× |
| Three.js, one copy | 369 | 7.710 | 4.101 | 2.433 | 1.531 | 1.145 | 6.73× |
| Three.js, ten copies | 3,691 | 76.981 | 40.414 | 22.086 | 12.889 | 7.650 | 10.06× |

The first pass includes pool creation. At 18 workers it took 3.138 ms for
Rails JS, 1.665 ms for Rails JSX and 8.234 ms for the ten Three.js copies.
For the small fixture batch, the first pass took 0.164 ms with one thread,
0.133 ms with four and 0.375 ms with 18. A pool sized for the largest graph
is a poor fit for a handful of files. These measurements do not establish
the right pool size for concurrent Rails requests.

### Reproduce and verify

Run `bundle exec ruby bench.rb flyrail --parallel --samples 10` for the public
fixtures and generated programs. Add `--json tmp/parallel.json` to save the
samples to a new file. `FLYRAIL_APPS` opts in local checkouts as in the
differential trial. The [driver](../../benchmarks/flyrail/trials/javascript/parallel.mjs)
compares outputs before timing accepted inputs and reports rejection counts.
One Rails JS file was rejected. The Three.js runs used the same native driver
with the FAQ sources described above.

We rotated worker counts over ten rounds. Each sample used a fresh process.
The timer excludes process launch, JSON and disk I/O. The pool stays alive
for three warmups, including the first pass, then two timed passes per sample
or 32 for the small fixtures. The ordinary trials still use one thread.

All 10,387 dependency and differential results matched at 1, 2, 8 and 18
workers, including rejections. Both printers and their byte maps matched
between 1 and 18 workers on the public fixtures, Rails modules and one
Three.js copy. All 3,691 compact Three.js outputs matched the previous binary.
The differential trial passed 4,037 generated executions, and the fixture
trials passed 48 dependency probes, 96 scope probes and 12 Chromium checks.
New cases cover a group beginning a statement after a line break following
`return`. Removing its parentheses can turn a function or class expression
into an invalid anonymous declaration.

## Linking static ES modules

Flyrail built the ten copies of Three.js in 35% less time than esbuild.
The resulting JavaScript took 48% longer to start in Node. The next
experiment should reduce the work the bundle does at startup before we
try to speed up the compiler further.

| Three.js r108, 3,691 modules | Flyrail | esbuild 0.28.2 |
| --- | ---: | ---: |
| Build from disk to disk (ms) | 112.93 | 174.92 |
| JavaScript (bytes) | 7,662,107 | 6,084,998 |
| JavaScript with gzip level 9 (bytes) | 1,632,147 | 1,536,877 |
| External map with sources (bytes) | 23,683,878 | 20,629,279 |
| V8 script compilation (ms) | 50.03 | 68.06 |
| V8 script evaluation (ms) | 76.69 | 17.91 |
| Total startup in V8 (ms) | 127.33 | 85.80 |

We used the [Three.js input from the esbuild FAQ](#full-builds-from-the-esbuild-faq)
on the M5 Pro. Each build started a fresh native process with only the entry
path and output options. Both tools read the graph from disk and wrote one
compact script and an external source map. We left the filesystem cache warm.
After one untimed build per tool, we alternated which tool ran first over ten
rounds. The table gives the median for each measurement.

The comparison differs from the published FAQ. We turned off tree shaking
in esbuild because Flyrail doesn't remove unused exports yet. Each tool used
its own minifier. Neither bundle included a source map URL. From the input
directory, with the native binaries on `PATH`, the commands were:

```sh
flyrail-js bundle entry.js flyrail.js
esbuild entry.js --bundle --target=esnext --minify --tree-shaking=false \
  --global-name=FlyrailBundle --sourcemap=external --format=iife --outfile=esbuild.js --log-level=error
```

We measured startup separately in ten fresh Node 26.15.1 processes per
bundle. We timed `new vm.Script(code)` and `script.runInContext(context)`
after reading the file and creating the context. Total startup is the
median of the combined times. The measurements exclude network and disk
time and don't predict page load time in a browser.

Both bundles exposed the same 435 export names per copy. Each copy reported
revision 108 and had a distinct `Vector3` constructor. All ten returned
length 5 for `(3, 4, 0)` and determinant 1 for a new `Matrix4`.

### What runs at startup

The first [linker](../../benchmarks/flyrail/trials/javascript/src/linker.rs)
wrapped each module in a generator. The first pass created all module
namespaces and installed getters for exports. The second resumed the
generators in dependency order. A function can be called through a cycle
before its module body runs. Reading a `let` binding before initialization
still throws. An imported value changes when its owner updates it.

The first bundle paid for a generator and a namespace even when no other
module could observe them. The [scope hoisting trial](#scope-hoisting)
below measures how much of that work we can remove.

### Scope and checks

Run `bundle exec ruby bench.rb flyrail --link --samples 21`. The
[driver](../../benchmarks/flyrail/trials/javascript/link.mjs) builds the
native binary in `tmp/flyrail-js/release`. It compares the output with
Node's native ES modules. All 21 cases matched, including the JSX case
with a supplied runtime and a manually lowered reference. Flyrail rejected
10 invalid graphs and six unsupported cases. Two literals and two stack
frames mapped back to their original positions.

The generated graph of 128 modules also ran in both bundles and as native
modules. Flyrail produced identical code and maps from disk and from memory.
The driver's in-memory Flyrail timer excludes input and process startup.
Its esbuild timer includes file reads and calls to the npm service. Use
the separate native CLI comparison above for relative build speed.

The trial accepts synchronous static imports with exact paths. It doesn't
resolve npm packages, split chunks or handle dynamic imports, `import.meta`
or top-level `await`. Its namespace getters differ from native module
property descriptors. The trial doesn't change how Rails serves assets.

The differential checks kept the same results on 10,387 inputs, including
4,037 execution comparisons. The 48 dependency probes, 96 scope probes and
12 Chromium checks passed.

## Scope hoisting

Sharing one scope cut startup time in Node by 28% on the ten copies of
Three.js. The JavaScript was 12.5% smaller before compression and 3.1%
smaller after gzip. Building the bundle took 3.8 ms longer.

| Three.js r108, 3,691 modules | First linker | Shared scope | esbuild 0.28.2 |
| --- | ---: | ---: | ---: |
| Build from disk to disk (ms) | 96.62 | 100.41 | 147.38 |
| JavaScript (bytes) | 7,662,107 | 6,702,442 | 6,084,998 |
| JavaScript with gzip level 9 (bytes) | 1,632,147 | 1,582,065 | 1,536,877 |
| External map with sources (bytes) | 23,683,878 | 23,659,194 | 20,629,279 |
| V8 script compilation (ms) | 44.52 | 57.33 | 55.64 |
| V8 script evaluation (ms) | 60.78 | 18.61 | 14.75 |
| Total startup in V8 (ms) | 105.25 | 75.69 | 70.22 |

We ran the [same native commands and Node startup measurements](#linking-static-es-modules)
again with the first linker from `abcbb59d80`, the new linker and esbuild.
We ran each of the six possible orders twice and took the median of 12
measurements per tool. Compare times within this table. The first linker
and esbuild both ran faster here than in the earlier experiment.

The [scope emitter](../../benchmarks/flyrail/trials/javascript/src/linker/scope.rs)
resolves each named import to its original declaration, including through
reexports. Each module records where its top level names occur while it
prints. The linker substitutes the final names and adjusts the source map
positions. A shared strict function gives cycles the usual JavaScript rules
for function declarations and reads before initialization.

The Three.js bundle needed 41 namespace objects and no module wrappers.
The first linker created 3,691 of each. The new linker still isolates a
module when, for example, a `using` declaration must release a resource
before the next module runs. Named classes keep their own inner binding
even if another statement reassigns the outer variable.

Run `bundle exec ruby bench.rb flyrail --link --samples 21` for the
[execution comparisons](../../benchmarks/flyrail/trials/javascript/link.mjs).
All 27 graphs matched native modules. The 16 rejections and four source
map checks passed. The generated graph of 128 modules needed no wrappers.
All three Three.js bundles exposed the same 435 exports per copy and
passed the constructor and math checks. The new linker produced identical
JavaScript and maps from memory and disk for all 3,691 modules.

Flyrail still produced 2.9% more compressed JavaScript than esbuild and
took 7.8% longer to start in Node. Both tools kept unused exports in
this comparison.

## Tree shaking

Removing unused declarations halved the compressed JavaScript in two
[React examples](../../benchmarks/flyrail/trials/javascript/react-shake.mjs).
The inbox and shop share a component library, including a set of icons.
The inbox uses no icons and the shop uses two. Each example has 23 modules.
React 18.3.1 and its JSX runtime run outside the measured bundles.

The [Three.js trial](../../benchmarks/flyrail/trials/javascript/three-shake.mjs)
used the same 3,691 modules for both entries. The full entry exported all
435 names per copy. The smaller entry selected only `Matrix4`, `Object3D`,
`REVISION` and `Vector3` from each copy.

### JavaScript size

The first two size columns compare the same entry before and after tree
shaking. The last column uses esbuild 0.28.2 with tree shaking enabled.
All sizes are bytes, compressed with gzip level 9.

| Entry | Previous Flyrail | Flyrail | esbuild | Declarations removed by Flyrail |
| --- | ---: | ---: | ---: | ---: |
| React inbox | 5,069 | 2,230 | 1,577 | 106 |
| React shop | 5,212 | 2,611 | 1,953 | 102 |
| Three.js, full | 1,591,872 | 1,591,988 | 1,544,924 | 10 |
| Three.js, four names | 1,571,898 | 1,560,529 | 1,501,171 | 590 |

The smaller Three.js entry saved only 0.7% against the previous linker.
Both tools kept most of the library. Three.js r108 modifies prototypes
and installs polyfills when its modules run. Selecting four names doesn't
allow a compiler to skip those effects. On the full entry, Flyrail removed
1,085 bytes of JavaScript but gzip produced 116 more bytes.

### Build time

Median milliseconds from process launch to exit on an Apple M5 Pro.
Each native CLI read the files and wrote a compact script and an external
source map with sources. We warmed each tool once and ran each of the
six possible orders twice per entry. The times include process startup,
which accounts for part of a small build.

| Entry | Previous Flyrail | Flyrail | esbuild |
| --- | ---: | ---: | ---: |
| React inbox | 4.64 | 4.47 | 9.48 |
| React shop | 4.70 | 5.00 | 9.90 |
| Three.js, full | 150.37 | 150.94 | 240.15 |
| Three.js, four names | 155.07 | 155.86 | 239.29 |

### What stays in the bundle

The [linker](../../benchmarks/flyrail/trials/javascript/src/linker/scope/shake.rs)
checks all imports first, even when no code reads them. It follows references
from entry exports and statements that may have effects. Reexports point to
the original binding. A reachable namespace keeps every unambiguous export.
A group of functions that only call each other can disappear as a group.

The parser marks declarations it can remove without running user code.
It keeps calls, property reads, destructuring and classes with computed keys
or static initialization. It keeps isolated modules intact and does not yet
trust `@__PURE__` comments. The React bundles were still 41% and 34% larger
than esbuild after gzip. The fixtures include annotated calls to `memo`,
`forwardRef` and `createContext` whose results neither app uses.

### Reproduce and verify

Run `bundle exec ruby bench.rb flyrail --link --samples 9` to compare native
modules and linked output. Run the [size and timing comparison](../../benchmarks/flyrail/trials/javascript/shake.mjs)
with `bundle exec ruby bench.rb flyrail --shake --samples 12`. It runs the
React examples by default. Set `FLYRAIL_THREE` to the `src` directory from
`three@0.108.0` to include the large graphs. Set `FLYRAIL_BEFORE` to a saved
`flyrail-js` release binary from `26252c5ad9` for the previous linker.
Use `--json` with a new path to keep the individual times and byte counts.

The React checks compared server rendered markup before and after state
changes, module registration order and listener output. The Three.js checks
covered separate copies, math, polyfills and changes to prototypes. The full
entry also exercised geometry, raycasting and shaders. File and memory builds
produced identical JavaScript and source maps for all four entries.

All 31 execution comparisons, 16 rejections and four source positions passed.
The differential counts matched the prior trial on 10,387 inputs, including
4,037 executions. The 48 dependency probes, 96 scope probes and 12 Chromium
checks passed.

## Minification after tree shaking

The [React trials](../../benchmarks/flyrail/trials/javascript/react-shake.mjs)
now measure three optimizations separately. The inbox and shop inputs are
unchanged. A new pricing component calculates monthly and annual prices.
It includes an unused renewal helper and a debug expression to exercise
the local and constant passes. React and its JSX runtime remain external.

### Which changes reduced JavaScript size?

Each row shows bytes after gzip level 9. Each individual pass starts from
the same baseline with module tree shaking enabled. The combined result can
differ from the sum of the savings. For example, folding the debug expression
in the pricing component lets Flyrail remove the unused local that holds it.

| Build | Inbox | Shop | Pricing |
| --- | ---: | ---: | ---: |
| Previous Flyrail (`6d99f35c78`) | 2,230 | 2,611 | 630 |
| Pure annotations only | 1,977 | 2,408 | 552 |
| Local declarations only | 2,230 | 2,611 | 578 |
| Constant folding and shorter expressions only | 2,212 | 2,600 | 603 |
| All three | 1,960 | 2,396 | 459 |
| esbuild 0.28.2 | 1,577 | 1,953 | 519 |

Pure annotations accounted for most of the savings in the inbox and shop.
The combined builds were still 24.3% and 22.7% larger than esbuild.
Flyrail produced 11.6% fewer bytes for the pricing component. The smaller
example deliberately exercises these passes, so it says little about a
typical application. The full and selective Three.js bundles saved just
14 and 15 compressed bytes respectively.

### What Flyrail can remove

The [passes](../../benchmarks/flyrail/trials/javascript/src/emit/optimize.rs)
run only when linking a bundle.

* Flyrail trusts a `/* @__PURE__ */` or `/* #__PURE__ */` comment on a
  direct call or constructor with a simple name. The author promises that
  skipping the call is safe. Flyrail keeps the call if an argument might
  have effects, including a spread. It also keeps property lookups and
  subsequent calls on the result.
* Flyrail follows references from live code into nested functions. It can
  remove unused function declarations and simple `let` and `const`
  declarations with safe initializers. It leaves `var`, destructuring,
  loop headers and resource declarations alone.
* Flyrail folds exact arithmetic on unsigned 32 bit decimal integers.
  It preserves fractions, overflow and negative results as expressions.
  It removes unreachable operands after `false &&` and `true ||`. It also
  shortens the expression that preserves an anonymous function's name.

### Native build times

Median milliseconds across 14 builds per tool on an Apple M5 Pro. The
[runner](../../benchmarks/flyrail/trials/javascript/shake.mjs) rotates the
order after warming each tool once. Times include startup, reading files
and writing JavaScript and an external source map.

| Entry | Previous Flyrail | All three | esbuild |
| --- | ---: | ---: | ---: |
| Inbox | 4.45 | 4.35 | 9.56 |
| Shop | 4.37 | 4.47 | 9.63 |
| Pricing | 3.16 | 3.34 | 7.85 |
| Three.js, full | 135.60 | 131.72 | 211.93 |
| Three.js, four names | 132.62 | 129.33 | 214.44 |

Run `bundle exec ruby bench.rb flyrail --shake --samples 14`. The React
runs include each pass alone and a control with all three off. To compare
with the previous binary, set `FLYRAIL_BEFORE` to a release build from
`6d99f35c78`. The control matched that binary's JavaScript and map sizes
on all three React inputs. Use the same `FLYRAIL_THREE` directory as above
to include the library runs.

All variants passed the runtime checks. The [linker checks](../../benchmarks/flyrail/trials/javascript/link.mjs)
matched 39 executions against native modules, rejected 16 graphs and
verified four source positions. They include grouped JSX followed by
another declaration, whether the second declaration survives or not.
The differential counts matched the previous run on 10,387 inputs.
All 48 dependency probes, 96 scope probes and 12 Chromium checks passed.

## Where the React bundle bytes went

Preserving function names was the largest cost in the previous build
(`5e522134c4`). Flyrail shortened function declarations and called
`Object.defineProperty` to restore their observable names before running
any module. esbuild drops those names by default.

### Previous Flyrail minus default esbuild

The [analysis](../../benchmarks/flyrail/trials/javascript/bytes.mjs)
counts every byte of the minified JavaScript once. Negative entries mean
Flyrail emitted fewer bytes. The table excludes maps and the React runtime.

| Category | Inbox | Shop | Pricing |
| --- | ---: | ---: | ---: |
| Module and namespace code | -157 | -151 | -162 |
| Name restoration calls, helper and inference wrappers | 513 | 581 | 103 |
| Bound identifiers | 115 | 149 | 8 |
| Declarations present in only one bundle | 294 | 294 | -77 |
| Remaining expression and statement text | 230 | 267 | 31 |
| Total bytes | 995 | 1,140 | -97 |

The analyzer parses both outputs with SWC. It matches variable, function
and class declarations by the source file, line and column of the binding.
A declaration present on only one side counts as a unit, including its
identifiers. In a shared declaration list only the unmatched declarator
counts. The remaining text includes operators, property keys, global names,
literal spellings, punctuation and whitespace.

Gzip shares a dictionary across categories, so there is no unique compressed
size per category. For each bundle we compressed all 32 subsets of the five
categories, keeping bytes in order. We averaged the cost of adding each
category across all 120 orders. The estimates sum to the measured difference
because the two empty gzip streams have the same size. The analyzer checks
both sums before rounding.

| Estimated contribution to gzip gap | Inbox | Shop | Pricing |
| --- | ---: | ---: | ---: |
| Module and namespace code | -91.50 | -91.65 | -83.97 |
| Name preservation | 235.00 | 263.85 | 62.70 |
| Bound identifiers | 51.00 | 76.18 | 4.78 |
| Unmatched declarations | 158.17 | 153.93 | -55.97 |
| Remaining text | 30.33 | 40.68 | 12.45 |
| Measured difference | 383 | 443 | -60 |

### Keep a function's own name when safe

The [linker](../../benchmarks/flyrail/trials/javascript/src/linker/scope/names.rs)
now keeps original function names when they cannot capture free reads or
conflict with another binding. It counts uses through imports, aliases and
namespace getters. If keeping the group would cost more raw bytes than
the restoration calls, it keeps only individually profitable names.
It omits the helper when no function needs it. Longer identifiers account
for some of the bytes saved on calls, so the estimates above are not the
savings we can expect from removing the helper.

| Gzip bytes | Previous Flyrail | Flyrail | esbuild | esbuild `--keep-names` |
| --- | ---: | ---: | ---: | ---: |
| Inbox | 1,960 | 1,853 | 1,577 | 1,786 |
| Shop | 2,396 | 2,289 | 1,953 | 2,194 |
| Pricing | 459 | 425 | 519 | 572 |

The inbox and shop each saved 107 bytes. The largest remaining estimated
gzip cost in both is `Toast` in the fixture's `lib/ui/overlays.jsx`.
It is the only unmatched declaration in either app. The class extends
`Component`, a value supplied by the host. Evaluating a superclass can
throw or read a `prototype` property with side effects. Flyrail does not
assume that an imported value is a safe superclass.

### Build time and verification

Median milliseconds across 14 native builds per tool on the Apple M5 Pro.
The timings include process startup and file I/O. The analysis and the
extra esbuild run with `--keep-names` are outside the timers.

| Entry | Previous Flyrail | Flyrail | Default esbuild |
| --- | ---: | ---: | ---: |
| Inbox | 3.85 | 4.06 | 9.14 |
| Shop | 3.84 | 4.15 | 9.29 |
| Pricing | 2.77 | 2.86 | 7.21 |
| Three.js, full | 152.18 | 156.90 | 187.75 |
| Three.js, four names | 140.61 | 145.27 | 187.47 |

The new pass cost about 3% on the large library runs. It removed 1,102
and 1,042 raw bytes respectively, but gzip grew by 165 and 133 bytes.

Run `bundle exec ruby bench.rb flyrail --shake --samples 14 --json tmp/names.json`
with `FLYRAIL_BEFORE` set to the release binary from `5e522134c4`. Set
`FLYRAIL_THREE` as above for the large graphs. The JSON includes the full
breakdown for each React build, including unmatched source positions.

All workloads passed their runtime checks. The linker matched 43 native
executions, rejected 16 graphs and verified four source positions. Cases
include name collisions, escaped globals, reexports and local declarations
whose removal could turn an ordinary string into a strict mode directive.
The differential counts were unchanged on 10,387 inputs. All 48 dependency
probes, 96 scope probes and 12 Chromium checks passed.

## Superclass effects across modules

Flyrail now drops unused methods and instance fields from `Toast` while
keeping the superclass check. The remaining declaration takes 33 bytes
instead of 295. Each of the two larger React bundles saved 114 bytes
after gzip. React and its JSX runtime remain outside the bundles.

### What can disappear

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/members.rs)
records named module classes whose bodies can be skipped. The
[linker](../../benchmarks/flyrail/trials/javascript/src/linker/scope/shake.rs)
follows imports and reexports to the defining binding. It checks classes in
module evaluation order and in statement order within each module.

* For an unused class with an eligible body, Flyrail removes the entire
  declaration if its base is an earlier eligible class with no writes.
  The class constructor has a fixed `prototype` data property. A cycle
  alone does not prove that the base has initialized.
* For an unknown base named by an identifier, Flyrail keeps the declaration
  with an empty body. The engine still reads the binding, checks the
  superclass and reads its `prototype` at the original point in evaluation.
  A proxy trap can run and an invalid superclass can throw. Imports used
  only by discarded methods no longer keep those bindings alive.
* Flyrail keeps used classes intact. It also keeps classes with computed
  keys, static blocks, static field initializers or complex superclass
  expressions. A superclass expression can expose a closure over the class
  itself. Ordinary functions do not qualify as known class constructors
  because their `prototype` property can be reassigned.

See ECMAScript [ClassDefinitionEvaluation](https://tc39.es/ecma262/multipage/ecmascript-language-functions-and-classes.html#sec-runtime-semantics-classdefinitionevaluation)
and [MakeConstructor](https://tc39.es/ecma262/multipage/ordinary-and-exotic-objects-behaviours.html#sec-makeconstructor).
The React fixture exports `HostReact.Component` from a host adapter.
Flyrail cannot prove its value from this graph. It does not assume that
anything named `Component` is a safe superclass.

### Sizes and times

JavaScript bytes after gzip level 9. The previous binary is `92afe40d13`.
The `--keep-names` column measures a different esbuild option, not a
guarantee that the tools preserve exactly the same names.

| Entry | Previous Flyrail | Flyrail | Default esbuild | esbuild `--keep-names` |
| --- | ---: | ---: | ---: | ---: |
| Inbox | 1,853 | 1,739 | 1,577 | 1,786 |
| Shop | 2,289 | 2,175 | 1,953 | 2,194 |
| Pricing | 425 | 425 | 519 | 572 |

Median milliseconds over 14 native builds per tool on the Apple M5 Pro.
The timings include startup and reading and writing files, including maps.
Neither Three.js entry changed in raw or compressed size.

| Entry | Previous Flyrail | Flyrail | Default esbuild |
| --- | ---: | ---: | ---: |
| Inbox | 4.16 | 4.17 | 8.95 |
| Shop | 4.26 | 4.32 | 9.06 |
| Pricing | 2.97 | 2.97 | 7.45 |
| Three.js, full | 150.28 | 154.67 | 227.34 |
| Three.js, four names | 146.55 | 140.92 | 217.31 |

Run `bundle exec ruby bench.rb flyrail --shake --samples 14 --json tmp/classes.json`
with `FLYRAIL_BEFORE` pointing to the previous release binary. Set
`FLYRAIL_THREE` as above for the two large graphs. The `trimmed` count
records discarded class bodies separately from whole declarations.

All workloads passed. The [linker probes](../../benchmarks/flyrail/trials/javascript/link.mjs)
matched 56 executions against native modules, rejected 16 graphs and
verified four source positions. The differential counts matched the
previous run across 10,387 inputs. The 48 dependency probes, 96 scope
probes and 12 Chromium checks passed.

## Short module names by frequency and scope

The [linker](../../benchmarks/flyrail/trials/javascript/src/linker/scope/names.rs)
now assigns the shortest available names to the most frequently used
bindings after tree shaking. The previous allocator (`869d9eedec`) added
a dollar prefix to every generated module name. A dollar prefix in the
input could force a longer prefix across the whole bundle.

The [printer](../../benchmarks/flyrail/trials/javascript/src/emit.rs)
records the single character bindings visible at each use. The linker
combines those exclusions and use counts across import aliases, reexports
and namespace getters. A local can block a spelling in one closure without
blocking it elsewhere. Free names remain reserved throughout the bundle.
The linker also reserves longer local names and skips reserved words.
It still preserves observable function names, directly or with the name
restoration helper.

### JavaScript sizes

Gzip level 9, excluding maps. React and its JSX runtime remain external.
The two esbuild columns use different name policies.

| Entry | Previous Flyrail | Flyrail | Default esbuild | esbuild `--keep-names` |
| --- | ---: | ---: | ---: | ---: |
| Inbox | 1,739 | 1,712 | 1,577 | 1,786 |
| Shop | 2,175 | 2,135 | 1,953 | 2,194 |
| Pricing | 425 | 420 | 519 | 572 |
| Three.js, full | 1,592,139 | 1,585,114 | 1,544,924 | Not measured |
| Three.js, four names | 1,560,647 | 1,555,523 | 1,501,171 | Not measured |

The two larger React bundles saved 53 and 73 raw bytes. After compression
they were 8.6% and 9.3% larger than default esbuild. The full Three.js
build saved 82,344 raw bytes, but only 7,025 bytes after gzip.

### Native build times

Median milliseconds across 14 builds per tool on the Apple M5 Pro.
Each process read files and wrote JavaScript and an external source map.
The full and selective Three.js builds took 4.4% and 2.4% longer than
the previous binary. Both saved less than 0.5% in compressed size.

| Entry | Previous Flyrail | Flyrail | Default esbuild |
| --- | ---: | ---: | ---: |
| Inbox | 4.69 | 4.68 | 9.84 |
| Shop | 4.80 | 4.85 | 10.03 |
| Pricing | 3.15 | 3.30 | 7.93 |
| Three.js, full | 170.69 | 178.19 | 267.08 |
| Three.js, four names | 164.51 | 168.49 | 264.95 |

Run `bundle exec ruby bench.rb flyrail --shake --samples 14 --json tmp/short-names.json`.
Set `FLYRAIL_BEFORE` to a release binary from `869d9eedec` and
`FLYRAIL_THREE` to the `src` directory from `three@0.108.0`.

The [linker probes](../../benchmarks/flyrail/trials/javascript/link.mjs)
leave one short spelling available. Two aliases together earn that spelling
unless a nested parameter would capture a read. In that case the next most
frequent eligible binding gets it. Other probes exhaust all 54 short names
and exercise a graph with 900 declarations.

All five workloads passed. The linker matched 63 native executions,
rejected 16 graphs and verified four source positions. Results on 10,387
differential inputs matched the previous run. All 48 dependency probes,
96 scope probes and 12 Chromium checks passed.

## Short names for parameters and local variables

The [local allocator](../../benchmarks/flyrail/trials/javascript/src/emit/names.rs)
ranks parameters and body variables together by how often they appear
in the output. The [pruning pass](../../benchmarks/flyrail/trials/javascript/src/emit/optimize.rs)
subtracts uses when it removes a declaration. Both passes use the same
binding IDs, so pruning no longer needs a second lookup by scope and name.

A function can reuse its parent's short names if it doesn't read any
outer binding that the allocator can rename. A closure that does read
one reserves the enclosing names. Original single letters now restrict
only the scopes where they could conflict. The printer records the
visible letters once per scope rather than walking the scope chain for
each module reference.

### JavaScript sizes

Gzip bytes, excluding maps. The previous binary was `3bc263d901`.
React and the JSX runtime remain external.

| Entry | Previous Flyrail | Flyrail | Default esbuild | esbuild `--keep-names` |
| --- | ---: | ---: | ---: | ---: |
| Inbox | 1,712 | 1,700 | 1,577 | 1,786 |
| Shop | 2,135 | 2,101 | 1,953 | 2,194 |
| Pricing | 420 | 419 | 519 | 572 |
| Three.js, full | 1,585,114 | 1,573,204 | 1,544,924 | Not measured |
| Three.js, four names | 1,555,523 | 1,543,393 | 1,501,171 | Not measured |

The raw React sizes did not change. Different spellings compressed
better, but the inbox and shop still exceeded default esbuild by 7.8%
and 7.6%. Both Three.js builds saved 105,555 raw bytes. After gzip the
full build saved 11,910 bytes and the selective build saved 12,130.

### Native build times

Median milliseconds across 14 builds per tool, including process startup,
file reads and writing JavaScript and an external map. Compare binaries
within this run because the times for the same binary vary between runs.

| Entry | Previous Flyrail | Flyrail | Default esbuild |
| --- | ---: | ---: | ---: |
| Inbox | 4.349 | 4.437 | 9.108 |
| Shop | 4.402 | 4.438 | 9.253 |
| Pricing | 3.119 | 3.135 | 7.573 |
| Three.js, full | 136.043 | 132.468 | 174.188 |
| Three.js, four names | 140.816 | 131.514 | 201.861 |

The React medians rose by less than 0.1 ms. The full and selective
Three.js medians fell by 2.6% and 6.6%. These measurements cover the
whole build, not the cost of allocation alone.

Run `bundle exec ruby bench.rb flyrail --shake --samples 14 --json tmp/local-names.json`
with `FLYRAIL_BEFORE` set to the previous release binary and `FLYRAIL_THREE`
set to the `src` directory from `three@0.108.0`.

The [linker probes](../../benchmarks/flyrail/trials/javascript/link.mjs)
cover dead reads, competing parameters and body variables, independent
and capturing closures, nested defaults, hoisted variables and a function
with 80 parameters. The linker matched 67 native executions, rejected 16
graphs and checked four source positions. All five workloads passed, as
did 48 dependency probes, 96 scope probes and 12 Chromium checks.
Differential counts stayed the same across 10,387 inputs, including
4,037 executions.

## Syntax minification

The [parser](../../benchmarks/flyrail/trials/javascript/src/flyrail/syntax.rs)
identifies statement boundaries. The [printer](../../benchmarks/flyrail/trials/javascript/src/emit/syntax.rs)
combines adjacent declarations of the same kind. It also removes redundant
braces and parentheses, simplifies boolean tests and shortens returns.
The [linker](../../benchmarks/flyrail/trials/javascript/src/linker/scope/shake.rs)
joins module declarations only after it knows which ones survive tree shaking.

### Each pass in isolation

The [benchmark](../../benchmarks/flyrail/trials/javascript/shake.mjs)
compares each `FLYRAIL_ONLY` setting with `none`. Both still use the same
linker and name allocator. Positive numbers are gzip bytes saved, excluding
source maps. The savings don't add up because the passes change what the
others see and gzip shares a dictionary across the file.

| Pass | Inbox | Shop | Pricing | Three.js, full | Three.js, four names |
| --- | ---: | ---: | ---: | ---: | ---: |
| `declarations` | 5 | 9 | 7 | 3,979 | 3,863 |
| `conditional` | 0 | 0 | 0 | −159 | −158 |
| `braces` | 0 | 0 | 0 | 2,180 | 2,156 |
| `parentheses` | 0 | 0 | 0 | 493 | 449 |
| `booleans` | 0 | 0 | 0 | 4 | 13 |
| `returns` | 0 | 0 | 0 | 137 | 137 |

Converting pairs of returns to conditional expressions saved 1,460 raw
bytes on each Three.js build but increased both compressed files. The
trial keeps `conditional` available for measurement only. The default
still simplifies branches that return opposite boolean literals.

### Combined gzip sizes

The previous binary was `05a3190135`. React and its JSX runtime remain
external. The two esbuild columns use different name policies.

| Entry | Previous Flyrail | Flyrail | Default esbuild | esbuild `--keep-names` |
| --- | ---: | ---: | ---: | ---: |
| Inbox | 1,700 | 1,695 | 1,577 | 1,786 |
| Shop | 2,101 | 2,091 | 1,953 | 2,194 |
| Pricing | 419 | 417 | 519 | 572 |
| Three.js, full | 1,573,204 | 1,566,252 | 1,544,924 | Not measured |
| Three.js, four names | 1,543,393 | 1,536,403 | 1,501,171 | Not measured |

### Native build times

Median milliseconds across 14 builds per tool, including process startup,
file reads and writing JavaScript and an external source map.

| Entry | Previous Flyrail | Flyrail | Default esbuild |
| --- | ---: | ---: | ---: |
| Inbox | 12.995 | 13.538 | 19.958 |
| Shop | 15.891 | 15.214 | 21.412 |
| Pricing | 11.306 | 11.586 | 18.381 |
| Three.js, full | 249.147 | 257.371 | 398.602 |
| Three.js, four names | 284.871 | 356.648 | 475.668 |

The selective build took 25.2% longer than the previous binary. Individual
Flyrail builds ranged from 178 to 552 ms. A smaller comparison used one
copy of Three.js with the same four names and four workers. It timed
linking and printing in memory, excluding startup, input decoding and disk
access. The median of six samples of three warm builds each went from
10.74 to 10.77 ms. The smaller run does not explain the full build result.

Run `bundle exec ruby bench.rb flyrail --shake --samples 14 --json tmp/syntax.json`
with `FLYRAIL_BEFORE` set to the previous release binary and `FLYRAIL_THREE`
set to the `src` directory from `three@0.108.0`.

The [linker probes](../../benchmarks/flyrail/trials/javascript/link.mjs)
compare each pass alone and the default output with native execution.
They cover removed declarations, automatic semicolons, dangling `else`,
sequence expressions, optional chains, shadowed `undefined` and side effects.
The linker matched 73 native graphs, rejected 16 and checked four source
positions. All five workloads passed, as did 48 dependency probes, 96 scope
probes and 12 Chromium checks. Differential counts stayed the same across
10,387 inputs, including 4,037 executions.

## Where a file build spends its time

Flyrail did not finish in half of esbuild's time in any of the 28 large
build pairs. The largest serial cost was writing the source map in memory.
Encoding the mappings and serializing the map as JSON took 44% to 46% of
native wall time, before writing either file to disk.

### Ordinary binaries

The [runner](../../benchmarks/flyrail/trials/javascript/shake.mjs)
alternated the order of the two release binaries over 14 pairs per workload
on an Apple M5 Pro. The medians include process startup, reading the graph
and writing minified JavaScript and an external map with embedded sources.
Speedup divides the esbuild 0.28.2 median by Flyrail's median. The last
column compares the two times within each pair.

| Entry | Flyrail ms | esbuild ms | Speedup | Pairs at least 2× |
| --- | ---: | ---: | ---: | ---: |
| React inbox | 4.107 | 8.447 | 2.06× | 13/14 |
| React shop | 4.138 | 8.505 | 2.06× | 10/14 |
| React pricing | 2.936 | 6.960 | 2.37× | 14/14 |
| Three.js, full | 133.556 | 174.192 | 1.30× | 0/14 |
| Three.js, four names | 132.839 | 192.906 | 1.45× | 0/14 |

At the measured esbuild medians, Flyrail would need to save 46.46 ms
on the full build and 36.39 ms on the selective build to reach 2×.
The much higher times from the previous syntax trial did not recur.
This run does not explain that variation.

### Native wall time

A [separate release binary](../../benchmarks/flyrail/trials/javascript/src/profile.rs)
recorded the phases of the same file builds. These are mean milliseconds
per build across 14 runs, excluding process startup and the profile report.
The rows partition wall time. The parallel row counts each batch once,
from submitting the files until all workers finish.

| Phase | Three.js, full | Three.js, four names |
| --- | ---: | ---: |
| Parallel file loading and compilation | 40.062 | 39.476 |
| Discover the next batch of files | 2.463 | 2.475 |
| Build and order the module graph | 2.055 | 2.019 |
| Trace reachable bindings | 6.308 | 4.241 |
| Prune modules and prepare scopes | 1.568 | 1.484 |
| Allocate module names and connect imports | 2.619 | 2.505 |
| Print wrappers and patch JavaScript | 5.123 | 4.668 |
| Encode source map positions | 38.951 | 38.538 |
| Serialize the map as JSON | 18.040 | 17.988 |
| Write JavaScript and map files | 6.933 | 4.919 |
| Other setup and cleanup | 4.841 | 4.780 |

### Inside the parallel batches

These are mean milliseconds summed over workers. They include time waiting
for file access and scheduling. They are neither CPU time nor additional
wall time. Module printing includes recording byte positions. The serial
map encoder later translates them to line and UTF-16 column deltas.

| Worker phase | Three.js, full | Three.js, four names |
| --- | ---: | ---: |
| Canonicalize paths and read files | 496.634 | 491.201 |
| Parse and build the token plan | 76.873 | 74.654 |
| Resolve scopes | 32.166 | 31.504 |
| Prune local declarations | 2.997 | 2.977 |
| Allocate local names | 3.099 | 3.055 |
| Print modules | 53.387 | 52.106 |

Both graphs loaded 3,691 files in batches of 1, 10, 1,590, 2,000, 80
and 10. Dividing summed worker time by parallel wall time gives about
16.6 overlapping workers out of 18. The two widest batches account for
over 93% of parallel wall time. Waiting for narrow batches was not the
main cost on this graph.

The next experiment should move per-module position encoding off the
serial path. The [map writer](../../benchmarks/flyrail/trials/javascript/src/sourcemap.rs)
carries deltas between modules, so the join must account for each module's
first segment and any generated lines between modules. Retain identical
map bytes, including for Unicode and reordered JSX, and measure JSON
serialization separately. Even halving both map phases would save only
about 28 ms at these means.

### Reproduction and checks

Set `FLYRAIL_THREE` to the `src` directory from `three@0.108.0` and run
`bundle exec ruby bench.rb flyrail --profile --samples 14 --json tmp/phases.json`.
Without the variable the command profiles the three React workloads.
The [profile driver](../../benchmarks/flyrail/trials/javascript/profile.mjs)
records raw phase times and batch sizes. Only the instrumented binary
includes the phase clocks. All 70 profiled builds matched the ordinary
JavaScript and maps byte for byte. A separate three-module case with
Unicode matched `2a07780fe8` with one and four workers.

## Parallel source maps

The [map writer](../../benchmarks/flyrail/trials/javascript/src/sourcemap.rs)
encodes each module after the linker patches its identifiers. A module starts
on a fresh generated line. Only its first segment needs the preceding
module's source position. The join writes those segments in order and
counts intervening lines, including modules with no mappings. Below 64 KiB
of generated code the writer runs serially. The file writer copies the
mapping alphabet directly into JSON. Paths and source text still use
serde_json for escaping.

For a direct comparison, set `FLYRAIL_BEFORE` to the absolute path of
the release binary from `41b58302f1` and repeat the profile command above.
The runner checks both output files against that binary before timing.
These are medians in milliseconds from 14 rounds on the same M5 Pro.

| Entry | Previous | New | esbuild | esbuild / new | Rounds at least 2× |
| --- | ---: | ---: | ---: | ---: | ---: |
| React inbox | 4.095 | 4.250 | 8.558 | 2.01× | 8/14 |
| React shop | 4.309 | 4.392 | 8.954 | 2.04× | 12/14 |
| React pricing | 2.985 | 3.031 | 7.247 | 2.39× | 14/14 |
| Three.js, full | 132.002 | 90.772 | 193.522 | 2.13× | 7/14 |
| Three.js, four names | 179.085 | 127.894 | 266.758 | 2.09× | 10/14 |

The new binary beat the previous one in 27 of 28 large rounds. The
selective run was slower for all three binaries. Compare within each row,
not across runs. React medians rose by 0.05 to 0.16 ms.

Mean encoding time fell from about 39 ms in the earlier profile to 5.74
and 7.35 ms. JSON still took 15.93 and 17.98 ms. These separate profiles
do not establish a consistent serialization speedup.

Across workers, canonicalizing paths and checking containment took 31%
of summed worker time on both large graphs. Opening files took 38% to
39%, and reading and closing them took 5%. These costs overlap. The next
filesystem experiment should target path lookup and opening, not larger
read buffers. Keep the entry directory boundary and symlink checks.

All five workloads matched the previous JavaScript and maps. All 70
profiled outputs matched ordinary builds. A large JSX graph with Unicode,
mixed line endings and reordered positions also matched with one and four
workers. The linker passed 73 graphs, 16 rejections and four map positions.

## File lookup and parallel source content

On macOS the [file loader](../../benchmarks/flyrail/trials/javascript/src/linker.rs)
opens ordinary relative paths with Darwin's `O_NOFOLLOW_ANY`. The kernel
checks every component for symlinks during the open. A failed open, an
absolute path or a parent component still goes through canonicalization
and the entry directory check. Other platforms keep the previous loader.

For maps with at least two sources and 256 KiB of source text, the
[writer](../../benchmarks/flyrail/trials/javascript/src/sourcemap.rs)
escapes batches of source strings while another worker writes the map
prefix. It joins the array interiors in source order. This trades temporary
buffers for less serial work. Small maps keep the direct writer.

The same profile command ran 14 rounds on the M5 Pro with `FLYRAIL_BEFORE`
pointing to `cb032ce628`. Times are medians in milliseconds. The previous
binary also ran faster than in the earlier trial, so compare within rows.

| Entry | Previous | New | esbuild | esbuild / new | Rounds at least 2× |
| --- | ---: | ---: | ---: | ---: | ---: |
| React inbox | 3.269 | 3.211 | 6.913 | 2.15× | 11/14 |
| React shop | 3.304 | 3.296 | 6.906 | 2.10× | 13/14 |
| React pricing | 2.526 | 2.459 | 5.825 | 2.37× | 14/14 |
| Three.js, full | 74.148 | 58.642 | 141.089 | 2.41× | 14/14 |
| Three.js, four names | 82.871 | 68.354 | 174.678 | 2.56× | 11/14 |

The large builds beat the previous binary in 26 of 28 rounds. Mean map
serialization took 2.05 and 2.94 ms. Loading and compiling the files took
27.68 and 30.78 ms. The canonicalization counter now includes the cheap
path check. It recorded 1.69 and 2.05 ms summed over workers. Opening
files still took 242 and 258 ms across overlapping workers.

All five workloads matched the previous code and maps, and all 70
instrumented builds matched ordinary output. Twelve path cases ran with
one and four workers, including file and directory symlinks inside and
outside the root, absolute paths, traversal, loops and missing files.
Large maps with escaped Unicode text and failure messages matched the
previous binary. These filesystem results apply to macOS only.

## Linux file builds and peak memory

The macOS speedups did not carry over to the Linux VM. Neither large
graph reached twice esbuild's speed in any of 12 rounds. Flyrail used
about a quarter of esbuild's peak resident memory on both.

The host was Docker Desktop running Linux 7.0.14 on arm64 with 18 CPUs.
Inputs and outputs lived on a Linux volume, not a shared host directory.
The [runner](../../benchmarks/flyrail/trials/javascript/linux.py) warmed
each binary once, then rotated and reversed the order of three binaries
over 12 rounds. These are median milliseconds and median process peak
RSS in MiB. The [launcher](../../benchmarks/flyrail/trials/javascript/measure.c)
uses `wait4` from a small process so Python's resident pages do not set
the minimum reported for a small build. Times include process startup,
minification and writing external maps with sources. They do not measure
a running Rails worker or cold filesystem caches.

| Input | Flyrail ms | esbuild ms | Speedup | Flyrail MiB | esbuild MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| React inbox | 1.84 | 2.21 | 1.20× | 2.98 | 23.09 |
| React shop | 1.86 | 2.37 | 1.27× | 2.93 | 22.96 |
| React pricing | 1.05 | 1.76 | 1.67× | 2.70 | 17.31 |
| Three.js, full | 54.20 | 99.74 | 1.84× | 134.32 | 552.79 |
| Three.js, four names | 52.29 | 99.62 | 1.91× | 132.54 | 548.05 |
| Rails layout, imports resolved in advance | 4.73 | 5.38 | 1.14× | 4.00 | 29.38 |

Linux now uses `openat2` with `RESOLVE_NO_SYMLINKS` on ordinary paths.
If the call fails the loader still canonicalizes and checks containment.
The syscall worked in this VM. Against `9c9d5a470a`, the two large
medians improved by only 0.19 and 0.14 ms. Each won 7 of 12 rounds.
That is not convincing evidence of a speedup. All 12 path cases matched
the previous loader, including file and directory symlinks and escapes.

A separate control changed only the file writer to serialize source
content serially. Over 12 paired runs, parallel serialization saved
5.09 ms on the full build and 5.61 ms on the selective build at the
cost of 7.51 and 7.57 MiB of additional peak RSS. Output bytes matched.

### Rails coverage

Across eight opted-in checkouts, 1,426 tracked JavaScript and JSX files
under `app` and `lib` yielded 21 candidate entries under `layouts` or
named `application`. This is a source inventory, not a trace of the
assets a Rails page loads. The file trial staged tracked sources under a
checkout root and re-exported each candidate from there. Only two built
unchanged with both tools. Neither imported another module. Six other
closed two-module graphs ran, but none represents a full application.

Stock esbuild resolved one more layout from the original checkout:
60 ES modules including 58 package files. For the last row only, the
layout became `entry.js` and three nonrelative specifiers were replaced
with relative paths from esbuild's metafile. Both tools received the same
files. The other 173 imports were unchanged. A second metafile verified
all 176 edge targets and Flyrail emitted all 60 sources. This measures
compilation after resolution, not end-to-end Rails performance. No
private source was executed. Neither tool's standalone CLI implements
Proscenium's full Rails resolution rules.

To repeat the Linux measurements, place the locked release builds
`flyrail` and `baseline` and the native esbuild 0.28.2 executable
`esbuild` in a scratch directory on Linux. Compile `measure.c` with
`cc -O2 measure.c -o measure`. Stage one directory per workload under
`graphs/`, with its `entry.js` and dependencies, then run `python3
linux.py` from the scratch directory. The driver compares JavaScript
and map hashes across Flyrail versions before timing. Use disposable
copies: the tools write their outputs inside each graph.

## Rails entries without rewriting imports

The optional `rails` trial built the 60-module layout above directly from
the checkout. All 60 canonical input paths matched the stock esbuild
metafile. Every embedded source matched the original file byte for byte.
No specifiers were edited, and the benchmark never ran application JavaScript.

On the M5 Pro, the native processes alternated order for 12 timed pairs
after a warmup. The medians include process startup, loading the graph,
minification and writing files with external JS maps. Flyrail also reads
its configuration and writes a CSS sibling, empty on these entries.
Neither time includes a Rails boot or obtaining the configuration.

| Unchanged entry | Flyrail ms | esbuild 0.28.2 ms |
| --- | ---: | ---: |
| Layout with 60 modules | 9.735 | 12.482 |
| Single file A | 5.513 | 5.216 |
| Single file B | 3.645 | 5.159 |

Only three of the same 21 candidate entries built. The 1.28× result on
one layout is not a full application speedup. Counting the first error
per remaining entry, 13 reached dynamic `import()`, one reached `require()`,
one needed top-level await, one referenced an RJS asset and two could not
resolve packages. Fixing a first error may expose another. No failing
graph was timed with a dependency removed or replaced.

### What the trial supports

The [configuration exporter](../../benchmarks/flyrail/trials/javascript/rails_config.rb)
uses Bundler and Proscenium's adoption, install and stale checks. Two
checkouts provided live development aliases through Rails runner. The
other three with candidate entries used Bundler without booting Rails.
The snapshot is local, contains absolute paths and must be regenerated
after a dependency or configuration change.

The [loader](../../benchmarks/flyrail/trials/javascript/src/linker/rails.rs)
resolves root paths, exact aliases, `@rubygems` paths, scoped npm
subpaths and conditional exports with `oxc_resolver`. Resolution uses
`browser`, `import`, `proscenium` and the configured environment, with
`module`, `browser`, `main` as the entry field order. A mapped gem uses
its [dependency context](../../benchmarks/flyrail/trials/javascript/src/contexts.rs).
This is a single static graph trial: `unbundle:` targets are included
in that graph, not published at separate URLs.

The [CSS adapter](../../benchmarks/flyrail/trials/javascript/src/styles.rs)
uses Lightning CSS to compile stylesheets. A JS import of a CSS module
gets a default class proxy and named exports. The linker emits one CSS
file in module evaluation order, once per directly imported stylesheet.
The caller must load it. This is not the engine's style injection path.
The probes cover JSX, composition, plain CSS, URL rebasing, and agreement
with the Ruby class helpers for app and gem files. The JS map describes
the generated CSS facades, not CSS positions. Proscenium mixins and npm
exports in CSS `@import` are not implemented.

### Reproduction

From the repository root, with the trial's Node dependencies installed:

```sh
trial=benchmarks/flyrail/trials/javascript
cargo build --release --locked --features rails --manifest-path "$trial/Cargo.toml" --target-dir tmp/flyrail-js
node "$trial/rails.mjs"
```

From each app checkout, run `bin/rails runner -e development /absolute/path/to/rails_config.rb`
and save its JSON in a private temporary file. Without Rails aliases use
`bundle exec ruby /absolute/path/to/rails_config.rb`. From this repository,
pass one or more such files to `node "$trial/rails.mjs"` for aggregate
coverage and raw timings. For one build, run
`tmp/flyrail-js/release/flyrail-js rails CONFIG ENTRY OUTPUT.js` with an
entry relative to the app root. This writes `OUTPUT.js`, `OUTPUT.js.map`
and `OUTPUT.css`. The trial does not change the installed Rails engine.

## Does Flyrail need CommonJS?

Keep application code and browser output ESM. Strict ESM alone would not build the current
dependency graphs unchanged, but a small number of packages account for
most of the exposure. Test those boundaries before implementing Node's
loader semantics.

### Layouts and application entries

The earlier `require()` failure was React's npm entry, not Rails code.
With the development checkout's actual React import map and externals,
the only npm package contributing CommonJS to the 21 candidate graphs
was `map-obj@4.3.0`. Ten entries in one checkout and three in another
reached it through `decamelize-keys@2.1.0`. Both development and production
condition selections gave the same result. Three package edges were
unresolved in the checkout without installed npm dependencies. The
absence of further CommonJS there is unknown.

As a control, removing the import map externals in the first checkout
brought React's CommonJS back into ten entries. In a separate test,
keeping the externals and redirecting only `decamelize-keys`'s import
of `map-obj` to an installed 6.0.0 ESM entry removed the last npm
CommonJS contribution from the 16 candidate graphs in those two
checkouts. No dependency files or lockfiles changed. This tests
resolution and linking only. [The parent declares `^4.3.0`](https://registry.npmjs.org/decamelize-keys/2.1.0),
so a major version override is not a safe default.

### Side-loaded sources

A layout does not import every component that Rails can render. Across
eight checkouts, the wider inventory considered 1,300 tracked `.js`,
`.mjs` and `.jsx` roots under `app` and `lib`, excluding vendor,
node_modules and test, spec, mock and fixture patterns. Five roots failed
to build. Each row counts distinct npm package names with retained CommonJS
code, and source roots with a graph path to such code. These are not page
loads or a count of installs.

| Scenario | Dev packages | Dev roots | Production conditions packages | Production conditions roots |
| --- | ---: | ---: | ---: | ---: |
| Configured aliases and externals | 26 | 737 | 23 | 737 |
| Also externalize React and React DOM, including subpaths | 23 | 721 | 20 | 715 |
| Also cut edges to `map-obj` and `remove-accents` | 21 | 28 | 18 | 16 |

The last row is a reachability estimate, not a working replacement.
`map-obj` reached 700 roots and `remove-accents` reached 384, with
overlap. [match-sorter 8.4.6](https://registry.npmjs.org/match-sorter/8.4.6)
selects `remove-accents@0.5.0`. The installed entry files of both
high-impact CommonJS versions assign `module.exports` and attach
properties to it. Neither calls `require()`. A default export without
those properties would change the API. Other paths include `prop-types`,
`fbjs`, `copy-to-clipboard` and `extend`. Counts include their CommonJS
dependencies, not just the packages an application imports directly.

### Method and limits

This was a static survey using [esbuild 0.28.2 metafiles](https://esbuild.github.io/api/#metafile),
not successful Flyrail builds. It followed static imports, literal dynamic
imports and resolved `require` edges. It used browser ESM, automatic JSX,
`module`, `browser`, `main` field priority and the environment and
`proscenium` conditions from [the builder](../../internal/builder/build.go).
Seven development Rails boots supplied aliases, externals and gem mappings.
The eighth checkout supplied Bundler paths only. Production conditions
changed JSX mode, package selection, minification and `NODE_ENV` without
booting production. The survey modeled [gem lookup](../../internal/plugin/lookup.go)
and [browser replacements](../../internal/replacements/build.go). It did
not fetch external URLs, run application JavaScript or process non-JS
assets such as RJS.

The survey grouped entry points by checkout, splitting failed batches to
isolate failures. It counted a package when a reachable input under
`node_modules` had `format: cjs` and contributed bytes to a JS output.
Retention is per batch, not proof a given page executes the code.
Unresolved requests were recorded and left external to continue tracing
other branches. The wider configured scan recorded 39 unresolved importer
and request pairs before the final test-helper exclusion. Missing packages,
computed imports and externally supplied modules can hide further uses.

The Flyrail trial rejects CommonJS with `FLYRAIL001`. The Rails loader
reports the importer chain. The application chooses an ESM dependency
or an explicit alias. Flyrail does not substitute packages, change
versions or provide a `require` runtime.

### Remaining CommonJS packages

The 16 remaining roots in the production estimate cross seven package
boundaries. I checked the installed versions. An ESM entry on a parent
package does not guarantee ESM throughout its dependency graph.

| Package | What the application would need to address |
| --- | --- |
| [prop-types 15.8.1](https://unpkg.com/prop-types@15.8.1/index.js) | Both branches assign `module.exports`. Changing the environment does not remove CommonJS. |
| [prop-types-exact 1.2.7](https://unpkg.com/prop-types-exact@1.2.7/src/index.js) | The entry uses `require` for its helpers. Check the package that uses the validators. |
| [copy-to-clipboard 3.3.3](https://unpkg.com/copy-to-clipboard@3.3.3/index.js) | [react-use-clipboard](https://unpkg.com/react-use-clipboard@1.0.9/dist/react-use-clipboard.module.js) imports it even from its ESM build. A change to the browser clipboard API would need to handle asynchronous failure. |
| [react-fast-compare 3.2.4](https://unpkg.com/react-fast-compare@3.2.4/index.js) | [react-popper](https://unpkg.com/react-popper@2.3.0/lib/esm/usePopper.js) imports the CommonJS comparator from its ESM hook. |
| [extend 3.0.2](https://unpkg.com/extend@3.0.2/index.js) | [unified](https://unpkg.com/unified@11.0.5/lib/index.js) imports it for merging configuration. Object spread would change deep merges. |
| [loadjs 4.3.0](https://unpkg.com/loadjs@4.3.0/dist/loadjs.umd.js) | The package entry is UMD. Check whether the callers load modules, classic scripts or styles before moving to `import()`. |
| [fbjs 3.0.5](https://unpkg.com/fbjs@3.0.5/lib/invariant.js) | The helpers are CommonJS. Check individual subpaths rather than the package entry alone. |

In development, [micromark](https://unpkg.com/micromark@4.0.3/dev/lib/create-tokenizer.js)
also imports [debug](https://unpkg.com/debug@4.4.3/src/browser.js).
Its browser entry still uses `exports`. No package was replaced.

## Native modules on demand and ahead of time

The [native module trial](../../benchmarks/flyrail/trials/javascript/src/linker/rails/split.rs)
built six of the same 21 unchanged Rails entries. The earlier static
linker built three. The six graphs contained 1, 1, 6, 16, 24 and 60
modules. All 108 outputs matched the bytes returned by the
[Ruby binding](../../benchmarks/flyrail/trials/javascript/module.rb).
The comparison read private sources without running their JavaScript.

The other 15 graphs stopped at the following first errors. Ten reached
`map-obj` and three reached React's CommonJS entry. Two could not find
the Hotwire packages in a checkout without installed npm dependencies.
The trial used the actual development aliases and externals in two
checkouts and Bundler snapshots in three. It did not change an app,
introduce an alias or assume that React was external.

Ruby could compile 19 of the 21 entry files individually. A successful
entry request does not prove that a lazy dependency will build. For
example, a CommonJS error can surface when the browser asks for a later
module. The complete graph check is necessary before release.

### Cost of a request

On the M5 Pro, the median time for a warm Ruby call fell from 3.585 ms
to 0.051 ms when Ruby reused the project configuration. Each pair built
the same entry with a fresh or reused compiler in alternating order.
The figures are the medians of the 19 entry medians, with nine pairs
per entry after warmup. Each call returned the same bytes. The times
include FFI and file reads, not Rails boot, HTTP or the rest of the graph.
They do not measure a speedup over esbuild.

A [snapshot](../../benchmarks/flyrail/trials/javascript/src/linker/rails.rs)
holds the app and gem roots, aliases, conditions and dependency contexts.
Reopen it when configuration or installed packages change. Each request
checks the installation marker and gets its own resolver. Neither file
contents nor missing lookups persist across requests. The trial does
not start a compiler process or need a prior asset build.

### Browser behaviour and limits

The [Chromium probe](../../benchmarks/flyrail/trials/javascript/split.mjs)
compares the prebuilt files with modules compiled as the browser requests
them. Ruby also compiled the same 19 modules concurrently. The probe
checks lazy evaluation, namespace identity, live bindings, async errors
and top level `await`. It covers JSX, local SVG components and merged
`proscenium/i18n` translations. Rails still serves root `.rjs` URLs.

A dynamic import can use a literal or a template with one substitution
between a fixed directory and a filename suffix. The template can be
assigned to a local `const`. Both modes list the matching files and
emit the same list of allowed URLs. An unknown key rejects the import
without making a request. Only the complete build compiles all candidates.

The trial emits one ES module per source. An imported stylesheet adds
a style element when its module runs. The browser evaluates a shared
stylesheet once, in import order, before its importer. Each stylesheet
still costs a module request. Concurrent lazy imports can apply unrelated
styles in different orders. Inline styles also need permission under
the application's content security policy. The trial does not yet group
modules, shake unused exports across files, emit versioned URLs or serve
requests from Rails middleware. The earlier single bundle timings do
not measure this delivery strategy.

Build the `rails` feature as above, then run the following from the
repository root with Playwright Chromium installed:

```sh
trial=benchmarks/flyrail/trials/javascript
node "$trial/rails.mjs"
node "$trial/split.mjs"
tmp/flyrail-js/release/flyrail-js split CONFIG ENTRY DIR
tmp/flyrail-js/release/flyrail-js module CONFIG ENTRY DIR
```

Use an empty output directory and discard it on failure. The `split`
command writes all reachable modules. The `module` command writes only
the requested one. For in-process use, require `module.rb` and call
`Proscenium::Flyrail::Compiler.new(config_path).compile(logical_path)`. Keep the
compiler instance for subsequent requests. Pass only trusted asset names,
not arbitrary request paths.

## Automatic grouping trial

Across the six complete Rails entries, the [grouping trial](../../benchmarks/flyrail/trials/javascript/src/linker/rails/split/group.rs)
reduced 93 distinct module files to 25. The earlier count of 108 counted
a shared file once per entry. Here each app supplied its successful entries
together. The four projects went from 1, 7, 60 and 25 files to 1, 5, 1
and 18 respectively. These are file counts, not page load timings.

Run `flyrail-js group CONFIG DIR ENTRY...` or call `compiler.group(*entries)`
in Ruby to get the same output by URL. Supply all entries that can share
state together. There is no bundle configuration. The compiler walks the
whole graph on that call, including lazy targets. The browser still loads
lazy code on demand. Unlike `compiler.compile`, this mode does not limit
compiler work to the requested module.

The linker groups a static region only when no other import enters below
its root. It removes unused private exports and preserves live public
bindings. An asynchronous parent can still import a grouped static child.
The browser probe verifies that two entries share a mutable store and that
loading a lazy group applies three sheets in two style elements. The
intervening JavaScript observes the first two sheets before the third runs.
A cycle back to the entry keeps its
native URL so its own imports see the same namespace object as the caller.

### Repeated grouped builds

On the 60 module Rails layout, a clean grouped call took 5.201 ms and a
warm call took 1.379 ms. These are medians of nine alternating pairs on
the M5 Pro. Both compilers were open before timing. All outputs matched.

The first cache read each source again. The current Ruby compiler retains
the previous graph and checks [file metadata](../../benchmarks/flyrail/trials/javascript/src/inputs.rs)
before reading a source. It still resolves literal imports and scans
template directories. The CSS cache tracks imported sheets and paths
where the resolver looked for a sheet. The locale cache tracks both the
directory and its YAML files. It links a group again if its members,
their order or any input changes. Concurrent calls can start cold rather
than wait for another build. A filesystem that reports identical metadata
after a same size edit can hide that change.

### Grouped source maps

Set `"source_maps": true` in the trial configuration to include inline
JavaScript source maps in grouped output. They include source text, so
keep them off for publicly served assets unless that is intentional.
The compiler maps linked tokens through the first transform to the
original JavaScript or JSX. A native module that stays separate keeps
its own map. Generated CSS and SVG code does not map back to positions
in the original stylesheet or XML.

### Development middleware comparison

The [request benchmark](../../benchmarks/flyrail/trials/javascript/requests.rb)
sent the same HTTPS Rack request through the consumer's Rails application
for the 60 module layout. The installed Proscenium middleware took 10.173 ms.
Flyrail took 4.141 ms with an empty graph cache and 1.308 ms with a warm
cache. Each figure is the median of nine requests in rotating order.

The benchmark switches implementations at the asset middleware, before
the pending migration check that rejected the earlier controller route.
It leaves that check and the database alone. It includes response body
consumption but excludes Rails boot, opening the compiler, network time
and browser execution. The installed middleware returned 99,493 bytes
and Flyrail returned 46,538. The benchmark checks repeatability within
each implementation, not equivalent output or a general compiler speedup.

### Tooltip behavior and comparable sizes

The first Flyrail response above failed in Chromium before it attached
a tooltip. The dependency read `process.env.NODE_ENV` without a browser
definition. The Rails trial now substitutes the configured `environment`
(default `development`) for that global read, leaving local bindings alone.

Set `FLYRAIL_TOOLTIP_PROBE=1` for the tooltip layout when running the
request benchmark. The [probe](../../benchmarks/flyrail/trials/javascript/tooltips.mjs)
loads each response in a fresh Chromium context without a server. Both
showed the expected text on hover and focus, agreed on placement, linked
the trigger to the tooltip for screen readers and removed it on dismissal.
This tests the initializer, not the whole application.

The corrected response took 3.997 ms clean and 1.236 ms warm against
10.208 ms for Proscenium. The timing excludes browser checks and size
normalization. The development size advantage disappeared when both
responses went through the same esbuild ESM transform:

| Bytes | Proscenium | Flyrail |
| --- | ---: | ---: |
| Served | 99,493 | 46,454 |
| Compact whitespace and strip comments | 74,850 | 49,332 |
| Also shorten identifiers | 41,734 | 43,813 |
| Also minify syntax | 39,156 | 42,197 |
| Gzip the last row at level 9 | 14,087 | 15,233 |

Reprinting can increase size. This compares two development responses
after identical processing, not the output of two production builds.

### What accounts for the remaining bytes?

Flyrail now folds braced environment guards without an `else`, retaining
hoisted `var` bindings in flat bodies. It rejects writes to the global
environment constant instead of printing an assignment to a string.
An ESM entry no longer constructs its own namespace object unless the
graph reads it.

The development response fell to 45,845 bytes. The same ESM transform
and gzip gave 15,132 bytes for Flyrail and 14,087 for Proscenium.
Turning on tree shaking in that transform removed no uncompressed bytes
from either output. Both still contained 294 `function` tokens.

The Flyrail entry restores 110 function names. The probe measured the
body without that preamble at 14,117 bytes after normalization and gzip.
That accounts for 1,015 of the 1,045 extra bytes. It is a size experiment
only. The browser runs the complete response because removing those calls
changes what JavaScript sees in `Function.name`.

Setting the trial environment to `production` removed all 12 comparisons
in this layout. Its 42,437 byte response passed the same tooltip checks.
This used local sources and a compiler setting, not a production Rails app.
The development middleware medians were 10.401 ms for Proscenium and
4.058 ms clean or 1.191 ms warm for Flyrail.

### Browser delivery with module preloads

Run `node benchmarks/flyrail/trials/javascript/delivery.mjs /path/to/node_modules 24 7`
with the Rails trial binary built, OpenSSL, Playwright Chromium and a Tippy
installation with Popper. Replace 24 with 1 for the smaller graph.
The [benchmark](../../benchmarks/flyrail/trials/javascript/delivery.mjs)
generates one module per card using the same tooltip dependency as the
Rails layout. These are synthetic pages, not application page timings.

Chromium 161 loaded gzip responses over local HTTPS with HTTP/2, a 20 Mbps
download limit and either zero or 50 ms of added latency. Every static
module had a preload hint. Each round used a fresh context, then a warm
navigation, then a change to one card and the URL of its importer.
The browser showed the expected tooltip after each navigation. The table
gives median milliseconds over seven rotating rounds from navigation start
until all cards initialized, before hover. Builds ran outside the timer.

| Cards | Delivery | Cold JS requests | Local cold / warm / edit | 50 ms cold / warm / edit |
| --- | --- | ---: | --- | --- |
| 1 | Native | 60 | 49.3 / 6.6 / 6.9 | 157.3 / 59.7 / 112.2 |
| 1 | Group packages only | 3 | 17.5 / 4.0 / 5.0 | 126.4 / 57.9 / 109.8 |
| 1 | Automatic groups | 1 | 15.0 / 6.5 / 10.8 | 124.1 / 58.2 / 117.8 |
| 24 | Native | 83 | 65.2 / 9.2 / 10.8 | 173.3 / 64.0 / 115.2 |
| 24 | Group packages only | 26 | 32.9 / 6.4 / 6.8 | 140.0 / 59.8 / 114.6 |
| 24 | Automatic groups | 1 | 17.2 / 4.7 / 12.9 | 125.7 / 58.1 / 120.7 |

The 24 card page transferred 754 compressed body bytes after the edit
with grouped packages versus 16,300 with one group, including HTML but
not headers. All warm navigations fetched only HTML. Grouping everything
won cold loads here. Keeping packages separate avoided downloading them
after a local edit. The fixture has one shared package entry, no lazy
imports and no stylesheet requests. It cannot establish a general cutoff.

### Three pages sharing React components

The previous trial had no shared JSX runtime. In the [three page trial](../../benchmarks/flyrail/trials/javascript/pages.mjs)
the runtime is a dependency of every JSX component. The current linker
cannot combine a region if another module imports one of its children.
That protects shared state, but here it leaves the application split. The
automatic and package-only modes both requested 187 scripts on first load.

Run `node benchmarks/flyrail/trials/javascript/pages.mjs /path/to/node_modules 7 1`
with the same prerequisites as the previous trial and the benchmark's
React dependencies. Change the last argument to `2` for twice as many
application files per section.

The fixture uses counts from a local import inventory of three account
screens. We started with each React entry and its common Rails layout,
followed static imports and counted each local file once per page. The
counts include imports that a compiler might remove. They exclude packages,
unresolved generated resources and lazy imports. The browser discovers
the entry from the HTML at DOMContentLoaded. This models a server rendered
page that knows which component it needs before the client boots.

| Local inputs | JS and JSX | CSS | SVG |
| --- | ---: | ---: | ---: |
| First page | 132 | 38 | 13 |
| Second page | 100 | 24 | 8 |
| Third page | 105 | 26 | 14 |
| Shared by all three | 95 | 23 | 8 |
| Additional files for one lazy panel | 30 | 14 | 4 |

The fixture recreates those overlaps, not the private code, file sizes or
exact import chains. Each section has an index and small React components.
The test host supplies one React instance and JSX runtime for every mode.
Flyrail compiles the JSX, CSS Modules, SVG and Tippy dependency graph.
The native graph has 314 files across all pages, or 566 at double scale.
Both counts exclude the host script.

A fourth mode links each section separately. Only a small adapter to the
host React instance is repeated. The benchmark chooses these boundaries,
not Flyrail. It would be incorrect to apply this shortcut to a module with
state or side effects.

| 50 ms latency, original scale | Cold requests | Cold ms | Lazy ms | Second ms | Third ms | Warm ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Native | 244 | 290.9 | 176.9 | 115.0 | 121.3 | 71.5 |
| Packages only | 187 | 258.8 | 175.6 | 113.2 | 124.6 | 67.6 |
| Automatic | 187 | 257.9 | 176.4 | 112.8 | 125.8 | 68.8 |
| Sections | 6 | 148.8 | 54.6 | 114.7 | 111.6 | 59.4 |

| Double scale | Cold requests | Cold ms, local | Cold ms, 50 ms latency | Lazy ms, 50 ms latency |
| --- | ---: | ---: | ---: | ---: |
| Native | 427 | 295.9 | 402.3 | 185.4 |
| Packages only | 370 | 264.1 | 371.2 | 184.2 |
| Automatic | 370 | 265.4 | 370.0 | 185.3 |
| Sections | 6 | 44.0 | 154.1 | 56.9 |

These are medians of seven rotating rounds in Chromium 161 over local
HTTPS with HTTP/2, 64 concurrent streams, gzip and a 20 Mbps download
limit. Each round starts with an empty cache. All eager modules get
preload hints. The cold request count includes the host script but not the
HTML. Timers end after React commits, not at paint. The lazy timer starts
in the click handler. Builds and Rails request handling are outside the
timer. The browser checks rendered content, scoped styles, icons, tooltip
interaction, lazy loading, warm cache hits and edits across pages.

With the original counts, changing one page component transferred 1,865
compressed body bytes with sections versus 1,697 with packages only.
Changing a shared component transferred 2,814 versus 2,191. These include
HTML. Both modes fetched just one script on the next visit to the second
page. The small repetitive components compress well, so these figures
understate the potential cost of invalidating a large real section.

### Automatic groups with shared imports

The [group linker](../../benchmarks/flyrail/trials/javascript/src/linker/rails/split/group.rs)
now leaves shared dependencies as native imports when they evaluate before
the group's own code. That keeps one JSX runtime across pages and preserves
live bindings. It declines a cut that would move a shared dependency ahead
of earlier effects or split a cycle. Namespace and star imports at the cut
also keep their native boundaries. The caller supplies entries together,
not a list of bundles.

Repeating the same seven rounds at 50 ms latency gave these cold medians:

| Scale | Native ms | Packages only ms | Automatic ms | Sections ms |
| --- | ---: | ---: | ---: | ---: |
| Original | 289.7 | 257.8 | 151.8 | 149.5 |
| Double | 401.7 | 370.6 | 155.6 | 155.8 |

Both automatic builds produced nine files across three pages. Each cold
load fetched seven scripts including the host. Each later page needed
one new script. Opening the panel took one request and 55.1 or 55.9 ms.
A warm visit made no script requests. Both local and shared edits fetched
two scripts. On the original graph those edits transferred 1,897 and
2,847 compressed body bytes respectively, including HTML.

The Rails trial now accepts nested `:global` selector blocks and excludes
test files from implicit template matches. Explicit imports still work.
The local layout and three component entries all stopped at the same
transitive CommonJS dependency. No dependency was replaced. These are
still fixture measurements, not timings of the unchanged application.
