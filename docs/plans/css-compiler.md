# Flyrail's CSS compiler

Proposal for the first part of the [asset compiler](asset-compiler.md). The [first language
trial](#first-language-trial) covers a small part of this design. The question is how little work a
Rails request can do while still giving the browser the right styles.

## Start with a page, not a parser benchmark

A local sample of seven projects contained 1,197 stylesheets, including 860 CSS Modules. The median
source was 522 bytes. The 95th percentile was 3,953 bytes. A text survey found `@mixin` calls in
456 files, `@define-mixin` in 90, `@layer` in 268 and `:has()` in 66. These counts overlap. They
describe the sampled sources, not the assets downloaded by a page. They are not a public benchmark.

Take a Rails form whose Ruby view and React editor both use `form.module.css`. The editor also
imports a calendar, which has its own module. Both modules use a focus mixin from a gem.

| Request or change | Work the compiler should do |
| --- | --- |
| Ruby asks for `@field` | Resolve the form's identity and register its sheet. Compute the name without parsing any CSS. |
| First render with both controls | Read the mixin source once. Apply its body in two scopes. Collect the form once and the calendar once, in order. Offer one stylesheet if safe to combine. |
| Editor opens later | Reuse the form link. Load only the missing calendar styles before evaluating the editor. |
| Change the calendar colour | Read the changed file. Reuse unchanged mixin definitions and class lookups. Reprint the calendar and runs that contain it. |
| Change the shared focus rule | Rebind both uses. Keep the original form and calendar class names. |
| Change an unused mixin above it | Refresh the definition index and any shifted map locations. Do not rebuild both stylesheets just because the file changed. |

The expensive work to avoid is discovering the same dependencies, copying the same bodies and
printing the same CSS for different callers. Today's [JS loader](../../internal/plugin/css.go) starts
a separate build for a module. The [mixin tokenizer](../../internal/css/tokenizer.go) tokenises a
body again when it inserts it. Neither operation should be part of a class lookup.

## What the engine owns

Keep the compiler independently buildable inside Proscenium. Its inputs are a logical stylesheet
root, a versioned source snapshot, the shared resolver and an output policy. It has no knowledge of
Puma, HTML tags, gem installation directories or the order in which Rails workers receive requests.
The Rails adapter supplies app and gem roots. JS and Ruby use the same scope calculation. Neither
reads an internal CSS tree.

The caller can ask for a **scope**, an **ordered plan** or **printed output**. A plan includes
stylesheet occurrences, resources, inputs to recheck, diagnostics and boundaries where two sheets
cannot be combined. Printing adds CSS, a map and a validator. A request for CSS can do all three in
one native call. A Ruby class lookup needs no native call once the logical path is known.

### 1. Read the source once

Keep the original buffer. Scan it according to [CSS Syntax](https://drafts.csswg.org/css-syntax-3/).
Record byte ranges, line breaks and matching delimiters. Decode escaped names for comparison only
when needed. Preserve the spelling of unchanged text. Map normalised line endings back to original
positions. The tokenizer must distinguish comments, quoted strings, escapes, functions, URLs and
bad tokens before any interpretation of `@`, `#` or `.`.

Parse blocks in their actual context. A style block can alternate declarations and nested rules.
A custom property can contain a block. A keyframe selector is not a class selector. Keep one ordered
sequence per block, not separate lists of declarations and children. Preserve [native nesting](https://drafts.csswg.org/css-nesting-1/#mixing).
For `.x { color: red; & { color: blue; } color: green; }`, the final colour must be green.

Keep a short list of the places where output may differ from input: scoped names, mixin calls,
imports, resource references and safe minification edits. Parse selector and value grammars where
a change depends on them. Do not allocate a typed object for every colour, length or function.
Keep unknown syntax intact. If an unknown construct might need a local rewrite the compiler cannot
perform, report the location rather than claiming the rewrite succeeded.

A plain file with no changes can reuse the input bytes. It still needs a scan for dependencies and
boundaries. The [current shortcut](../../internal/css/css.go) skips just a mixin pass. It would not
be a safe way to skip the whole compiler.

### 2. Apply mixins without copying and reparsing text

Store each definition as a range of tokens with its source identity, closing status and last
significant token. On use, enter the range in the caller's block context. The definition's location
answers *where to look for files*. The caller's scope answers *what to name local selectors*.

For example, a gem defines this in `forms/mixins.css`:

```css
@define-mixin focus {
  &:focus-visible { outline: 2px solid var(--focus); }
  & .icon { background-image: url('./focus.svg'); }
}
```

The app uses it in `form.module.css`:

```css
.field {
  @mixin focus from url('@rubygems/ui-gem/forms/mixins.css');
  & :global(.invalid) { color: red; }
}
```

The form owns `field` and `icon`. `invalid` stays global. The image comes from the gem's `forms`
directory, not the app or the final bundle directory. A second use in the calendar gets the
calendar's `icon` with the same image. This base for literal image URLs in a mixin is a proposed
rule. Compare it with the old expanded text before migrating an app. Nested mixin lookups already
use the defining file in [the resolver](../../internal/css/mixins.go).

Keep the existing [mixin rules](../../README.md#css-mixins) and [regression cases](../../test/parse_css_test.go):

* Register local definitions in source order. A later definition cannot fix an earlier failed call.
  For an external definition file, index all root definitions. The last definition of a name wins,
  even when malformed. Do not emit unrelated rules from that file.
* Recognise Proscenium's statement form, including a final call before `}` without `;`. Leave block
  forms of `@mixin` and `@apply` to the browser. The [CSSWG mixin proposal](https://drafts.csswg.org/css-mixins-1/#mixin-rule)
  is experimental. Distinguish the grammar, not just the spelling of the name.
* Detect recursion by the active file and name, not by a global visited set. Allow repeated siblings.
  Charge each use, even a cache hit, against the existing per stylesheet limits of 100,000 expansions,
  4 MiB of inserted definitions and 100 open levels. Refuse subsequent calls after a limit, warn once
  and keep the calls as written. Keep the [warning cap](../../internal/css/parser.go) and count omissions.
* Insert a missing terminator after the last significant declaration token, before trailing comments.
  Do not append one after a complete rule. Never consume the caller's closing brace.
* Leave an unresolved, cyclic or malformed external call in place and warn at the call site. Keep
  the following rules. For a bad token in the root, abandon partial expansion and diagnose the
  original source. Do not concatenate an unterminated comment into another sheet. A resolver failure
  inside the engine remains an error, not a missing definition.

### 3. Bind CSS Modules per occurrence

The [fork's linker](https://github.com/joelmoss/esbuild/blob/9b682755/internal/linker/linker.go#L479-L513)
counts module entries when choosing a scope. This creates a parity risk when precompilation links
more roots than a development request. Instead pass the original CSS root through the entire walk.
The root is a stylesheet, never a JS file, page or output bundle.

| Path to a local name in `base.module.css` | Scope owner |
| --- | --- |
| Ruby or JS requests `base.module.css` | `base.module.css` |
| `form.module.css` imports `base.module.css` | `form.module.css` |
| `calendar.module.css` imports the same base in the same build | `calendar.module.css` |
| `site.css` imports `form.module.css`, which imports the base | `base.module.css` |
| A mixin in the base expands into a local rule in the form | The form's effective scope |

This preserves the [plain root and module root cases](../../test/css_test.go). A plain stylesheet's
own selectors stay global. A module root deliberately combines identical local names from imported
modules. Cache syntax by contents, but never cache the final names by contents alone.

Compute the suffix once per scope from a versioned, canonical public path. For a package, include
its resolved instance when two contexts can select different copies. Use the same path separators,
escaping rules and optional readable suffix on all platforms. Keep the [suffix examples](../../test/css_module_suffixes.json)
and add vectors for complete names across two installation roots. Generate the CSS escaped spelling
from the decoded name. Ruby and JS return the unescaped class string. A path based name survives a
colour edit. Replacing the old absolute path input requires a coordinated cache and naming version
change across [Ruby](../../lib/proscenium/css_module/transformer.rb), JS and CSS.

* Walk selectors, including selector arguments such as `:is()`, `:where()`, `:has()`, `:not()` and
  `:nth-child(... of ...)`. Do not rewrite strings or `[class="field"]`. A functional `:global()` or
  `:local()` changes mode inside its argument only. A bare switch changes the current mode until
  another switch or the end of the rule. Nested rules inherit it. Restore the enclosing mode on exit.
  Check comma lists explicitly against the [selector parser](https://github.com/joelmoss/esbuild/blob/9b682755/internal/css_parser/css_parser_selector.go).
* Scope classes, IDs, keyframes, container names and counter styles with their references. Keep layer
  names, custom properties, fonts and grid names unchanged. Preserve the [fork's name categories](https://github.com/joelmoss/esbuild/blob/9b682755/internal/css_parser/css_parser.go).
  In `animation: 3s none backwards`, `backwards` is the name, not the fill mode. Parse each item
  using the [shorthand grammar](https://drafts.csswg.org/css-animations-1/#propdef-animation).
  Never guess a name hidden in a runtime `var()` value.
* Keep the default JS proxy, including computed keys, inherited properties and symbols. Ruby and
  JS can ask for a name that is absent from the stylesheet. Do not drop a rule because no JS import
  mentions it. `composes` remains outside the [public contract](../../README.md#css-modules).

### 4. Link occurrences, not files

Treat a JS import of a stylesheet as a request for that root. Treat a CSS `@import` as an occurrence
at a particular position. They are different operations. For `@import 'a.css'; @import 'b.css';
@import 'a.css';`, the second `a.css` can change the winner. Resolve and parse it once, but preserve
both occurrences. If the rules have equal specificity and no layers, the last rule wins. If `a`
and `b` instead declare different named layers, the first `a` establishes the order and `b` wins
for normal declarations. Neither keeping the first nor keeping the last copy always works.

Cut a cycle only when the resolved URL is already on the active import path. This is our policy,
not a settled [CSSWG rule](https://github.com/w3c/csswg-drafts/issues/9171). A global visited set
would also suppress legitimate sibling imports. Do not cache a cycle's expansion across roots.

Follow [CSS Cascade](https://drafts.csswg.org/css-cascade-5/#at-import). Start by inlining only
unconditional local imports whose placement and resource bases can be preserved. Keep a qualified
import as an import with a rewritten URL when equivalence is uncertain. Preserve anonymous layers,
layer order statements, `supports()` and media conditions. If inlining an earlier import would put
rules before a surviving import, retain the earlier import too. Never move the surviving one up.
A retained module import must point to an output with the correct effective scope, not necessarily
its standalone URL. Keep namespace boundaries and external imports intact.

Do not preload every import. The [conditional import rules](https://drafts.csswg.org/css-cascade-5/#conditional-import)
forbid fetching a sheet through a false `supports()` condition. A false media query can change
while the page is open. Neither establishes the conditional layer while false. Flattening an
unconditional import also removes its `CSSImportRule`. The contract for combined output is matching
style and loading behaviour, not matching the browser's list of individual rules and sheets.

#### Resource URLs

Track each literal URL with its source and resolution context. Keep query strings and fragments.
Respect [relative URL bases](https://drafts.csswg.org/css-values-4/#relative-urls). Leave `data:`,
empty URLs and references like `url(#mask)` alone. Check quoted URLs, escaped URLs, font sources
and `image-set()` strings. A namespace URI is not a file reference.

A relative path in an [unregistered custom property](https://drafts.csswg.org/css-variables-1/#syntax)
can resolve where the property is used. Two consumers in different directories can therefore mean
two different images. A [registered URL property](https://drafts.css-houdini.org/css-properties-values-api/#calculation-of-computed-values)
can resolve at the declaration instead. Preserve custom property values verbatim. If moving a sheet
would make a relative path ambiguous, fail with the source location and suggest an absolute URL,
or a root relative path when the asset origin is unchanged. Never silently pick a directory.

Use the [entry delivery rules](asset-compiler.md#fewer-requests-without-a-bundle-configuration) for
ordered runs and partial overlaps. Make a run addressable from its root and position, without a
worker local handle. Give retained imports the same property. The normal form plus calendar case
needs one combined CSS request, not a request per selector or a generated JS file per class.
Count retained imports and overlap fallbacks in the actual browser waterfall.

### 5. Print once and keep the origin of every edit

Copy unchanged spans directly to the output. Stream generated names, expanded body ranges and URL
edits into the same writer. Track the original file and range plus the mixin call chain. A map should
lead to the definition for an expanded declaration. A diagnostic should also name the call site.
Use byte offsets internally and convert to the [source map column units](https://tc39.es/ecma426/)
when writing mappings. Test non ASCII input and a supplementary character before an edit.

Production may remove whitespace only where the grammar permits it. Respect the [serialization
rules](https://drafts.csswg.org/css-syntax-3/#serialization). Removing the comment from `1/**/px`
can create a dimension. Removing the space in `.field .icon` changes the selector. Keep significant
spaces around `+` and `-` in `calc()`. Do not reorder fallback declarations, merge distant rules,
lower native nesting or discard a selector based on an incomplete list of consumers.

## What survives an edit

Keep the source revision separate from three results: the definitions a caller actually used, the
bound output and the map. Record failed lookups as dependencies. Cache resolution by importer,
specifier, kind and package context. A changed file must refresh its index. Compare the selected
body and all nested dependencies before reusing an expansion. A moved body can invalidate only the
map. If maps embed source text, a change anywhere in that source changes the map too. Recompute
validators and any URLs that depend on those bytes.

Do not cache an expansion that depends on which definitions are currently open, which local
bindings are visible or how close the caller is to its expansion limit. Reuse the token range
instead. Bound retained memory by bytes. Do not hold a large source buffer indefinitely just to
keep a small definition. On a cold worker the snapshot and URL must suffice to recreate the result.

## How to compare Go, Rust and Blood

Use one public corpus of original examples and existing Proscenium fixtures. Keep private source
out of the corpus. Match the size distribution above and publish an ordered list of inputs and
edits. Use the same compiler interface, output settings, dependency tree and cache budget. Allow
idiomatic storage and allocation in each language. Compare against the existing fork on complete
workloads, not its mixin pass against a complete replacement.

| Trial | Required result before comparing speed |
| --- | --- |
| Form, calendar and gem mixin | Ruby, the JS proxy and browser selectors agree. The image loads from the gem. The element has its focus style on first render. |
| One root, both roots, reverse order, then a plain CSS root | Each occurrence has the scope in the table. A static and lazy import share the same JS namespace. |
| Repeated imports, a cycle, two layers and a media change | Computed styles match the equivalent native sheets. No false deduplication or unbounded expansion. |
| Missing definition, malformed save, recovery and each limit | Warnings point to the right source. Later rules survive. Cache hits cannot bypass limits. |
| Cold render, unchanged request, colour edit, shared mixin edit, unused definition edit | Compare the work counts in the first table. Check maps and validators, including a request on a different worker. |
| Simultaneous lazy mounts, delayed first response, then a failed sheet | Registration order survives network reversal. No premature layout read, hung promise or false success. |

Measure three boundaries separately: in memory compilation, a cold or warm Rails request through
the native library, and browser time until the component has its final styles. Count files opened,
bytes validated, resolutions, tokenised bytes, expansions, output bytes, requests and retained
memory. Report distributions across repeated runs and worker counts. Follow the [measurement
protocol](asset-engine-options.md#fair-measurements), including the cost of validating warm inputs.

For Go, isolate allocations, collection pauses and threads retained after a burst. For Rust, measure
how long borrowed source ranges keep buffers alive and what crosses the native boundary by copy.
For Blood, establish that the toolchain can build and load the library on the supported hosts before
investing in parser optimisation. The [earlier Blood research](asset-engine-options.md#option-3-blood)
is not evidence of CSS performance.

Apply the same [platform checks](asset-engine-options.md#packaging) to all three, including concurrent
calls, worker fork and clean exit. Report an unavailable platform as a failed shipping requirement,
not a performance result. Choose on end to end latency, correctness and maintenance cost. No speedup
is assumed.

## First language trial

**Try Rust for the next experiment. Keep Go as the comparison.** Rust compiled the sheets fastest
and added no resident threads in the measured worker. The difference between Rust and Go for one
small sheet was a fraction of a microsecond. It did not translate into a clear page load advantage.
Blood produced the smallest library and worked through Ruby, including on several threads. It did
not beat Rust on the three nonempty inputs.

The [stylesheet delivery trial](#automatic-stylesheet-delivery) compares separate sheets with one
ordered response. It keeps the compiler, Rails middleware, validation and source map policy the same.

### What ran

The [Go](../../benchmarks/flyrail/trials/go/main.go),
[Rust](../../benchmarks/flyrail/trials/rust/lib.rs) and
[Blood](../../benchmarks/flyrail/trials/blood/flyrail.blood) implementations use no parser library.
Each scans statements, identifies selector ranges, scopes local classes, unwraps `:global(...)`
and recursively expands mixins from one supplied file. They preserve native nesting, comments,
spacing and the rest of the source. They copy unchanged ranges directly into a caller supplied
buffer. They look up each mixin by scanning its definition file. None retains a syntax tree.

The [Ruby checks](../../benchmarks/flyrail/trials/measure.rb) compare exact output on small
examples, then compare the digest of all three outputs on the same collection of modules, including
the React board. They check short buffers, malformed input, missing and cyclic mixins, a limit of
32 open calls and a limit of 4,096 expansions. Four Ruby threads also compile the same source with
different class names. Each measured worker forks **before** loading the library, never after.

The [Rails trial](../../benchmarks/flyrail/trials/sheets.rb) handles the roster's 13 stylesheet
URLs inside the Puma process. There is no asset build at boot, watcher or compiler service. The
adapter knows the two dependencies in advance. It reads the source and its mixin file on every
request, compares their bytes with the last successful inputs and recompiles a whole sheet only on
a miss. This tests incremental work across files, not incremental parsing within one file. A change
to an unused definition in the same file would still cause a miss.

[Chromium](../../benchmarks/flyrail/app/roster/check.mjs) checks the twelve distinct button
classes, computed radius, green heading from a gem mixin, slot count and filter. The existing
Proscenium compiler still builds JavaScript, including the class lookup for the session module.
The new compilers do not resolve imports, bundle JavaScript or implement the full CSS Modules
grammar, source maps, diagnostics, validators or production publication.

### Results

Six samples per implementation on one Apple M5 Pro, Darwin 27.3 arm64, Ruby 3.4.12 with YJIT,
Rails 8.1.4.1, Puma 8.1.2 and Chromium 161. The [driver](../../benchmarks/flyrail/trials/run.mjs)
rotated the three candidates. These are medians, not estimates for other machines.

| Time per sheet, microseconds | Go 1.27.5 | Rust 1.100.1 | Blood 0.0.23 |
| --- | ---: | ---: | ---: |
| Empty input, native call | 0.054 | 0.008 | 0.014 |
| Slot, 427 bytes, native | 0.939 | 0.658 | 0.866 |
| Card, 622 bytes, native | 1.158 | 0.859 | 1.058 |
| Six copies of Card, 3,732 bytes, native | 6.560 | 5.142 | 6.474 |
| Card, Ruby FFI with buffers ready | 1.582 | 1.272 | 1.464 |
| Card, Ruby FFI returning a Ruby string | 1.953 | 1.626 | 1.849 |

Each sample is the mean of 2,000 calls. The [native loop](../../benchmarks/flyrail/trials/repeat.c)
calls the exported function, so it includes the C ABI and any runtime entry cost. The [Ruby
adapter](../../benchmarks/flyrail/trials/native.rb) releases the GVL, borrows frozen input strings
and copies the result. The full call allocated three Ruby objects per sheet. The prepared call
allocated fewer than 0.01 per sheet. Separate probes during development counted zero native heap
allocations for representative mixin transforms using Go's `AllocsPerRun`, a Rust counting
allocator and Blood's `std.perf.heap_allocs()`. These probes did not measure runtime startup,
thread setup or every error path.

| Cost in a fresh Ruby worker | Go | Rust | Blood |
| --- | ---: | ---: | ---: |
| Load and compile first slot, ms | 0.929 | 0.547 | 0.468 |
| Increase in resident memory after first slot, KiB | 3,712 | 992 | 968 |
| Increase after all timed batches, KiB | 16,328 | 13,600 | 13,584 |
| Extra threads after batches | 6 | 0 | 0 |
| Shared library, bytes | 1,213,826 | 318,672 | 118,296 |
| Compiler source lines, including comments | 466 | 384 | 312 |

Resident memory covers the whole Ruby process after collection, not just the compiler heap. The
measurements precede the parallel check. The line counts exclude the common driver and Blood's
package manifest. They describe these implementations, not the complexity of maintaining a complete
compiler. Go and Rust use unsafe code to borrow the caller's buffers. Blood exposes checked slices
[directly through its C ABI](https://github.com/anomalyco/blood/blob/v0.0.23/docs/guide/ffi.md).

| Roster, milliseconds | Go | Rust | Blood | Current Proscenium |
| --- | ---: | ---: | ---: | ---: |
| First navigation, fresh worker | 92.05 | 91.05 | 91.70 | 146.50 |
| Second navigation, fresh browser cache | 55.60 | 55.35 | 56.20 | 70.95 |
| Fetch all sheets unchanged, 0 compiles | 3.86 | 4.06 | 4.65 | Not measured |
| Fetch all after one edit, 1 compile | 2.37 | 2.13 | 2.31 | Not measured |
| Fetch all after shared edit, 12 compiles | 2.06 | 2.04 | 1.95 | Not measured |

Navigation ends at the page's `ready` mark. The ranges overlap: first loads took 88.8 to 93.7 ms
in Go, 89.8 to 94.3 ms in Rust and 90.2 to 102.6 ms in Blood. All made 14 resource requests.
The edit rows are separate groups of 13 concurrent HTTP requests in a fixed order, with the first
group opening connections. The driver checks which files missed and checks the changed bytes.
The first group's longer time does not mean that rebuilding is cheaper than a cache hit.

**This is not a speedup over esbuild.** The trial serves CSS before the normal middleware stack,
uses fixed dependencies and returns less data. The current engine has more work to do. The control
shows the size of the opportunity on this page, not how much of it comes from parsing.

### Reproduce

Use the [Flyrail benchmark](../../benchmarks/flyrail/run.mjs) dependencies plus a C compiler, Go,
`rustc` and Blood. Set `BLOOD` to the compiler path if it is not `~/.blood/bin/blood`. From the
repository root, with the bundle installed:

```sh
GOWORK=off bundle exec rake compile:local
pnpm --dir benchmarks/flyrail install --frozen-lockfile
pnpm --dir benchmarks/flyrail exec playwright install chromium
bundle exec ruby bench.rb flyrail --trials --samples 6 --json tmp/flyrail-trials.json
```

Use a new JSON filename for each run. The driver builds shared libraries in a temporary directory
and removes it afterwards. Only macOS arm64 passed this trial here. Linux and Windows loading,
threading and shutdown remain unverified. The driver uses Unix `fork` and does not run on Windows.
Blood's [target table](https://github.com/anomalyco/blood/blob/v0.0.23/docs/targets.md) lists
Windows MSVC as experimental and no shared library for musl. A compiler target is not evidence that
the packaged library works in Ruby. None of the three has passed the shipping checks above.

## Automatic stylesheet delivery

Combine small sheets that belong together on the initial page. Keep a compiled fragment for each
module, and fetch only missing styles when a lazy component opens. The roster benefited most. A
single edit also showed the cost of a large group. The server rebuilt one fragment in both modes,
but the browser had to download the entire combined response.

### Results

The [driver](../../benchmarks/flyrail/trials/aggregate.mjs) alternated the order for six pairs on
the same Mac as the language trial. Both modes used Rust, Puma on localhost and headless Chromium.
Each page started in its own Rails worker. The second navigation used that worker again but had an
empty browser cache. Times are medians from navigation start to the page's `ready` mark.

| Page | Initial stylesheet requests, separate | Combined | Separate, ms | Combined, ms |
| --- | ---: | ---: | ---: | ---: |
| Roster, first navigation | 13 | 1 | 96.80 | 85.85 |
| Roster, second navigation | 13 | 1 | 30.25 | 19.60 |
| React board, first navigation | 5 | 1 | 122.05 | 119.20 |
| React board, second navigation | 5 | 1 | 70.65 | 65.10 |

On the second roster navigation, the median time to receive the HTML fell from 11.35 to 6.80 ms.
The last eager stylesheet arrived at 20.50 and 12.65 ms respectively. Generating fewer Rails tags
contributed to the difference before the first stylesheet request. The first separate roster run
took 311.30 ms, so the median is more informative than the maximum here.

The board's first navigation ranges overlapped. Opening the panel still required one additional
stylesheet in both modes. Median time from click to first mount on that navigation was 8.25 ms
separate and 10.25 ms combined. An earlier run reused the roster worker for the board. The second
board navigation then took 66.55 ms separate and 90.25 ms combined. Most of that difference was
already present at HTML receipt. The results depend on worker history. They do not establish a
general React speedup.

The driver also revalidated every roster link with `If-None-Match` after warming the connections.
Times cover all concurrent requests in a round. Bytes are uncompressed response bodies, excluding
headers. Both modes rebuilt the same files.

| Change | Files compiled | Separate, ms | Combined, ms | Separate bytes | Combined bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| None | 0 | 3.36 | 0.69 | 0 | 0 |
| One button width | 1 | 2.01 | 1.36 | 488 | 6,166 |
| Shared mixin radius | 12 | 2.41 | 1.55 | 5,914 | 6,178 |

### What the experiment proves

The [Rails adapter](../../benchmarks/flyrail/trials/delivery.rb) walks the view's registrations
in order. It expands static JS imports at the script's position and keeps the first registration of
each module. No one specifies a bundle. Both modes use the same class names and content checks.
The combined mode joins adjacent modules from one directory in that order. It reads each shared
definition file once per response. ETags cover the actual bytes.

The URL contains the ordered module names. A fresh worker in a different installation directory
returned identical CSS without first rendering HTML or sharing a cache. Only the trial uses paths
relative to the application for the class digest. The driver also compares the combined roster
with all separate responses in order. Equal specificity rules in each temporary sheet expose the
winner in Chromium. The board checks layer priority, compact mode and the shared mixin.

The [loader](../../benchmarks/flyrail/trials/loader.js) recognises that the eager board already
covers Badge. It waits for the Details stylesheet before evaluating the lazy import. The browser
checks the panel's first mounted style and holds the response back in a separate check. The panel
stays unmounted while the response is blocked. Reopening it adds no duplicate link. After a shared
edit the card, toolbar and panel all show the new radius.

This is a development experiment, not a production bundler. It recognises the fixtures' explicit
local JS imports and default CSS bindings. Proscenium still builds JS on demand from temporary
sources with style injection removed. The trial defers CSS and component evaluation, not the
download of a separate JS chunk. It does not handle arbitrary CSS imports, different link options,
conflicting registrations or long group URLs. It uses neither CSS source maps nor an asset server
outside Rails. Test larger groups, real network latency and partial overlaps before choosing a
group size or a production publication strategy.

Use the setup above with Rust and the existing Proscenium library. Blood is not needed for this run.

```sh
bundle exec ruby bench.rb flyrail --aggregate --samples 6 --json tmp/flyrail-aggregate.json
```

## Adaptive stylesheet groups

The [scale trial](../../benchmarks/flyrail/trials/scale.rb) compares three ways to serve the same
CSS. One gives each module a link. One combines the page into a single sheet. The third finds
groups from the order of the modules on each page, their source sizes and their mixin dependencies.
Nobody chooses the members of a bundle.

The [grouping rule](../../benchmarks/flyrail/trials/grouping.rb) keeps two neighbours together
only if they always appear next to each other in that order. If two pages share a header and
footer but differ in the middle, each shared section can keep its own URL. Within a section, start
a new group before the next module would take it above 32 KiB of source. Prefer a break at a
change of mixin file once a group reaches 16 KiB. Never split one module or move rules. These
thresholds are candidates for measurement, not defaults for an application.

The synthetic pages use the workshop control and React card styles in a Rails list. About one
module in sixteen has five extra variants. Both pages share the first 40% and last 20% of their
modules. A separate mixin file affects the first 20%. The fixture supplies both entry lists and
their dependency paths. The trial does not discover other pages from live Rails traffic. It reads
sizes while planning a response and compiles CSS only on request.

The [browser driver](../../benchmarks/flyrail/trials/adaptive.mjs) keeps one Chromium cache for
six navigations per worker. It opens A, opens B, returns to A, edits a small shared control on A,
edits the shared mixin on A and revisits B. Each visit checks the order of every module in the
browser, its computed styles and the winning global rule. The driver checks the actual HTTP
statuses and counts compilations separately from response bodies. A 304 saves bytes but still
costs a round trip. All three modes use the same Rust compiler and ETag validation.

```sh
bundle exec ruby bench.rb flyrail --adaptive --samples 3 --modules 100,250,500 \
  --latency 20 --mbps 10 --json tmp/flyrail-adaptive.json
```

The latency is Chromium's simulated minimum delay in milliseconds. The bandwidth is the download
limit in megabits per second. Set both to zero to use unthrottled loopback. The driver rotates the
order of the three modes and starts each with a fresh Rails worker and browser context. Times run
from navigation start through the load event, including HTML. The earlier roster trial used the
application's `ready` mark, so its times are not directly comparable.

### Results with 60% overlap

Adaptive groups took less time over the six visits at all three sizes. Each time below is the
median of three complete sequences on the same Mac as the earlier trials, with 20 ms simulated
latency and a 10 Mbps download limit. The browser made one request per group on each visit.

| Modules per page | Separate, ms | One sheet, ms | Adaptive, ms | Adaptive groups per page |
| ---: | ---: | ---: | ---: | ---: |
| 100 | 2,920 | 752 | 521 | 4 |
| 250 | 6,895 | 1,306 | 789 | 8 |
| 500 | 11,827 | 2,328 | 1,203 | 14 |

At 500 modules the first load took the same time with one sheet and 14 groups. On the next page,
Chromium reused nine of the groups and downloaded five. On an unchanged return, one sheet won
because it needed only one validation. All three modes recompiled the same modules on each visit.

| Visit at 500 modules | Compiled | One sheet, ms | Adaptive, ms | One sheet, CSS bytes | Adaptive, CSS bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| First load of A | 500 | 498.1 | 498.1 | 472,943 | 472,930 |
| Open B | 200 | 442.7 | 244.5 | 472,941 | 186,391 |
| Return to A | 0 | 58.8 | 100.9 | 0 | 0 |
| Edit one module on A | 1 | 436.3 | 107.6 | 472,943 | 39,214 |
| Edit a shared mixin on A | 100 | 435.9 | 150.0 | 472,943 | 96,234 |
| Revisit B | 0 | 460.9 | 101.4 | 472,941 | 0 |

The per visit times are medians, so they need not sum to the median total. Bytes count CSS bodies
without headers or compression. Over the sequence separate links used 755,307 bytes, adaptive groups
794,769 and one sheet per page 2,364,711. The changed module alone was 530 bytes. The 32 KiB target
applies to source, not output. Scoping and expansion made its group larger.

Use adaptive groups as the next comparison for large entries, not as a universal default. The
trial favours reuse because it has long shared runs, two edits and uncompressed CSS. It measures
Puma over local HTTP with browser throttling, not production delivery over HTTP/2 with immutable
URLs. It does not establish an optimal group size. The [next trial](#grouping-one-page-at-a-time)
tests whether a worker can recover the benefit without discovering other pages first.

## Grouping one page at a time

The [local rule](../../benchmarks/flyrail/trials/local_grouping.rb) takes only the ordered public
paths on the current page. It never reads another entry, stats a file or remembers an earlier
request. The rule runs after the Rails view registers its modules. The benchmark still generates
the fixture files up front, but it does not precompile them.

Within each directory, slide a window of 32 consecutive modules along the list. Rank each path
by the first eight bytes of its SHA256 digest. Start a group before the lowest ranked path in each
window, keeping the first in a tie. Keep a boundary only once. A run of 32 modules or fewer stays
together. The number 32 limits modules, not bytes.

For example, adding a toolbar at the start of a page shifts every subsequent position. A rule that
starts a new group every 32 positions can then change every URL. A window wholly inside an unchanged
section still contains the same paths and chooses the same boundary. Two such boundaries can
preserve an entire group. Sharing a few isolated modules does not guarantee any shared response.

### Comparison

The [driver](../../benchmarks/flyrail/trials/adaptive.mjs) compares one sheet per page, the
previous rule with both pages known, and the local rule. It navigates A, B, A, B without edits,
using one Chromium cache. Each sequence starts in a new worker and browser context. The three
[layouts](../../benchmarks/flyrail/trials/scale.rb) use the same module templates:

* Shared ends. The first 40% and last 20% of the two lists match.
* Shifted. Only the last 20% of A is shared. It appears in the middle of B.
* Interleaved. Three modules out of every five match. The other two differ. Mixin consumers
  are also spread through the list rather than confined to the beginning.

```sh
bundle exec ruby bench.rb flyrail --page-local --samples 3 --modules 100,250,500 \
  --latency 20 --mbps 10 --json tmp/flyrail-local.json
```

The separate worker check is outside the timings. After the four navigations, stop Rails and
start a new process on the same port under a different installation path. Keep the browser open.
Visit B first, then A. The server must compile from an empty cache, but every stylesheet URL must
match and every response must validate the previous worker's ETag with HTTP 304. Finally edit one
control and a mixin, then visit B again. Check the module order, computed styles and number of
rebuilds, including any consumers of the changed mixin present only on B.

### Results without edits

The local rule reproduced the same groups on all nine worker replacements. In each case Chromium
received 304s for every stylesheet on both pages, despite the new installation path and the reversed
request order. The checks after the edits also passed. Stable URLs did not require sharing a cache
or enumerating pages at boot.

The table shows median total milliseconds for four navigations over three runs at 20 ms latency
and 10 Mbps. The worker replacements and edits are outside those totals. The column headed "Both
pages known" uses the earlier size and dependency rule. It is a comparison of policies, not a
measurement of page discovery cost. That rule gets the two entry lists before timing starts.

| Modules | Layout | One sheet | Both pages known | Current page only |
| ---: | --- | ---: | ---: | ---: |
| 100 | Shared ends | 380.2 | 344.3 | 389.2 |
| 100 | Shifted | 373.7 | 376.9 | 396.0 |
| 100 | Interleaved | 374.8 | 834.0 | 400.5 |
| 250 | Shared ends | 608.8 | 563.3 | 609.1 |
| 250 | Shifted | 604.5 | 633.7 | 683.1 |
| 250 | Interleaved | 612.6 | 1,803.9 | 705.9 |
| 500 | Shared ends | 1,044.0 | 929.1 | 1,062.5 |
| 500 | Shifted | 1,057.9 | 1,084.7 | 1,199.8 |
| 500 | Interleaved | 1,044.1 | 3,485.1 | 1,261.0 |

The length of each shared section mattered more than the percentage of shared modules alone.
On the first visit to B with 500 modules, the local rule reused 15 of 27 groups with shared ends.
It reused 3 of 28 when the shared section moved and none of 29 when the modules were interleaved.
With interleaving, the earlier rule made 200 requests per page to keep the short shared runs
separate. That cost more than downloading the same CSS again.

With shared ends, the local rule cut the CSS body on the first visit to B from 472,941 to 207,291
bytes. That navigation took about 286 ms instead of 442 ms. But on the next two visits the
browser still had to validate 25 and 27 links. Neither visit needed CSS body bytes. Both were
slower than validating one sheet.

Keep the local rule as a way to find reusable boundaries, not as the default delivery policy.
One sheet had a lower median than the local rule in every sequence without edits. The trials used
different group counts and uncompressed CSS on Puma, not immutable assets over HTTP/2. Next test
whether versioned URLs can avoid validation round trips. Include the cost of reading the current
page's inputs before sending HTML, and check that an edit between HTML and CSS requests cannot
put new bytes under an old URL. Do not require a site scan or a development build.

## Versioning CSS while Rails renders HTML

Can the browser reuse unchanged groups without asking Rails, and does that save more time than
Rails spends finding their versions? This [experiment](../../benchmarks/flyrail/trials/adaptive.mjs)
tests one sheet and the same groups as the previous trial. Each gets two cache policies:

* The existing ETag policy sends `no-cache`. Rails checks each request and can return a 304.
* The versioned policy appends `?v=` and a digest to the URL. Successful responses send
  `private, max-age=31536000, immutable`. A fresh browser entry needs no validation on an
  ordinary visit. This is not a test of forced reloads or shared CDN caching. See
  [RFC 8246, section 2](https://www.rfc-editor.org/rfc/rfc8246#section-2) and
  [RFC 9111, section 5.2.2](https://www.rfc-editor.org/rfc/rfc9111#section-5.2.2).

[Scale](../../benchmarks/flyrail/trials/scale.rb) reads the current page's module sources and
the mixin definitions they use. It reads each definition file once per render. The fixture
supplies the dependency map. This does not measure discovery of arbitrary imports.
[Versions](../../benchmarks/flyrail/trials/versions.rb) hashes the ordered public paths and
lengths and bytes of those inputs. It includes the compiler binary digest, computed once at
worker startup, and a format version for the class naming and joining rules. No module needs
compiling to render the links. Change any input to a group and only links for groups containing
that input need to change.

### An edit after HTML, before CSS

Each worker holds the source inputs from the last two renders. A matching request compiles from
those inputs rather than reopening the files. This costs memory proportional to the two pages.
It does not make a set of filesystem reads atomic.

The browser check pauses all stylesheet requests after receiving HTML, changes both a control
and a mixin, then releases the requests. The pending page must still show the original width
and radius. The next navigation must show both changes. This check runs outside the timed
sequence because intercepting requests disables Chromium's cache.

A worker without the snapshot reads the files, checks the digest and compiles from the very
bytes it checked. A replacement worker tests this before rendering any HTML. If the files no
longer match, the worker returns an empty `409` with `no-store`. This protects the cache but
can leave a page without styles until it reloads. Keeping two renders is an experiment, not a
guarantee that an older page will still work across workers or deployments.

### Measurement

The first four visits are A, B, A, B. Then edit one module on A and load A, edit the mixin
and load A, and finally return to B. The first four visits and all seven visits are separate
comparisons. The [driver](../../benchmarks/flyrail/run.mjs) rotates the four policies so each
runs first once. Each sequence starts with a fresh worker and browser context.

```sh
bundle exec ruby bench.rb flyrail --versioned --samples 4 --modules 100,500 \
  --latency 20 --mbps 10 --json tmp/flyrail-versions.json
bundle exec ruby bench.rb flyrail --versioned --samples 4 --modules 500 \
  --latency 0 --mbps 0 --json tmp/flyrail-versions-local.json
```

Count CSS responses on the wire, not stylesheet elements. Check the actual rule order, the
winning global declaration, each module's computed style and the number of modules compiled.
Measure link construction inside Rails with [Server Timing](https://www.w3.org/TR/server-timing/).
This includes grouping and, where applicable, reading and hashing inputs and saving snapshots.
It excludes registering modules and rendering the tags. Browser load times include all of it.

### Versioned results

Each cell shows the median total milliseconds for **four visits without edits / all seven visits**
over four runs. The fixtures and layout names are the same as in the previous experiment.

With 20 ms simulated latency and 10 Mbps:

| Modules | Layout | One, ETag | Groups, ETag | One, versioned | Groups, versioned |
| ---: | --- | ---: | ---: | ---: | ---: |
| 100 | Shared ends | 383.1 / 771.7 | 388.7 / 615.2 | 338.2 / 729.2 | 328.7 / 502.8 |
| 100 | Shifted | 376.4 / 689.4 | 404.3 / 611.0 | 347.0 / 640.4 | 362.4 / 535.2 |
| 100 | Interleaved | 382.5 / 770.8 | 403.8 / 742.1 | 338.4 / 732.8 | 359.5 / 688.1 |
| 500 | Shared ends | 1048.8 / 2380.8 | 1059.3 / 1565.7 | 1088.9 / 2453.8 | 908.6 / 1243.7 |
| 500 | Shifted | 1061.8 / 2014.4 | 1204.2 / 1712.0 | 1088.2 / 2073.9 | 1094.6 / 1430.9 |
| 500 | Interleaved | 1049.3 / 2379.6 | 1260.6 / 2314.5 | 1074.5 / 2434.0 | 1133.9 / 2170.8 |

On localhost without throttling:

| Modules | Layout | One, ETag | Groups, ETag | One, versioned | Groups, versioned |
| ---: | --- | ---: | ---: | ---: | ---: |
| 500 | Shared ends | 231.9 / 366.5 | 283.6 / 421.4 | 224.3 / 363.0 | 271.1 / 401.1 |
| 500 | Shifted | 246.7 / 377.3 | 306.6 / 446.8 | 243.4 / 380.8 | 287.3 / 423.4 |
| 500 | Interleaved | 232.2 / 374.7 | 286.0 / 440.1 | 227.6 / 368.3 | 278.5 / 413.0 |

Neither versioned policy made a CSS request on either unchanged return. A single module edit
fetched one stylesheet in every versioned case. At 500 modules this meant 28,420 bytes for a
group instead of 472,943 bytes for the page. A mixin edit affected 6 of 25 groups with shared
ends but 24 of 25 when its consumers were interleaved. All 18 replacement worker checks passed,
including the paused requests, missing snapshots and eviction.

Versioning moved work into HTML rendering. Across the first four visits of all three layouts
and four runs on localhost, median link construction at 500 modules rose from 0.40 to 10.06 ms
for one sheet and from 0.92 to 11.11 ms for groups. For groups the median time until Chromium
received the full HTML rose from 28.75 to 38.95 ms. These measurements include reading every
module on every render, not just calculating a digest.

Use one sheet with ETags as the development baseline. On localhost one sheet beat groups
in all three layouts. The differences between the two cache policies for one sheet were small,
and ETags do not need a source snapshot to serve an older link. With network limits, versioned
groups won all six sequences with edits but only two of the six without edits. That is a reason
to keep testing them, not to choose a different compiler or cascade for production.

Next compare the cost of obtaining the same versions from Rails file change notifications
against reading every source on every render. Include missed changes, a worker with no prior
requests and a save during a render. The production question is different: with precompilation,
a manifest can supply versions and retained files can serve older links. This trial measured
neither that setup nor compressed HTTP/2 delivery.

## Reusing module digests across renders

Can we skip reading unchanged files without trusting a notification that might not arrive?
This trial keeps the same two delivery options and the same seven visits. The browser uses
versioned URLs throughout. One worker reads all the inputs on each visit. Another caches
the source bytes and module digests. Neither needs another process or a development build.

### Which files changed?

Rails 8.1.4.1 [defaults to ActiveSupport::FileUpdateChecker](https://github.com/rails/rails/blob/v8.1.4.1/railties/lib/rails/application/configuration.rb#L62).
Its [polling check](https://github.com/rails/rails/blob/v8.1.4.1/activesupport/lib/active_support/file_update_checker.rb)
compares the file count and the newest modification time. A callback means something changed,
not which path changed. The optional [evented checker](https://github.com/rails/rails/blob/v8.1.4.1/activesupport/lib/active_support/evented_file_update_checker.rb)
also exposes a flag. It needs `listen`, which is not in the benchmark bundle.

The [probe](../../benchmarks/flyrail/trials/invalidation.rb) watches 500 modules and one mixin
with the real polling checker. An ordinary save advanced the newest timestamp and triggered
a callback. Two further saves did not. One rewrote a module in place. The other replaced the
mixin by renaming a new file over it. Both preserved size and restored the original modification
time. These are missed changes in the polling checker, not a simulation of native OS events.

The [input cache](../../benchmarks/flyrail/trials/input_cache.rb) therefore checks each file the
page needs. It compares device, inode, size, modification time and change time. It reuses a
module digest only while both the source and its mixin still have the same cached bytes.
It reads a changed mixin once, then updates its consumers as they appear. The fixture still
supplies each module's mixin path. The trial does not discover new import edges.

The worker checks the metadata again before publishing the snapshot. In the concurrency probe
the main thread changes a module and its mixin after the rendering thread has captured its
first module. The second pass detects the change and the render starts over. After three
unstable attempts the trial raises rather than returning a version it could not verify.
This check caught both missed saves and the concurrent edit on the test machine. It cannot
distinguish two revisions with identical metadata or promise atomic reads across files.

### Comparison with full reads

Both paths now use [version 2](../../benchmarks/flyrail/trials/versions.rb) of the URL format.
Hash each module with its public path and definitions, then hash the ordered module digests
with the compiler and format version. The earlier results used one digest over the raw inputs
at commit `0ec9edfbbe`. Rerun the full read control alongside the cache rather than subtracting
the earlier timings. The cached path also retains resolved file names, so a saving is not solely
the cost of hashing.

The [driver](../../benchmarks/flyrail/trials/adaptive.mjs) requires both workers to produce
identical URLs for every visit, including each edit. It measures the Rails link generation
time separately from the full navigation. It also checks the number of file reads and module
digests, then repeats the replacement worker and delayed CSS request checks.

```sh
bundle exec ruby bench.rb flyrail --incremental --samples 4 --modules 100,500 \
  --latency 0 --mbps 0 --json tmp/flyrail-incremental.json
bundle exec ruby bench.rb flyrail --incremental --samples 4 --modules 500 \
  --latency 20 --mbps 10 --json tmp/flyrail-incremental-network.json
```

### Incremental results on localhost

All times are medians in milliseconds on macOS arm64. The first four timing columns measure
only link construction in Rails. The last two measure full browser loads. Each row pools three
layouts and four runs per layout. The unchanged columns cover both return visits per run.
The last column takes the median of the seven visit totals, not a sum of medians.

| Modules | Sheets | Inputs | Cold | Unchanged | Module edit | Mixin edit | Unchanged load | Seven loads |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | One | Full | 3.33 | 2.30 | 2.34 | 2.40 | 13.95 | 196.0 |
| 100 | Groups | Full | 4.27 | 2.68 | 2.30 | 3.68 | 29.00 | 195.4 |
| 100 | One | Cached | 5.28 | 0.62 | 0.83 | 0.71 | 11.15 | 177.5 |
| 100 | Groups | Cached | 6.15 | 0.66 | 0.92 | 2.06 | 25.90 | 195.5 |
| 500 | One | Full | 13.06 | 11.30 | 12.16 | 11.01 | 40.90 | 439.4 |
| 500 | Groups | Full | 14.11 | 11.48 | 11.27 | 11.31 | 44.60 | 476.5 |
| 500 | One | Cached | 14.81 | 3.09 | 3.21 | 3.38 | 35.50 | 400.2 |
| 500 | Groups | Cached | 16.79 | 3.42 | 3.51 | 4.04 | 33.15 | 453.0 |

Caching made the first render more expensive. After that, at 500 modules with one sheet,
it cut unchanged link construction by 73%. The browser saved less: the median unchanged
load fell by 5.4 ms. One sheet with cached inputs had the lowest median for seven visits
in each local layout at both sizes.

An unchanged return read no CSS content, computed no module digests and made no CSS requests.
It still checked each file twice and combined the digests into group versions. The Rails
checker alone took 1.46 ms for 501 files, the median of 21 unchanged polls in the local run.
That is not a substitute for the work in the table. It neither identified the changed path nor
caught the two saves with restored timestamps.

### Incremental results with network limits

Median total milliseconds for seven visits at 20 ms latency and 10 Mbps, four runs per row:

| Modules | Layout | One, full | Groups, full | One, cached | Groups, cached |
| ---: | --- | ---: | ---: | ---: | ---: |
| 500 | Shared ends | 2466.4 | 1262.1 | 2415.8 | 1219.8 |
| 500 | Shifted | 2091.0 | 1457.0 | 2060.5 | 1415.0 |
| 500 | Interleaved | 2463.5 | 2190.4 | 2416.7 | 2141.7 |

The input cache saved tens of milliseconds over the sequence. Which bytes the browser had to
download mattered more. With shared ends, changing one control read one file, recomputed one
module digest and fetched one group. Changing a mixin read one file, recomputed 100 digests
and fetched six groups. With interleaved consumers that mixin edit fetched 24 groups on A.
On the next visit to B the worker reused the mixin bytes, recomputed the 40 remaining consumer
digests and the browser fetched 29 groups.

Keep the per-file check and one versioned sheet as the next local development comparison.
Do not skip the checks solely because Rails reported no change. The trial keeps the latest
bytes for every module the worker has seen, plus two page snapshots. It serializes snapshot
capture inside a worker. Neither retained memory nor contention under simultaneous page
requests is measured here.

The next correctness question is whether Flyrail can discover dependencies as it reads each
module, then keep that graph current when an edit adds, removes or redirects an import. Compare
the resulting links and CSS with a fresh worker after each edit. Keep the graph and the
cascade the same whether the browser gets one sheet or several.

## Discovering dependencies from CSS

`--graph` gives the compiler the current page's entries and no mixin map. The
[Rust scanner](../../benchmarks/flyrail/trials/rust/scan.rs) uses the trial compiler's lexer to
locate imports, mixin calls and definitions. It returns byte ranges to [Ruby](../../benchmarks/flyrail/trials/scanner.rb).
Text in comments, strings and custom property values does not create dependencies.

The [linker](../../benchmarks/flyrail/trials/graph.rb) follows local imports in place, including
repeated imports. It resolves a relative reference from the file containing it, not from the
entry. `@rubygems/` paths use the roots in [BundledGems](../../lib/proscenium/bundled_gems.rb).
Only definitions reached by a call enter the compiler's input. Each gets a short name in order
of first use. Two files can both define `shade` without one overwriting the other. A call from
one file to another and back is valid unless it returns to an active mixin. An import returning
to an active stylesheet is a cycle.

The [cache](../../benchmarks/flyrail/trials/input_cache.rb) remembers which files each entry
used, in the order it encountered them. If the importer changed, it rediscovers the dependencies
before checking files the importer may have dropped. Changing a reference can change the
dependency list without changing the CSS. For example, redirecting a call to an identical
definition leaves the link and compiled fragment alone, but the next edit must follow the new
reference. Discovery happens during HTML rendering. The native compiler still runs only on a
CSS request in the browser timings.

### Correctness after edits

The [edit sequence](../../benchmarks/flyrail/trials/graph_edits.rb) and
[comparison](../../benchmarks/flyrail/trials/graph_trial.rb) cover 68 states. Each gets a build
with the existing caches and another with empty caches. The comparison requires identical CSS
bytes and versioned links, or the same error. It also checks the list of modules recompiled
against the expected list. Chromium checks the computed styles separately, since two builds
can agree and still both be wrong.

* All 57 successful states matched, including adding, removing, reordering and redirecting
  imports, nested calls, duplicate names, shared definitions and edits to disconnected files.
* The other 11 states reported the expected cycles, missing files or missing mixins. Fixing an
  error did not lose edits made while an earlier build was failing.
* The engine cases use the root of `Gem1::Engine` and import
  [gem4's stylesheet](../../fixtures/external/gem4/lib/gem4/styles.module.css), which itself
  uses a relative mixin and definitions in two other gems. Only temporary app files change.

This is not a complete CSS resolver. The trial handles simple local `.css` imports and the
fixture's mixin syntax. It rejects qualified imports and remote URLs. It inserts imported rules
into the entry before class scoping. The cascade probes use global selectors, so they do not
establish independent class identities for imported CSS Modules. It does not rebase asset URLs.

### How to measure discovery

```sh
bundle exec ruby bench.rb flyrail --graph --samples 4 --modules 100,500 \
  --latency 0 --mbps 0 --json tmp/flyrail-graph.json
bundle exec ruby bench.rb flyrail --incremental --samples 4 --modules 500 \
  --latency 0 --mbps 0 --json tmp/flyrail-fixed.json
```

The first command also runs the correctness cases outside the timings. The large pages use
the same three layouts as the previous trial. The fresh policy reconstructs the dependency
graph on each render. The cached policy reuses parsed files, dependencies and digests across
renders. Both reuse compiled fragments and the browser cache. The second command measures
the previous approach with known dependencies. It is a separate run, not an interleaved
comparison. Neither command measures production delivery.

### Discovery results

Median milliseconds on localhost, pooling four runs per layout across three layouts. Cold,
unchanged and edit columns measure link generation during HTML rendering. Unchanged covers
the two return visits per run. The final column measures all seven browser loads together.

| Modules | Sheets | Dependencies | Cold | Unchanged | Module edit | Mixin edit | Seven loads |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: |
| 100 | One | Discovered, fresh | 12.05 | 3.23 | 3.22 | 4.46 | 190.5 |
| 100 | Groups | Discovered, fresh | 13.31 | 3.31 | 3.79 | 4.56 | 210.1 |
| 100 | One | Discovered, cached | 11.08 | 0.57 | 0.91 | 0.85 | 176.4 |
| 100 | Groups | Discovered, cached | 12.22 | 0.74 | 0.99 | 2.03 | 197.2 |
| 500 | One | Discovered, fresh | 25.37 | 16.73 | 16.30 | 17.68 | 461.5 |
| 500 | Groups | Discovered, fresh | 29.04 | 18.32 | 17.88 | 16.60 | 531.0 |
| 500 | One | Discovered, cached | 25.96 | 2.75 | 3.57 | 3.76 | 393.5 |
| 500 | Groups | Discovered, cached | 27.66 | 3.38 | 3.54 | 4.09 | 436.7 |
| 500 | One | Fixed, fresh | 14.40 | 14.40 | 13.78 | 11.93 | 422.0 |
| 500 | Groups | Fixed, fresh | 16.46 | 14.25 | 14.17 | 14.33 | 452.4 |
| 500 | One | Fixed, cached | 17.36 | 2.94 | 3.17 | 2.93 | 366.4 |
| 500 | Groups | Fixed, cached | 19.55 | 3.25 | 3.29 | 3.41 | 414.5 |

Keep automatic discovery and cache the result. With one sheet and 500 modules, discovery
added about 9 ms to the cold link generation median compared with the cached fixed map.
On an unchanged return both took about 3 ms. Rebuilding the graph every time took nearly
17 ms. The full browser median on unchanged visits fell from 46 ms to 34 ms with reuse.
The cached policy needed no CSS reads or module digest calculations on those visits.

The next question is class identity across imports. Give two modules the same local class
name, reach them through both CSS and React, and check that each reference matches its own
definition. Repeat after reordering imports and moving a dependency across an engine boundary.
Check relative asset URLs at the same time. A link must keep the meaning it had in the source
file, even if the browser downloads the CSS as part of another file.

## Module identity across CSS, React and Rails

An imported CSS Module owns its selectors. The entry that happens to include it does not.
An asset URL belongs to the file that wrote the declaration. In a mixin that can be a
different file from the one that owns the selector.

The [linker](../../benchmarks/flyrail/trials/graph.rb) now keeps an ordered list of source
paths and CSS fragments when it encounters an import. The [compiler bridge](../../benchmarks/flyrail/trials/sheets.rb)
scopes each fragment with its own path before joining the outputs. Plain CSS does not get a
module suffix. The [version](../../benchmarks/flyrail/trials/versions.rb) includes the ordered
source paths. Moving a module can change its selectors even when its bytes do not change.

The [scanner](../../benchmarks/flyrail/trials/rust/scan.rs) reports relative `url()` values
in declarations. The linker resolves the path against the owner before moving the declaration,
keeping the query string and fragment. It leaves absolute URLs, data URLs and references such
as `url(#icon)` alone. This is not a general CSS URL parser. The trial excludes escaped relative
URLs and does not rewrite bare strings in `image-set()`.

### Browser comparison

```sh
bundle exec ruby bench.rb flyrail --identity --samples 4 --json tmp/flyrail-identity.json
```

The [temporary fixture](../../benchmarks/flyrail/trials/identity_fixture.rb) has two files
called `Card.module.css`, each defining `.card`. Both import a shared stylesheet. Each card
uses its own relative font URL and a relative SVG URL in a mixin in another directory.
The font comes from the installed Playwright package, not the network. The app contains a
temporary Rails engine whose directory has the public name `@rubygems/catalog`.

The [Rails worker](../../benchmarks/flyrail/trials/identity.rb) uses `css_module` for two
server rendered spans. React imports the same modules for two buttons. Explicit CSS imports
control the cascade. The trial checks that the two CSS entries already cover every module
registered by Rails and React. Those registrations do not add more links. The JS adapter
supports the fixture's static default imports. It is not a general JS dependency resolver.

The [browser driver](../../benchmarks/flyrail/trials/identity.mjs) compares two separate
stylesheets with one combined stylesheet. Each sequence keeps the browser cache and worker
alive through six states:

1. Import left then right. The two cards have different classes and colors. Each button
   matches its Rails counterpart.
2. Reverse the imports. The final global declaration changes, but neither class changes.
3. Import left, right, left. The repeated left declaration must win. A global deduplication
   pass would incorrectly leave right last.
4. Move the right directory into the engine. Only the right class and its asset paths change.
5. Edit the right module in the engine and the shared radius in the app. Only the right color
   changes, but the new radius applies to both cards.
6. Move the directory back and restore the inputs. Both the class names and CSS bytes must
   match the initial state.

Each CSS request also builds from a fresh graph and compares the compiled bytes. The driver
downloads each link independently of the browser cache, joins the separate responses in
document order and compares them with the combined response. It checks the parsed rules,
computed styles, loaded fonts, decoded images and actual resource URLs. The extra builds,
file moves and JS bundling make this a correctness comparison, not a compiler speed test.

### Result and limits

All 48 navigations passed in Chromium 161.0.8219.4 with Rails 8.1.4.1. Four runs of each
delivery mode covered all six states. The separate responses joined with a newline matched
the combined response byte for byte. Each mode agreed with a fresh build. Two stylesheet
links became one without changing the cascade, the class names or the four asset URLs.

This establishes that grouping can be a delivery choice for these inputs. It does not
establish parity with a production build. The same experimental compiler produced both
outputs. The worker supplies the engine mapping, serves the original asset files and has
no production fingerprint manifest. The next comparison should publish fingerprinted images
and fonts, then serve the same page from a fresh worker with no source tree. Change only an
image or a font and check that the right URLs change all the way back to the HTML.

## Publishing the same page without asset sources

Can a production worker serve the page without a compiler and still match the page built on
demand? The comparison uses the same two cards, Rails view, React components, engine and
six states as the identity trial. It adds three steps while the right card lives in
the engine. Change only its SVG. Then change only the left card's font in the app. Finally,
restore both files.

```sh
bundle exec ruby bench.rb flyrail --parity --samples 3 --json tmp/flyrail-parity.json
```

The [fixture](../../benchmarks/flyrail/trials/identity_fixture.rb) changes the fill color in
the SVG. It changes the revision in the TrueType header and updates the checksums. The font
keeps the same glyphs and file size. Neither edit changes CSS or JSX.

### What runs where

Development still serves assets on demand. No precompile, watcher or separate asset server
runs alongside Rails. The [linker](../../benchmarks/flyrail/trials/graph.rb) resolves each
relative URL where the declaration was written. The browser can revalidate the image or
font without a change to the development stylesheet.

The [publisher](../../benchmarks/flyrail/trials/publication.rb) runs in a temporary Rails
app in production mode. It uses the same linker, Rust CSS compiler and React import adapter.
When the linker resolves a local asset, the publisher writes the file under a name containing
the SHA256 digest of its bytes. The original file remains a dependency of the stylesheet.
The CSS contains the published path with the original query string and fragment. The
publisher hashes the final CSS and JavaScript bytes and records their URLs and the Rails
class names in a manifest. The graph and compiled fragments stay in memory between edits.

The build process exits and Ruby removes its temporary app. The
[driver](../../benchmarks/flyrail/trials/parity.mjs) checks that directory is gone before
starting a [fresh Rails worker](../../benchmarks/flyrail/trials/published.rb). The worker
renders the same ERB view from the manifest. It serves only fingerprinted files from
`public/assets`, without the app's asset sources, engine, `node_modules`, Proscenium builder
or Flyrail compiler. HTML requires revalidation. Fingerprinted responses are immutable for
one year.

### What the browser comparison proves

The driver derives the expected image and font URLs from the bytes served in development.
It does not read the build manifest. It compares production CSS with the development bytes
after substituting only those paths. It also checks each published file's digest against its
response body. The [Chromium checks](../../benchmarks/flyrail/trials/identity.mjs) compare
the Rails and React classes, computed styles, rule order, loaded fonts and decoded images.
They run once with two stylesheet links and once with one combined link.

The worker keeps all the releases in the same directory. A query parameter selects a manifest
entry so the origin and browser cache stay the same across changes. The trial does not test
a rolling deploy, a CDN or removal of old files. Proscenium still builds JavaScript with
esbuild. The CSS compiler does not run a separate production minifier.

### Why the JavaScript entry path matters

The first comparison passed. On a later run the card moved back to its original directory,
but the JavaScript fingerprint did not return to its original value. The adapted JSX matched
the original input. The output differed in the names of minified variables.

The [JS adapter](../../benchmarks/flyrail/trials/delivery.rb) stages each development request
in a temporary directory. With the same JSX and 60 random directory names, the production
builder produced three different JavaScript fingerprints. Reusing the three names reproduced
the three fingerprints. Using one fixed path for 60 builds produced one fingerprint.

The publisher now uses `flyrail-entry` relative to the builder's private Rails root.
Development requests still have their own temporary directories. A release check compares
the script URLs for every state with the same module paths, including after a move back.

### Publication results

All 108 Chromium navigations passed on Chromium 161.0.8219.4 and Rails 8.1.4.1. Each of
three runs covered nine states in development and production, with both delivery modes.
The three builds used different temporary directories and produced the same URLs. The CSS
matched byte for byte after substituting the asset paths. The classes and cascade matched.

Each asset edit changed exactly two production URLs. The new image or font URL appeared in
the stylesheet. The new stylesheet URL appeared in the HTML. With separate sheets, the
other link stayed unchanged. Chromium transferred only the changed asset and its stylesheet
in both modes. Restoring the inputs restored the original URLs.

The following figures are the sum of Chromium's `PerformanceResourceTiming.transferSize`
values in bytes, excluding HTML and the driver's independent checks. All three runs gave the
same values. The browser started with an empty cache and kept it through the sequence.

| Page state | Two stylesheets | One stylesheet |
| --- | ---: | ---: |
| Initial visit | 306,495 | 306,196 |
| Reverse the import order | 0 | 1,254 |
| Change the engine image | 1,225 | 1,699 |
| Change the app font | 81,413 | 81,912 |
| Restore both assets | 0 | 0 |

Combining the two sheets saved one initial request. Reversing the order then required a
new combined file. With separate sheets, Rails could reverse the links and reuse both cached
responses. Grouping changes what the browser can reuse even when it leaves the page unchanged.

For this fixture, keep one CSS compiler and make publication a choice of when to run it and
how to name the outputs. The next check is whether an older page can still load its assets
during a rolling deploy when another worker is already serving the new release.

## Rolling releases without a shared cache

A fingerprint identifies the bytes the page needs. It does not make those bytes available
on a worker running another release. Can a page still load if a different worker serves its
assets?

```sh
bundle exec ruby bench.rb flyrail --rollout --samples 3 --json tmp/flyrail-rollout.json
```

The [rollout driver](../../benchmarks/flyrail/trials/rollout.mjs) builds two releases
independently and starts two [Rails workers](../../benchmarks/flyrail/trials/published.rb)
at the same time. Each has its own process, directory, manifest and copy of the published
files. The [new release](../../benchmarks/flyrail/trials/identity_fixture.rb) moves the right
card into the engine, changes its image and changes the left font. Both CSS entries and the
React bundle change. The left image and right font stay the same.

A local HTTP proxy gives Chromium one origin. The proxy selects a worker for each request
and forwards the actual response without caching it. The JSON records which worker answered
each request, the URL, status, browser transfer size for the page and observed styles.
Rails logs routing errors for the deliberate misses. The trial checks the individual URLs
and fails if a missing file unexpectedly loads or a required file fails to load.

### What a visitor sees

With an empty cache, getting HTML from one release and all assets from the other left the
Rails spans unstyled. React did not mount. Both CSS links and the script returned 404. With
combined CSS, one stylesheet and the script returned 404. The browser never requested the
images or fonts because it had no CSS.

The driver also routed just the requests made by the CSS to the other worker. The buttons
and styles then appeared, but the old page lost the right image. The new page lost the
right image and left font. The old font was available in the new release because the right
card still used the same font bytes.

A repeat visit with all the files already cached looked healthy in both directions. No
asset requests reached either worker. A warm browser can therefore miss the failure.
The controls and repeat visits used the same browser cache. Each other visit started with
an empty cache.

### Which files each worker needs

Three runs on Rails 8.1.4.1 and Chromium 161.0.8219.4 covered 96 navigations. All 12 control
visits and 12 warm visits loaded correctly. The remaining 72 visits tested the two routing
patterns with an empty cache, in both directions and with both stylesheet layouts. A broken
visit means at least one required asset returned 404.

| Files available on the workers | Visits | Broken visits | Asset 404s |
| --- | ---: | ---: | ---: |
| Each has only its own files | 24 | 24 | 48 |
| Only the new worker has both sets | 24 | 12 | 27 |
| Both workers have both sets | 24 | 0 | 0 |

The driver copied missing files into each private directory without replacing either
manifest. Keeping the old files added 144,545 bytes to the new worker. Adding the new files
to the old worker took 224,941 bytes. The counts include both stylesheet layouts. They are
specific to this fixture.

Keeping the previous release on the new worker protected old pages, but it did not protect
new pages whose requests went to the old worker. If either worker can receive any asset
request, make both releases available on each worker before serving new HTML. A shared
runtime cache is not required. A platform that cannot update the old workers needs another
way to route asset requests to a server with both sets of files.

These are deliberately crossed requests, not an estimate of the failure rate on a hosting
platform. The trial did not run on Railway or Cloudflare. It does not establish how long to
keep older files for open tabs, lazy imports or rollbacks.

## What Kamal can do for Flyrail

Kamal's asset bridging puts both sets of files on every selected host before it starts the new
release. It meets the condition found above without object storage, a CDN or a shared cache.
It keeps only one previous release, so it does not cover every old tab.

The evidence comes from the source of [Kamal 2.13.0][kamal-release] and
[Rails 8.1.4.1][rails-release]. No Kamal deploy was run.

### When the files are copied

`kamal app boot` prepares assets on all selected app hosts in
[one step, before it boots any group of hosts][kamal-boot]. A `boot.limit` setting splits the
later boot step into groups, but the asset step has already finished on every selected host.

On each host, Kamal does the following:

1. It [copies `asset_path` out of the new image][kamal-extract] into a directory on the host.
2. It [copies the new files into the old release's volume and the old files into the new
   release's volume][kamal-sync].
3. It starts the new container with [its volume mounted at `asset_path`][kamal-volume].

The old container already has its volume mounted, so it can serve the new files while it is
still running. This covers the case that broke 12 of 24 visits above, where a new page asks an
old worker for its assets. Each host copies from its own disk and the image, so the hosts do not
share storage.

### What Rails sets up

A new Rails app gets bridging by default if it deploys with the generated Kamal configuration.
Rails [writes `config/deploy.yml`][rails-kamal] unless the app skips Kamal or the bundle install.
That file sets [`asset_path: /rails/public/assets`][rails-asset-path], except in API apps.

Other apps must set it themselves. Kamal's own template has the setting
[commented out][kamal-template], and its [default is `nil`][kamal-docs]. Bridging also applies
only to [roles that run behind Kamal's proxy][kamal-role].

### What Flyrail must do

- Write every production file under `public/assets`, including lazy chunks, fonts and images.
  Kamal does not bridge anything outside `asset_path`.
- Put a content hash in every public filename. Kamal's documentation
  [requires names that change with the contents][kamal-docs].
- Finish writing files during the image build. The generated Dockerfile already
  [runs `assets:precompile`][rails-precompile], and the mount hides files in the image at that path.

Each release keeps its own manifest, even if the manifest has a fixed name inside `asset_path`.
Kamal copies with [`cp -rnT`][kamal-copy], and `-n` [does not overwrite existing files][gnu-cp].
Replaying the copy commands on small directories for three releases confirmed the result. After
the second release, both volumes held both scripts and each kept its own `.manifest.json`.

Development does not change, because Kamal only acts on built images. Flyrail needs no code
specific to Kamal.

### Retention and rollback

Bridging covers the current release and the one before it. After a host boots the new release,
Kamal [stops the old container][kamal-stop] and [deletes the other asset directories][kamal-clean].
The next deploy copies only the files extracted from the previous image, so files from two
releases ago are gone. The same replay showed the first release's script missing from the third
release's volume. A tab that is two releases old can still get a 404 for a lazy chunk.

Kamal's [`retain_containers` setting][kamal-retain] defaults to 5, but it keeps containers and
images. It does not keep more asset directories. A rollback needs the target version's container
to exist on every selected host. It then [runs the same boot command][kamal-rollback], which
extracts the assets from that image again and bridges them with the running release.

### Remaining gaps

- The first deploy after setting `asset_path` is not fully bridged, because the old container
  was started without the mount.
- Kamal [ignores errors when it copies between the two releases][kamal-sync]. A failed copy can
  leave a gap without stopping the deploy.
- Only [the hosts selected for the command][kamal-hosts] are prepared. Deploying to some hosts with
  `--hosts` leaves the others without the new files.
- If a deploy fails on some hosts, the hosts can be running different releases. The next deploy
  bridges each host only with its own running release, so some crossed requests could still fail.
  This follows from the source and was not tested.

For Kamal users, Flyrail should rely on this feature and document the three requirements. It does
not solve the problem for platforms that cannot add files to the old workers. Keeping lazy chunks
for older tabs needs a separate retention rule on any platform.

[kamal-release]: https://github.com/basecamp/kamal/releases/tag/v2.13.0
[rails-release]: https://github.com/rails/rails/releases/tag/v8.1.4.1
[kamal-boot]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/cli/app.rb#L9-L32
[kamal-extract]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/commands/app/assets.rb#L2-L12
[kamal-sync]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/commands/app/assets.rb#L14-L28
[kamal-clean]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/commands/app/assets.rb#L30-L46
[kamal-copy]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/commands/app/assets.rb#L48-L50
[kamal-volume]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/configuration/role.rb#L141-L158
[kamal-role]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/configuration/role.rb#L137-L139
[kamal-stop]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/cli/app/boot.rb#L70-L74
[kamal-rollback]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/cli/main.rb#L87-L110
[kamal-retain]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/configuration/docs/configuration.yml#L137-L140
[kamal-hosts]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/commander/specifics.rb#L21-L23
[kamal-template]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/cli/templates/deploy.yml#L68-L72
[kamal-docs]: https://github.com/basecamp/kamal/blob/a0a494d69aa2a7f47a284b0891509016de2c52e7/lib/kamal/configuration/docs/configuration.yml#L63-L80
[rails-kamal]: https://github.com/rails/rails/blob/3f290b759c8e2ffe7c257951b1255740751355e4/railties/lib/rails/generators/app_base.rb#L740-L748
[rails-asset-path]: https://github.com/rails/rails/blob/3f290b759c8e2ffe7c257951b1255740751355e4/railties/lib/rails/generators/rails/app/templates/config/deploy.yml.tt#L88-L93
[rails-precompile]: https://github.com/rails/rails/blob/3f290b759c8e2ffe7c257951b1255740751355e4/railties/lib/rails/generators/rails/app/templates/Dockerfile.tt#L100
[gnu-cp]: https://www.gnu.org/software/coreutils/manual/html_node/cp-invocation.html

## Automatic publication without another service

Flyrail can automate publication if the deployer can put files on every worker that may
receive a request, or if those workers already have access to a durable copy. A compiler
alone cannot make an old, isolated worker serve a file that did not exist when it started.
The [two worker trial](#which-files-each-worker-needs) demonstrates both directions of the
problem. The designs below are proposals, not additional deployment tests.

Keep development on demand. In production, use the existing
[`assets:precompile` task](../../lib/proscenium/railties/assets.rake) to produce two things:

1. A private manifest for the application that rendered the page. Never merge it with another
   release's lookup table. [Proscenium loads its own manifest at boot](../../lib/proscenium/railtie.rb).
2. An inventory of the public files with their final paths, sizes and digests. Include lazy
   chunks, CSS, fonts and images even if no first visit requests them. The current
   [manifest loader](../../lib/proscenium/manifest.rb) skips outputs without an entry point.
   Its lookup table alone cannot act as that inventory.

Verify each required file before allowing new HTML. A matching path with different bytes
must stop the release. Never serve the latest file under an older fingerprint.
[`immutable` applies to a fresh stored response](https://www.rfc-editor.org/rfc/rfc8246#section-2).
It cannot supply a missing file. Use
[`no-store`](https://www.rfc-editor.org/rfc/rfc9111#section-5.2.2.5) for asset misses because
[a 404 may otherwise be cached](https://www.rfc-editor.org/rfc/rfc9110#section-15.5.5).

### If the deployer can only replace images

For a service with access to the current image and control over deployment order, use the
existing release pipeline twice. No shared runtime storage is needed. Call the current
release A and the candidate B.

1. Build B once. Collect its public files and the exact files from A and any older releases
   still supported. Docker can [copy from another image][docker-copy] and
   [pin that image by digest][docker-pin]. Do not rebuild A from source and assume its
   fingerprints match. The [JS trial](#why-the-javascript-entry-path-matters) shows why.
2. Deploy A's code and manifest with the combined files. While workers change over, all
   still produce A's HTML. Wait until every worker with only A's files is out of rotation.
   Stop here if the deployer cannot confirm that condition.
3. Deploy B's code and manifest with the same combined files. Now either worker can answer
   either page. To roll back after B has served HTML, use the prepared A image with both
   sets of assets, not the original A image.

This costs an extra rollout, larger images and a deployment lock. It does not require a
second compilation. It assumes the pipeline knows the actual running releases. A partial
deploy or a concurrent deploy can invalidate that assumption. Recheck before activation.
Keep files for the supported lifetime of open pages and rollback targets, not just a fixed
number of deploys. An unbounded lifetime needs unbounded retention or an explicit recovery
policy.

[docker-copy]: https://docs.docker.com/build/building/multi-stage/#use-an-external-image-as-a-stage
[docker-pin]: https://docs.docker.com/reference/cli/docker/image/pull/#pull-an-image-by-digest-immutable-identifier

### What Railway guarantees

Railway documents a [healthcheck before activation][railway-health], a
[short overlap on replacement][railway-deploy] and [random routing among replicas][railway-scale]
without sticky sessions. Replica routing is not evidence that Railway randomly splits
requests between releases. None of those guarantees ties every later asset request to the
release that rendered a page. Even an instantaneous switch leaves tabs with old URLs.

A [build cache hit is not guaranteed][railway-cache]. The [pre-deploy command][railway-pre]
runs in a separate container, so copying old files there does not change the app's disk.
[Rollback restores the earlier image and variables][railway-rollback], not the newer files
needed by pages still open. Do not promise automatic retention from a plain source deploy.
The two stage approach requires a pipeline that can supply both images and verify the
handoff. No live Railway deployment was part of this investigation.

[railway-health]: https://docs.railway.com/deployments/healthchecks#how-it-works
[railway-deploy]: https://docs.railway.com/deployments/reference#singleton-deploys
[railway-scale]: https://docs.railway.com/deployments/scaling#load-balancing-between-replicas
[railway-cache]: https://docs.railway.com/builds/build-configuration#why-isnt-my-build-using-cache
[railway-pre]: https://docs.railway.com/deployments/pre-deploy-command
[railway-rollback]: https://docs.railway.com/deployments/deployment-actions#rollback

### If the Rails app already shares a database

For an ordinary Railway deployment, the next option to test is an opt-in table in the
application's existing database. It adds shared storage, but no new service. It is not a
solution for independent SQLite files or an app that cannot use shared storage.

- Install the reader on all workers first and seed the running release. On later deploys,
  publish the new files before activation. A [Railway pre-deploy command][railway-pre] can
  reach the private network and block deployment on failure. Keep database credentials out
  of the Docker build. The [generated Rails build][rails-precompile] already precompiles
  assets without the master key.
- Store immutable public bytes by digest, for example in [PostgreSQL `bytea`][pg-binary].
  Record which exact paths and content types each release permits. After checking the full
  inventory, commit the release membership in [one database transaction][ar-transaction].
  An interrupted publication must not expose an incomplete release.
- Serve local files first. [Rails static middleware][rails-static] passes a miss to the app.
  A Rails endpoint can then look up the exact public path in any retained release. Avoid
  replica lag by reading from the writer. [Rails does not guarantee recent writes are visible
  to other users on replicas][ar-replicas]. A proxy that handles misses itself must pass them
  through. Never compile on a miss.
- Keep files while any supported release references them. Do not use `Rails.cache` as the
  only copy. [Solid Cache can evict entries by age or size][solid-expiry].

This design trades a second rollout for database storage and reads on misses. It needs a
migration and explicit consent to put assets in the application database. Do not enable it
by detecting Active Record. For the next trial, repeat the crossed requests with a cold
browser, then test an interrupted publication, rollback and a lazy import from a tab two
releases old. Count database reads and verify that local hits need none.

[pg-binary]: https://www.postgresql.org/docs/current/datatype-binary.html
[ar-transaction]: https://github.com/rails/rails/blob/v8.1.4.1/activerecord/lib/active_record/transactions.rb#L18-L68
[rails-static]: https://github.com/rails/rails/blob/v8.1.4.1/actionpack/lib/action_dispatch/middleware/static.rb#L7-L28
[ar-replicas]: https://guides.rubyonrails.org/active_record_multiple_databases.html#activating-automatic-role-switching
[solid-expiry]: https://github.com/rails/solid_cache#cache-expiry
