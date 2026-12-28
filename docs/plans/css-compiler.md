# The Proscenium CSS compiler

Proposal for the first part of the [asset compiler](asset-compiler.md). No compiler has been built
or timed. The first question is how little work a Rails request can do while still giving the
browser the right styles.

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
