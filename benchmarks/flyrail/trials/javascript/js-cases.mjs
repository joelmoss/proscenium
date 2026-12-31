// Benchmark only. Deterministic plain JavaScript cases for comparing compilers with native V8.
// Every valid case is a zero-import module whose default export is plain data. Name inference has
// its own family (names/*), since mangling may legitimately be configured to change it.
const raw = String.raw

const valid = (family, source) => ({ family, source: `${source.trim()}\n`, valid: true })
const invalid = (family, source) => ({ family: `invalid/${family}`, source, valid: false })

function* product(left, right) {
  for (const a of left) for (const b of right) yield [a, b]
}

// Every value on both sides still appears, but only in one of each `step` combinations.
function* sample(left, right, step = 2, shift = 0) {
  for (const [i, a] of left.entries()) {
    for (const [j, b] of right.entries()) if ((i + j + shift) % step === 0) yield [a, b]
  }
}

export function* cases() {
  yield* shadowing()
  yield* hoisting()
  yield* parameters()
  yield* destructuring()
  yield* contextualNames()
  yield* manglePressure()
  yield* evals()
  yield* lineBreaks()
  yield* slashes()
  yield* operators()
  yield* parentheses()
  yield* literals()
  yield* classes()
  yield* objects()
  yield* control()
  yield* suspension()
  yield* chains()
  yield* moduleForms()
  yield* inferredNames()
  yield* throws()
  yield* invalidBindings()
  yield* invalidTargets()
  yield* invalidContexts()
  yield* invalidClasses()
  yield* invalidTokens()
  yield* invalidGrammar()
  yield* invalidModules()
  // Last, so that adding a pattern leaves the numbered paths of every other case alone.
  yield* regexps()
}

// Regular expression syntax differs between legacy, `u` and `v` patterns. Valid literals are in
// slash/regexp-<topic>. Every invalid one shares the family of the other regexp tokens.
export function* regexps() {
  const literal = (topic, pattern, flags, accepted, text) => accepted
    ? valid(`slash/regexp-${topic}`, `const re = /${pattern}/${flags};\nconst hit = re.exec(${JSON.stringify(text)});\nexport default [re.source, re.flags, hit && [...hit], hit?.groups ? { ...hit.groups } : null];`)
    : invalid('token-regexp', `const value = /${pattern}/${flags};`)
  for (const [topic, { text, accepts }] of Object.entries(regexpSyntax)) {
    for (const [modes, patterns] of Object.entries(accepts)) {
      for (const pattern of patterns) {
        for (const mode of ['-', 'u', 'v']) yield literal(topic, pattern, mode === '-' ? '' : mode, modes.includes(mode), text)
      }
    }
  }

  // A name may repeat only when no single match can take part in both groups. Names compare
  // after decoding escapes, without Unicode normalisation.
  const names = [['a', 'a', true], ['a', raw`\u0061`, true], [raw`\u{1d49c}`, raw`\ud835\udc9c`, true], ['𝒜', raw`\u{1D49C}`, true], ['a', 'b', false], ['a', 'A', false], ['é', 'e\u0301', false]]
  const layouts = [
    [true, (a, b) => `${a}|${b}`],
    [true, (a, b) => `(?:${a}|${b})+`],
    [true, (a, b) => `(${a})|(${b})`],
    [true, (a, b) => `(?=${a})x|(?!${b})y`],
    [true, (a, b) => `(?:(?:${a}|z)w|${b})`],
    [true, (a, b) => `(?<outer>${a}|(?:${b}|w))`],
    [false, (a, b) => `${a}${b}`],
    [false, (a, b) => `(?:${a}|z)${b}`],
    [false, (a, b) => `(?:${a}|z)(?:w|${b})`],
    [false, (a, b) => `(?=${a})${b}`],
    [false, (a, b) => `z|${a}(?:w|${b})`],
    [false, (a, b) => `(?<=${a}|z)(?:${b})?`],
  ]
  for (const [i, [[left, right, same], [disjoint, layout]]] of [...product(names, layouts)].entries()) {
    const pattern = layout(`(?<${left}>x)`, `(?<${right}>y)`)
    yield literal('names', pattern, ['', 'u', 'v'][(i + Math.floor(i / layouts.length)) % 3], disjoint || !same, 'xyx')
  }

  // Every set of modifiers added, crossed with every set removed.
  const modifiers = ['', 'i', 'm', 's', 'mi', 'si', 'sm', 'ims']
  for (const [i, [add, remove]] of [...product(modifiers, modifiers)].entries()) {
    const accepted = Boolean(add || remove) && ![...add].some(flag => remove.includes(flag))
    yield literal('modifiers', `(?${add}-${remove}:^B.)c`, ['', 'u', 'v'][i % 3], accepted, 'a\nb\nc')
  }
}

// Patterns grouped by the modes which accept them: `-` for legacy, then `u` and `v`. The modes
// missing from a key must reject the pattern, so each one is tried three times.
const regexpSyntax = {
  names: {
    text: 'xx yy k<a>x',
    accepts: {
      '-uv': [
        raw`(?<a>x)\k<a>`, raw`\k<a>(?<a>x)`, raw`(?<a>x\k<a>)`, raw`(?<a>x)|\k<a>y`, raw`(?:(?<a>x)|(?<a>y))\k<a>`, raw`\k<a>(?:(?<a>x)|(?<a>y))`,
        raw`(?<a>x)\k<\u0061>`, raw`(?<\u{61}>x)\k<a>`, raw`(?<\ud835\udc9c>x)\k<𝒜>`, raw`(?<=\k<a>(?<a>x))y`, raw`(?<a>x)\1\k<a>`, raw`(?<a>x)(?<b>\k<a>)\k<b>?`,
        '(?<$>x)', '(?<_>x)', '(?<π>x)', raw`(?<a\u200c>x)`, raw`(?<a\u{200D}1>x)`, '(?<constructor>x)', '(?<__proto__>x)', '(?<if>x)',
      ],
      // Without a named group \k is an ordinary escaped letter in legacy patterns.
      '-': [raw`\k`, raw`\k<`, raw`\k<a`, raw`\k<>`, raw`\k<a>x`, raw`(a)?\k<a>`, raw`(?:\k<1>)?`, raw`[\k]`, raw`[\k<a>]`],
      '': [
        raw`(?<a>x)\k`, raw`\k(?<a>x)`, raw`(?<a>x)\k<`, raw`(?<a>x)\k<a`, raw`(?<a>x)\k<>`, raw`(?<a>x)\ka`, raw`(?<a>x)\k<A>`, raw`\k<b>(?<a>x)`, raw`(?<a>x)\k<a\u0020>`, raw`(?<a>x)[\k]`, raw`[\k<a>](?<a>x)`,
        '(?<>x)', '(?<1a>x)', '(?<a-b>x)', '(?<a b>x)', '(?< a>x)', '(?<\u200ca>x)', '(?<😀>x)', raw`(?<\x61>x)`, raw`(?<a\u{}>x)`, raw`(?<a\u{110000}>x)`, raw`(?<a\u006>x)`, raw`(?<\ud835>x)`, raw`(?<\u{d835}\u{dc9c}>x)`, raw`(?<a\u002d>x)`,
        '(?<a>x', '(?<a', '(?<', '(?a>x)', '(?<a>x(?<a>y))', '(?<a>x|(?<a>y))', '(?<a>x)|(?<b>y)(?<b>z)', '(?:(?<a>x)|(?<a>y))(?<a>z)',
      ],
    },
  },
  properties: {
    text: 'p{Lu} Aé1_ αΩ \u0301 👍🏽 🇳🇿 !',
    accepts: {
      '-uv': [
        ...['L', 'Lu', 'Uppercase_Letter', 'LC', 'Cased_Letter', 'Nd', 'digit', 'punct', 'Combining_Mark', 'Cn', 'gc=Lu', 'General_Category=Decimal_Number', 'sc=Grek', 'Script=Greek', 'scx=Zyyy', 'Script_Extensions=Common', 'Script=Qaai', 'Any', 'ASCII', 'Assigned', 'Alpha', 'Alphabetic', 'AHex', 'IDS', 'ID_Continue', 'XIDC', 'White_Space', 'space', 'EPres', 'Emoji_Modifier', 'RI', 'Extended_Pictographic', 'Changes_When_NFKC_Casefolded'].map(name => raw`\p{${name}}`),
        raw`\P{L}`, raw`\P{Script=Greek}`, raw`[\p{Lu}\P{ASCII}_]`, raw`[^\p{L}]`, raw`\p{Lu}{1,2}`,
      ],
      // An unknown property is only an escaped letter in legacy patterns.
      '-': [
        raw`\p`, raw`\P`, raw`\pL`, raw`\p{`, raw`\p{}`, raw`\p{L`, raw`\p{1}`, raw`\p{lu}`, raw`\p{LU}`, raw`\p{ Lu}`, raw`\p{Lu }`, raw`\p{^Lu}`, raw`\p{IsLu}`, raw`\p{uppercase_letter}`, raw`\p{Uppercase-Letter}`, raw`\p{UppercaseLetter}`,
        raw`\p{Greek}`, raw`\p{Script}`, raw`\p{sc}`, raw`\p{Script=}`, raw`\p{Script=greek}`, raw`\p{Script=Nope}`, raw`\p{script=Greek}`, raw`\p{Script:Greek}`, raw`\p{Script==Greek}`, raw`\p{Script=Greek=Greek}`, raw`\p{=Greek}`, raw`\p{SC=Greek}`,
        raw`\p{General_Category}`, raw`\p{gc=}`, raw`\p{gc=Greek}`, raw`\p{Block=Basic_Latin}`, raw`\p{InBasic_Latin}`, raw`\p{ASCII=Yes}`, raw`\p{Alphabetic=True}`, raw`\p{ascii}`, raw`\p{Line_Break}`, raw`\p{Other_Alphabetic}`, raw`\p{Composition_Exclusion}`,
        raw`\P{RGI_Emoji}`, raw`\P{Basic_Emoji}`, raw`[^\p{RGI_Emoji}]`, raw`[\P{Emoji_Keycap_Sequence}]`, raw`[\p{Nope}]`, raw`\p{RGI_Emoji=Yes}`, raw`\p{rgi_emoji}`, raw`\p{\u004c}`,
      ],
      '-v': [
        ...['Basic_Emoji', 'Emoji_Keycap_Sequence', 'RGI_Emoji_Modifier_Sequence', 'RGI_Emoji_Flag_Sequence', 'RGI_Emoji_Tag_Sequence', 'RGI_Emoji_ZWJ_Sequence', 'RGI_Emoji'].map(name => raw`\p{${name}}`),
        raw`[\p{RGI_Emoji}x]`,
      ],
    },
  },
  sets: {
    text: 'a_&-5b q{ab} abc ]',
    accepts: {
      '-uv': ['[]', '[^]', '[a&b]', '[a&&b]', '[a&& &&b]', '[!--b]', raw`[\-a]`, raw`[a\-]`, raw`[\[\]\(\)\{\}\/\|]`, raw`[\w\d\s]`, raw`[^\W_]`, raw`[\b]`, '[.*+?^$]', raw`[\x41-\u005a]`, raw`[\0-\x1f]`, raw`[\cA-\cZ]`],
      // The set notation reserves these characters and doubled punctuators.
      '-u': [
        ...['&&', '!!', '##', '$$', '%%', '**', '++', ',,', '..', '::', ';;', '<<', '==', '>>', '??', '@@', '^^', '``', '~~'].map(pair => `[x${pair}]`),
        '[(]', '[)]', '[{]', '[}]', '[|]', '[/]', '[[]', '[-a]', '[a-]', '[-]', '[&&a]', '[ab&&c]', '[a&&bc]', '[a-c&&b]', '[a&&b-c]', '[a&&&b]', '[[a]', '[^-a]',
      ],
      // A class escape cannot be the end of a range once the pattern is Unicode aware.
      '-': [
        raw`[\w-a]`, raw`[a-\d]`, raw`[\s-\d]`, raw`[\q{a-z}]`, raw`[\q{a(}]`, raw`[\q{ab]`, raw`[\q]`, raw`\q{ab}`, raw`[^\q{ab}]`, raw`[^\q{a|bc}]`, raw`[^\q{}]`, raw`[^[\q{ab}]]`, raw`[\Q{ab}]`, raw`[\q{\d}]`, raw`[\p{Lu}-~]`,
      ],
      '-v': [
        raw`[\q{abc|d|}]`, raw`[\q{ab}\q{c}]`, raw`[\q{\-|\b}]`, raw`[^\q{a|b}]`, raw`[\w--a]`, raw`[\w--\d]`, raw`[\w--_]`, raw`[^\w--\q{ab}]`, raw`[\q{ab|c}&&a]`, raw`[^\q{ab|c}&&a]`,
        // Nested sets. A legacy class ends at the first bracket and leaves a literal `]` behind.
        '[[a]b[c-d]]', '[^[^a]]', '[[a][b]]', '[[[a]]]', '[[a-z]&&[aeiou]]', '[[a-z]&&b&&[a-c]]', '[[a-z]--[aeiou]]', '[[a-z]--b]',
      ],
      uv: ['[💩-💫]', raw`[\ud83d\ude00-\ud83d\ude02]`, raw`[\u{1F600}-\u{1F602}]`],
      v: ['[a--b]', '[a--b--c]', raw`[\q{ab|c}--\q{ab}]`, raw`[\p{RGI_Emoji}--\q{x}]`, raw`[[a--b]&&[\w--_]]`],
      '': ['[^a', raw`[\p{Lu}-a]`, '[[a--b]', '[b-a-c]', '[z-a&&b]', '[a&&b--c]', '[a--b&&c--d]', '[a--bc]', '[a---b]', raw`[^\p{RGI_Emoji}--\q{x}]`, raw`[^\q{ab}--\q{ab}]`, raw`[\u0062-\x61]`],
    },
  },
  modifiers: {
    text: 'aB\nb',
    accepts: {
      '-uv': ['(?i:b)', '(?m:^b)', '(?s:.)b', '(?i:a(?-i:B))', '(?i:(?<n>b))', '(?i:)', '(?i:a|b)+?', '(?-i:(?i:b))', '(?i:[b])', '(?i:(?=b))', raw`(a)(?i:\1)?`],
      '': [
        '(?-:a)', '(?-)', '(?i)', '(?i)a', '(?i', '(?i-', '(?i-m', '(?i-m)', '(?i:a', '(?-i', '(?g:a)', '(?u:a)', '(?v:a)', '(?y:a)', '(?d:a)', '(?x:a)', '(?I:a)', '(?ig:a)', '(?i-g:a)', '(?-ii:a)', '(?imi:a)', '(?i-mm:a)', '(?--i:a)', '(?i--m:a)', '(?i-m-s:a)', '(?i m:a)', '(? i:a)', '(?i :a)', '(?i=a)', '(?i!a)', '(?i<n>a)', raw`(?\u0069:a)`, '(?i:*)', '(?i::a))', '(?ı:a)',
      ],
    },
  },
  quantifiers: {
    text: 'aaab a{1 a{,2} {}',
    accepts: {
      '-uv': ['a*?', 'a+?b', 'a??', 'a{0}', 'a{2}?', 'a{2,}', 'a{2,}?', 'a{2,2}', 'a{1,3}?b', 'a{00,01}', '(?:a{2}){1}', '(?:)*', '(?:a*)*b', '()+', '[a]{2}', '.{2}', raw`\u0061{2}`, raw`\{1\}`, raw`\x61+`, 'a{0,99999999999999999999}'],
      // Legacy patterns read an incomplete quantifier as text and may repeat a lookahead.
      '-': ['a{', 'a{1', 'a{1,', 'a{,2}', 'a{,}', 'a{}', 'a{ 1}', 'a{1 }', 'a{1, 2}', 'a{-1}', 'a{a}', 'a{1,2', 'a{1,b}', '{', '}', ']', '{}', '{,1}', 'a}', 'a{+', '(?=a)*', '(?=a)?', '(?=a){2}', '(?!b)+?', '(?!b){1,2}'],
      '': [
        'a{1}{2}', 'a+*', 'a???', 'a*+', 'a+??', 'a{1}*', 'a{1}??', 'a{3,2}?', 'a{99999999999999999999,1}', '^*', '^{1}', '$+', raw`\b+`, raw`\B{2}`, '(?<=a)*', '(?<!a)+', '(?<=a){2}', '(*)', '(+a)', 'a|*', 'a|{2}', '(?:+)', '(?:{1})', '(?=*)', '{1,}', '{1,2}?', '(?=a)**',
      ],
    },
  },
  escapes: {
    text: 'aa u{1F600} \\c x1 😀 \0 A-',
    accepts: {
      '-uv': [
        raw`\0`, raw`[\0]`, raw`\cA`, raw`\cz`, raw`\x41`, raw`\u0041`, raw`\t\n\v\f\r|a`, raw`\^\$\\\.\*\+\?\(\)\[\]\{\}\|\/`, raw`\b\w\B`, raw`(a)\1`, raw`\1(a)`, raw`(a\1)`, raw`(?:(a)|b)\1`, raw`(((((((((a)))))))))\9`, raw`((((((((((a))))))))))\10`,
        raw`\ud83d\ude00`, raw`\ud83d`, raw`\ude00`, raw`\ude00\ud83d`, raw`[\ud83d]`, raw`\D\S\W`,
        // Without a Unicode flag these braces are a quantifier or plain text after the letter.
        raw`\u{1F600}`, raw`\u{0}`, raw`\u{00000000041}`, raw`\u{10ffff}|A`, raw`[\u{1F600}]`,
      ],
      '-': [
        ...['a', 'e', 'g', 'i', 'z', 'A', 'C', 'U', 'X', '_', '!', '"', '#', '%', '&', ',', ':', ';', '<', '=', '>', '@', '`', '~', ' ', 'é', '😀', '\u200d'].map(char => `\\${char}`),
        raw`\c`, raw`\c1`, raw`\c_`, raw`\cé`, raw`[\c]`, raw`[\c1]`, raw`[\c_]`, raw`\x`, raw`\x4`, raw`\xg1`, raw`\x{41}`, raw`[\x]`, raw`\u`, raw`\u1`, raw`\u004`, raw`\u{`, raw`\u{}`, raw`\u{g}`, raw`\u{ 41}`, raw`\u{41`, raw`\u{1_0}`, raw`\u{-1}`, raw`[\u]`,
        raw`\00`, raw`\01`, raw`\08`, raw`\8`, raw`\9`, raw`\377`, raw`\400`, raw`[\1]`, raw`[\00]`, raw`[\8]`, raw`(a)\2`, raw`\2(a)`, raw`(?:a)\1`, raw`(a)[\1]`, raw`((((((((a))))))))\9`, raw`[\B]`, raw`[\a]`, raw`\u{110001}`,
      ],
      '': ['\\', 'a\\', raw`[\]`, raw`(\)`, raw`[a\]`],
    },
  },
}

// Every construct that can bind `item`, crossed with every way of reading it.
function* shadowing() {
  const binders = {
    'block-const': use => `{ const item = 'inner'; seen.push(show(${use})); }`,
    'block-let': use => `{ let item; item = 'set'; seen.push(show(${use})); item = null; }`,
    'block-function': use => `{ seen.push(show(${use})); function item() {} }`,
    'block-class': use => `{ class item {} seen.push(show(${use})); }`,
    'catch': use => `try { throw 'caught'; } catch (item) { seen.push(show(${use})); }`,
    'catch-pattern': use => `try { throw { item: 'deep' }; } catch ({ item }) { seen.push(show(${use})); }`,
    'for-let': use => `for (let item = 0; item < 2; item++) seen.push(show(${use}));`,
    'for-of': use => `for (const [item] of [['p'], ['q']]) { seen.push(show(${use})); }`,
    'for-in': use => `for (const item in { left: 1, right: 2 }) seen.push(show(${use}));`,
    'parameter': use => `(function (item) { seen.push(show(${use})); })('argument');`,
    'arrow-pattern': use => `(({ item = 'default' }) => seen.push(show(${use})))({});`,
    'rest': use => `((first, ...[item]) => { seen.push(first, show(${use})); })(1, 'rest');`,
    'function-name': use => `(function item() { seen.push(show(${use})); })();`,
    'class-name': use => `new (class item { run() { seen.push(show(${use})); } })().run();`,
    'switch': use => `switch (0) { case 0: let item; case 1: item = 'cased'; seen.push(show(${use})); }`,
    'nested-var': use => `(() => { if (true) { var item = 'var'; } seen.push(show(${use})); })();`,
    'generator': use => `seen.push(...(function* (item) { yield show(${use}); })('yielded'));`,
    'static-block': use => `(class { static { var item = 'static'; seen.push(show(${use})); } });`,
    'label': use => `item: { seen.push(show(${use})); break item; }`,
  }
  const uses = [
    'item',
    '({ item }).item',
    '(() => item)()',
    '`<${typeof item}>`',
    '((next = item) => next)()',
    '[item].map(entry => { const item = 0; return entry; })[0]',
    '(({ item: other }) => other)({ item })',
    `eval('item')`,
    '(function () { return typeof item; var item; })()',
    'new (class { item = item; })().item',
    '(() => { try { throw item; } catch (item) { return item; } })()',
  ]
  for (const [[name, bind], use] of product(Object.entries(binders), uses)) {
    yield valid(`scope/shadow-${name}`, `
const show = value => typeof value === 'function' ? 'function' : value;
function probe(item) {
  const seen = [];
  const outer = () => item;
  ${bind(use)}
  seen.push(outer(), item);
  return seen;
}
export default probe('outer');`)
  }

  const captures = [
    `for (let i = 0; i < 3; i++) reads.push(() => i);`,
    `for (var i = 0; i < 3; i++) reads.push(() => i);`,
    `for (let i = 0; i < 3; reads.push(() => i), i++);`,
    `for (let i = 0, read = () => i; i < 2; i++) reads.push(read);`,
    `for (let i = 0; i < 3; i++) { let i = 'body'; reads.push(() => i); }`,
    `for (let i = 0; i < 4; i++) { reads.push(() => i); i++; }`,
    `for (const i of [1, 2]) { reads.push(() => i); }`,
    `for (var i of [1, 2]) { reads.push(() => i); }`,
    `for (const i in 'ab') { var last = i; reads.push(() => i + last); }`,
    `for (let [i, j] = [0, 9]; i < j; i += 4, j--) reads.push(() => [i, j]);`,
    `let i = 0; while (i < 3) { const copy = i++; reads.push(() => [copy, i]); }`,
    `let i = 0; do { let twice = i * 2; reads.push(() => twice++); } while (++i < 3);`,
  ]
  for (const loop of captures) {
    yield valid('scope/loop-capture', `const reads = [];\n${loop}\nexport default [reads.map(read => read()), reads.map(read => read())];`)
  }
}

function* hoisting() {
  const declarations = {
    let: `let thing = 'ready';`,
    const: `const thing = 'ready';`,
    var: `var thing = 'ready';`,
    function: `function thing() {}`,
    class: `class thing {}`,
    destructured: `const { thing } = { thing: 'ready' };`,
  }
  const accesses = [
    decl => `log(() => thing); ${decl} log(() => thing);`,
    decl => `log(() => typeof thing); ${decl}`,
    decl => `const read = () => thing; log(read); ${decl} log(read);`,
    decl => `log(() => typeof missing); { log(() => thing); ${decl} } log(() => typeof thing);`,
    decl => `switch (2) { case 1: ${decl} break; case 2: log(() => thing); }`,
    decl => `log(() => ((value = thing) => value)()); ${decl} log(() => ((value = thing) => value)());`,
    decl => `log(() => { if (false) { ${decl} } return typeof thing; });`,
  ]
  for (const [[kind, decl], access] of product(Object.entries(declarations), accesses)) {
    yield valid(`scope/hoist-${kind}`, `
const out = [];
const log = read => {
  try { const value = read(); out.push(typeof value === 'function' ? 'function' : value ?? 'nullish'); }
  catch (error) { out.push(error.name); }
};
(() => { ${access(decl)} })();
export default out;`)
  }
  const selfs = [
    `(() => { let x = x; })`,
    `(() => { const x = (() => x)(); })`,
    `(() => { let x = 1; { let x = x + 1; } })`,
    `(() => { let x = 1; for (const x of [x]) {} })`,
    `(() => { for (let x = x; ;) {} })`,
    `(() => { class X extends X {} })`,
    `(() => { class X { static self = X === undefined; } return X.self; })`,
    `(() => { class X { [X] = 1; } })`,
    `(() => { const [x, y = x] = [1]; return y; })`,
    `(() => { const [x = y, y] = [undefined, 1]; return x; })`,
    `(() => { x = 1; let x; })`,
    `(() => { const x = 1; x = 2; })`,
    `(() => { const x = 1; x ||= 2; return x; })`,
    `(() => { const x = 1; x &&= 2; })`,
    `(() => { for (const x = 0; x < 1; x++) {} })`,
    `(() => { const f = function f() { f = 1; }; f(); })`,
    `(() => { class X { static { X = 1; } } })`,
    `(() => { undeclaredBinding = 1; })`,
    `(() => { var x = 1; var x; return x; })`,
    `(() => { var f = 1; function f() {} return typeof f; })`,
    `(() => { function f() { return 1; } function f() { return 2; } return f(); })`,
    `(() => { { function f() {} } return typeof f; })`,
  ]
  for (const fn of selfs) {
    yield valid('scope/self-reference', `let result;\ntry { result = ['value', ${fn}()]; } catch (error) { result = ['error', error.name]; }\nexport default result;`)
  }
}

function* parameters() {
  // [parameters, body returning plain data, arguments]
  const signatures = [
    ['a, b = a', 'return [a, b];', '1'],
    ['a = 1, b = () => a', 'a = 5; return [a, b()];', ''],
    ['a = 1, read = () => a', 'var a; const before = a; a = 9; return [before, a, read()];', ''],
    ['a, write = () => { a = 7; }', 'var a; write(); return a;', '3'],
    ['{ a, b = a } = { a: 4 }', 'return [a, b];', ''],
    ['{ a: { b = 2 } = {}, ...a }', 'return [a, b];', '{ a: undefined, c: 3, d: 4 }'],
    ['[a, , b = a, ...c]', 'return [a, b, c];', '[1, 2, undefined, 4, 5]'],
    ['a, ...{ length: b, 0: c = a }', 'return [a, b, c];', '1, undefined, 3'],
    ['a = 1, b = 2, ...c', 'return [a, b, c];', 'null, undefined, 3'],
    ['a = (() => { var b = 3; return b; })(), b = a', 'return [a, b];', ''],
    ['a, b = (a = 6, a + 1)', 'return [a, b];', '1'],
    ['a = b, b = 1', 'return [a, b];', ''],
    ['{ [`k${1}`]: a, ["b"]: b = a }', 'return [a, b];', '{ k1: 8 }'],
    ['a, b = function a() { return typeof a; }', 'return [a, b()];', '0'],
    ['a = { b: 1 }, { b } = a', '{ let a = b; b = a + 1; } return [a, b];', ''],
    ['a, b = eval("a")', 'return [a, b];', '"seen"'],
    ['a = class { static b = 4; }, b = a.b', 'return b;', ''],
  ]
  const kinds = {
    function: (p, b, a) => `result = (function (${p}) { ${b} })(${a});`,
    arrow: (p, b, a) => `result = ((${p}) => { ${b} })(${a});`,
    method: (p, b, a) => `result = ({ run(${p}) { ${b} } }).run(${a});`,
    async: (p, b, a) => `result = await (async (${p}) => { ${b} })(${a});`,
    generator: (p, b, a) => `result = (function* (${p}) { ${b} })(${a}).next().value;`,
    constructor: (p, b, a) => `class Built { constructor(${p}) { this.out = (() => { ${b.replaceAll('var a;', '')} })(); } } result = new Built(${a}).out;`,
    private: (p, b, a) => `class Hidden { static #run(${p}) { ${b} } static go() { return Hidden.#run(${a}); } } result = Hidden.go();`,
  }
  for (const [[kind, wrap], [params, body, args]] of sample(Object.entries(kinds), signatures)) {
    yield valid(`parameters/${kind}`, `let result;\ntry {\n  ${wrap(params, body, args)}\n} catch (error) { result = error.name; }\nexport default result;`)
  }
  const details = [
    'function f(a, b = 1, c) { return f.length; } export default f();',
    'function f({ a }, [b], ...c) { return f.length; } export default f({}, []);',
    'function f(a) { a = 2; return [arguments[0], a, arguments.length]; } export default f(1, 9);',
    'function f(a, b = arguments.length) { return b; } export default [f(), f(1), f(1, undefined, 3)];',
    'function f() { return (() => arguments[0])("inner"); } export default f("outer");',
    'function f(a = this.value) { return a; } export default f.call({ value: 3 });',
    'function f(a = new.target === undefined) { return a; } export default f();',
    'const log = []; const n = v => (log.push(v), v); (function (a = n(1), { [n("k")]: b = n(2) } = n({}), c = n(3)) {})(); export default log.map(v => typeof v);',
    'const f = (a, a2 = a => a * 2) => a2(a); export default f(4);',
    'const f = (a) => (b = a) => (a = b) => [a, b]; export default [f(1)()(), f(1)(2)(3)];',
    'const f = a => b => c => a + b + c; export default f`1``2``3`.length;',
    'const f = async => async; export default f(3);',
    'const f = (async) => ({ async }); export default f(3);',
    'const f = (a,) => a; export default f(1,);',
    'const f = () => ({}); const g = () => {}; export default [typeof f(), typeof g()];',
    'const f = () => { label: 1 }; export default f() === undefined;',
    'const f = a => a ? b => b : c => -c; export default [f(1)(2), f(0)(2)];',
    'const f = ({}) => 1; const g = ([]) => 2; export default [f(0), g("")];',
  ]
  for (const source of details) yield valid('parameters/details', source)
}

function* destructuring() {
  // [pattern, value]; the names are always a, b, c and d.
  const patterns = [
    ['{ a, b }', '{ a: 1, b: 2 }'],
    ['{ a = 5, b = a }', '{ a: undefined }'],
    ['{ a: b, b: a }', '{ a: 1, b: 2 }'],
    ['{ a, ...b }', '{ a: 1, x: 2, y: 3 }'],
    ['{ [key]: a, ...b }', '{ dynamic: 1, x: 2 }'],
    ['{ [key + "2"]: { a } = { a: "fallback" } }', '{}'],
    ['{ "quoted key": a, 0: b, 1.5: c }', '{ "quoted key": 1, 0: 2, 1.5: 3 }'],
    ['{ a: { b: { c: [d] } } }', '{ a: { b: { c: [4] } } }'],
    ['[a, b]', '"xy"'],
    ['[, a, , b]', '[1, 2, 3, 4]'],
    ['[a, ...b]', 'new Set([1, 2, 3])'],
    ['[a, ...[b, ...c]]', '[1, 2, 3, 4]'],
    ['[a, ...{ length: b, [0]: c }]', '[1, 2, 3]'],
    ['[a = 1, [b = a, c = b] = []]', '[]'],
    ['[{ a }, { a: b }]', '[{ a: 1 }, { a: 2 }]'],
    ['{ a = () => b, b = 1 }', '{ a: 3 }'],
    ['{ length: a, [a - 1]: b }', '"word"'],
    ['{ a: [b, { c = b }] = [7, {}], ...d }', '{ e: 1 }'],
    ['[a = null ?? 3, b = (1, 2)]', '[]'],
    ['{ if: a, class: b, default: c }', '{ if: 1, class: 2, default: 3 }'],
  ]
  const contexts = {
    const: (p, v) => `const ${p} = ${v}; keep(${probe});`,
    var: (p, v) => `(() => { var ${p} = ${v}; keep(${probe}); })();`,
    assignment: (p, v) => `const source = ${v}; let a, b, c, d; const same = (${p} = source); keep([same === source, ${probe}]);`,
    parameter: (p, v) => `((${p}) => keep(${probe}))(${v});`,
    'for-of': (p, v) => `for (const ${p} of [${v}, ${v}]) keep(${probe});`,
    'for-assign': (p, v) => `let a, b, c, d; for (${p} of [${v}]) keep(${probe});`,
    catch: (p, v) => `try { throw ${v}; } catch (${p}) { keep(${probe}); }`,
  }
  const probe = `[typeof a === 'undefined' ? '-' : a, typeof b === 'undefined' ? '-' : b, typeof c === 'undefined' ? '-' : c, typeof d === 'undefined' ? '-' : d]`
  for (const [[context, wrap], [pattern, value]] of sample(Object.entries(contexts), patterns)) {
    yield valid(`destructuring/${context}`, `const key = 'dynamic';\nconst out = [];\nconst keep = value => out.push(value);\n{ ${wrap(pattern, value)} }\nexport default out;`)
  }
  const effects = [
    `let a = 1, b = 2; [a, b] = [b, a]; export default [a, b];`,
    `let a = 1, b = 2\n;[a, b] = [b, a]\nexport default [a, b]`,
    `const o = {}; ({ x: o.a, y: o['b'], ...o.rest } = { x: 1, y: 2, z: 3 }); export default o;`,
    `const o = []; [o[1], o[0], ...o[2]] = 'abcd'; export default o;`,
    `const o = {}; [(o.a), (o.b)] = [1, 2]; export default o;`,
    `let a; ({ a: (a) } = { a: 3 }); export default a;`,
    `let a, b; a = { b } = { b: 2, c: 3 }; export default [a, b];`,
    `let a, b; ({ a } = [b] = Object.assign([4], { a: 5 })); export default [a, b];`,
    `const log = []; const at = n => (log.push(n), { set v(x) { log.push([n, x]); } }); [at('l').v, at('r').v = 9] = [1]; export default log;`,
    `const log = []; const k = n => (log.push(n), n); const { [k('a')]: x = k('dx'), [k('b')]: y = k('dy') } = { b: 1 }; export default [log, x, y];`,
    `const log = []; const it = { [Symbol.iterator]() { return { next() { log.push('next'); return { value: 1, done: false }; }, return() { log.push('return'); return {}; } }; } }; const [x, , y] = it; export default [log, x, y];`,
    `const log = []; function* g() { try { yield 1; yield 2; } finally { log.push('closed'); } } const [first] = g(); const [...all] = g(); export default [log, first, all];`,
    `const {} = 1; const [] = ''; let error; try { const {} = null; } catch (e) { error = e.name; } export default error;`,
    `let error; try { const [a] = {}; } catch (e) { error = e.name; } export default error;`,
    `const { a: { b } = { b: 1 } } = {}; let error; try { const { a: { b } } = {}; } catch (e) { error = e.name; } export default [b, error];`,
    `const source = { get a() { this.n = (this.n ?? 0) + 1; return this.n; } }; const { a, a: b, a: c } = source; export default [a, b, c];`,
    `const { ...copy } = { a: 1, get b() { return 2; } }; copy.b = 5; export default copy;`,
    `const proto = { inherited: 1 }; const { inherited, ...own } = Object.create(proto, { x: { value: 1, enumerable: true }, y: { value: 2 } }); export default [inherited, own];`,
  ]
  for (const source of effects) yield valid('destructuring/effects', source)
}

function* contextualNames() {
  const names = ['async', 'of', 'get', 'set', 'from', 'as', 'type', 'accessor', 'using', 'meta', 'defer', 'source', 'require', '__proto__']
  const places = [
    n => `let ${n} = 1; ${n} = ${n} + 1; ${n}++; export default [${n}, { ${n} }.${n}];`,
    n => `const twice = ${n} => ${n} * 2; const later = async ${n} => ${n} + 1; export default [twice(4), await later(4)];`,
    n => `function ${n}(${n}) { return ${n} ?? 'none'; } export default [${n}(3), ${n}\n(4), ${n}()];`,
    n => `let count = 0; ${n}: for (;;) { while (true) { if (++count > 3) break ${n}; continue ${n}; } } export default count;`,
    n => `const { ${n} = 4, ...rest } = { other: 1 }; const [{ ${n}: moved }] = [{ ${n}: 6 }]; export default [typeof ${n}, rest, typeof moved];`,
    n => `class ${n} { ${n} = 1; static ${n}() { return typeof ${n}; } } export default [new ${n}().${n}, ${n}.${n}()];`,
    n => `class Host { static ${n}\n= 2; get ${n}() { return 3; } set ${n}(${n}) { this.got = ${n}; } } const host = new Host; host.${n} = 5; export default [Host.${n}, host.${n}, host.got];`,
    n => `let ${n} = [[7]]; let result = ${n}\n[0]\n[0]; for (${n}.last of [8, 9]); export default [result, ${n}.last];`,
    n => `var ${n}; const keys = []; for (${n} in { p: 1, q: 2 }) keys.push(${n}); export default [keys, ${n}\n/ 2 / 1, typeof ${n}];`,
  ]
  for (const [name, place] of sample(names, places)) yield valid(`names/contextual-${name}`, place(name))

  const identifiers = [
    raw`const \u0061bc = 1; export default [abc, { \u{61}bc }.abc];`,
    `const café = 'é', ℵ = 1, 变量 = 2; export default { café, ℵ, 变量 };`,
    `const 𠮷 = 1; export default { 𠮷 }.𠮷 + 𠮷;`,
    `const a\u200d = 1, a = 2; export default [a\u200d, a];`,
    `const $ = 1, _ = 2, $$ = 3, _$ = 4; export default [$, _, $$, _$];`,
    raw`const o = { \u0069f: 1, cl\u0061ss: 2 }; export default [o.if, o.\u0063lass];`,
    `const o = { if: 1, new: 2, typeof: 3, null: 4, true: 5 }; export default o.if + o.new * o.typeof - o.null / o.true;`,
    `const o = { in: 1, of: 2, instanceof: 3 }; export default ['in' in o, o.in in [0, 1], o.instanceof instanceof Object];`,
    raw`class C { #\u{61} = 1; read() { return this.#a; } } export default new C().read();`,
    raw`const \u{61} = 'x'; export default \u{61} in { x: 1 };`,
    raw`const run = (value, key) => { const \u{62}cd = value; return [bcd in key, typeof \u0061, typeof \u{62}]; }; export default run('x', { x: 1 });`,
    raw`const run = __pr\u006fto__ => ({ __pr\u006fto__ }); export default Object.keys(run(null));`,
    raw`const run = value => { l\u006fop: for (;;) { for (;;) { value += 1; break loop; } } return value; }; export default run(1);`,
    `const undefined_ = void 0, NaN_ = 0 / 0; export default [undefined_ === undefined, NaN_ !== NaN_, 1 / 0 === Infinity];`,
    `export default ((undefined, NaN, Infinity) => [undefined, NaN, Infinity, void 0 === undefined, 1 / 0 === Infinity])(1, 2, 3);`,
    `const read = (Object) => ({ Object, plain: {} }); export default read('shadow');`,
  ]
  for (const source of identifiers) yield valid('names/identifiers', source)
}

function* manglePressure() {
  // Renaming a local to a free name in the same reach changes the answer.
  const reaches = [
    f => `function run(first, second) { return [first, second, typeof ${f}]; } export default run(1, 2);`,
    f => `const run = first => { const second = first + 1; return () => [second, typeof ${f}]; }; export default run(1)();`,
    f => `const run = first => { { let inner = first; { let ${f} = 'own'; first = inner + ${f}; } } return [first, typeof ${f}]; }; export default run('x');`,
    f => `const run = (longName, other = typeof ${f}) => { var third = longName; return [third, other]; }; export default run(1);`,
    f => `const run = longName => { try { ${f}; } catch (problem) { return [longName, problem.name]; } }; export default run(1);`,
    f => `class Longer { static kept = 3; static read(argument) { return [Longer.kept, argument, typeof ${f}]; } } export default Longer.read(1);`,
    f => `const run = longName => { const ${f} = longName; return (otherName => [otherName, ${f}, { ${f} }.${f}])(5); }; export default run(1);`,
  ]
  for (const [free, reach] of product(['a', 'b', 'e', 't', '_', '$'], reaches)) yield valid('mangle/free-name', reach(free))

  const many = (count, name) => Array.from({ length: count }, (_, i) => name(i))
  for (const count of [27, 55, 70]) {
    const names = many(count, i => `local${i}`)
    const sum = names.join(' + ')
    yield valid('mangle/many-parameters', `const run = (${names.join(', ')}) => ${sum}; export default run(${many(count, i => i).join(', ')});`)
    yield valid('mangle/many-locals', `function run(seed) { ${names.map((n, i) => `let ${n} = seed + ${i};`).join(' ')} return [${names.join(', ')}]; } export default run(1);`)
    yield valid('mangle/many-functions', `const run = () => { ${names.map((n, i) => `function ${n}() { return ${i ? `${names[i - 1]}() + 1` : 0}; }`).join(' ')} return ${names.at(-1)}(); }; export default run();`)
    yield valid('mangle/deep-scopes', `export default ${names.map((n, i) => `(${n} => `).join('')}[${names.join(', ')}]${names.map((_, i) => `)(${count - i})`).join('')};`)
    yield valid('mangle/many-privates', `class C { ${names.map((n, i) => `#${n} = ${i};`).join(' ')} all() { return [${names.map(n => `this.#${n}`).join(', ')}]; } } export default new C().all();`)
    yield valid('mangle/shorthand', `const run = (${names.join(', ')}) => ({ ${names.join(', ')} }); export default run(${many(count, i => i * 2).join(', ')});`)
  }
  const traps = [
    `function run(value) { if (value) { var kept = 1; } { let other = 2; kept += other; } return kept; } export default run(true);`,
    `function run() { try { throw 1; } catch (problem) { var problem = 2; } return problem; } export default run() === undefined;`,
    `function run(list) { for (var index in list) { let index = 'x'; list[0] = index; } return [index, list]; } export default run([1, 2]);`,
    `const run = function self(depth) { const again = self; return depth ? again(depth - 1) : typeof self; }; export default run(3);`,
    `const run = function self() { var self = 'local'; return self; }; export default run();`,
    `const run = function self(self) { return self; }; export default run('param');`,
    `const run = function self() { { function self() { return 'block'; } return self(); } }; export default run();`,
    `const Kept = class Inner { static make() { return new Inner() instanceof Kept; } }; export default Kept.make();`,
    `let Outer = class Inner { static self() { return Inner === Outer; } }; const Before = Outer; Outer = null; export default Before.self();`,
    `class Named { static same(other) { return Named === other; } } const Alias = Named; Named = undefined; export default Alias.same(Alias);`,
    `outer: for (const outer of [1, 2]) { inner: for (const inner of [3, 4]) { if (inner === 4) continue outer; var last = [outer, inner]; } } export default last;`,
    `const run = (one, two) => { const box = { one, two: one, ['two' + 1]: two }; const { one: two2, two: one2 } = box; return [two2, one2, box]; }; export default run(1, 2);`,
    `const make = () => { let count = 0; return { up: () => ++count, get count() { return count; } }; }; const one = make(), two = make(); one.up(); one.up(); two.up(); export default [one.count, two.count];`,
    `const run = (value) => { const first = value++; const second = value; return [first, second, value]; }; export default run(1);`,
    `const run = (value) => { const before = value; value = 9; return [before, value]; }; export default run(1);`,
    `const log = []; const note = v => (log.push(v), v); const run = () => { const x = note('x'); const y = note('y'); return [y, x]; }; export default [run(), log];`,
    `const box = { n: 1 }; const run = () => { const n = box.n; box.n = 2; return n; }; export default [run(), box.n];`,
    `const run = () => { const unused = (() => { throw 1; }); let effect = 0; const dropped = effect++; return effect; }; export default run();`,
    `let hits = 0; const box = { get touch() { hits++; return 1; } }; box.touch; void box.touch; !box.touch; export default hits;`,
    `const run = value => { if (value) return 'yes'; else { if (value === 0) return 'zero'; } return 'no'; }; export default [run(1), run(0), run('')];`,
    `const run = (a, b, c) => { if (a) if (b) return 1; else return 2; if (c) { if (b) return 3; } else return 4; return 5; }; export default [run(1, 1), run(1), run(0, 1, 1), run(0, 0, 0), run(0, 0, 1)];`,
    `const run = a => { if (a) { for (;;) if (a) break; else a = 1; } else return 0; return a; }; export default [run(0), run(2)];`,
    `const run = a => { if (a) while (a--) if (a == 1) return 'one'; else; else return 'none'; return 'end'; }; export default [run(0), run(1), run(3)];`,
    `const run = a => { if (a) do a--; while (a); else a = 'else'; return a; }; export default [run(0), run(2)];`,
    `const run = a => { if (a) label: if (a > 1) break label; else return 'one'; else return 'zero'; return 'many'; }; export default [run(0), run(1), run(2)];`,
    `const run = a => { if (a) try { throw a; } catch { a = 'c'; } else a = 'e'; return a; }; export default [run(0), run(1)];`,
  ]
  for (const source of traps) yield valid('mangle/traps', source)
}

function* evals() {
  const places = {
    function: code => `const run = function (local) { let other = 2; const got = ${code}; return [got, local, other]; }; result = run('kept');`,
    arrow: code => `const run = (local, other = 2) => [${code}, local, other]; result = run('kept');`,
    block: code => `{ const other = 2; let local = 'kept'; { let hidden = local; result = [${code}, local, other, hidden]; } }`,
    default: code => `const run = (local, other = 2, got = ${code}) => [got, local, other]; result = run('kept');`,
    field: code => `let local = 'kept', other = 2; class Host { got = ${code}; } result = [new Host().got, local, other];`,
    static: code => `let local = 'kept', other = 2; class Host { static got; static { this.got = ${code}; } } result = [Host.got, local, other];`,
    generator: code => `const run = function* (local) { const other = 2; yield ${code}; yield [local, other]; }; result = [...run('kept')];`,
    catch: code => `try { throw 'kept'; } catch (local) { const other = 2; result = [${code}, local, other]; }`,
    nested: code => `const run = local => { const other = 2; const deep = () => { const local2 = local; return (() => ${code})(); }; return [deep(), local, other]; }; result = run('kept');`,
  }
  const codes = [
    `eval('local + other')`,
    `eval('local = "changed"')`,
    `eval('var made = other; made') + typeof made`,
    `eval('(() => { let local = other; return local; })()')`,
    `(0, eval)('typeof local')`,
    `eval?.('typeof other')`,
    `eval('eval("typeof local")')`,
  ]
  for (const [[place, wrap], code] of product(Object.entries(places), codes)) yield valid(`eval/${place}`, `let result;\n${wrap(code)}\nexport default result;`)
  const others = [
    `const secret = 1; const direct = eval; export default [eval('typeof secret'), direct('typeof secret')];`,
    `const secret = 1; export default new Function('return typeof secret')();`,
    `const secret = 1; export default new Function('longName', 'return longName + 1')(4);`,
    `const run = (eval_, longName) => eval_('typeof longName'); export default run(eval, 1);`,
    `const secret = 3; const run = longName => { const name = 'long' + 'Name'; return eval(name) + eval('secret'); }; export default run(4);`,
    `function run() { return eval('arguments.length'); } export default run(1, 2, 3);`,
    `function Run() { this.x = 4; this.got = eval('this.x'); } export default new Run().got;`,
    `class P { hi() { return 'p'; } } class C extends P { hi() { return eval('super.hi()') + 'c'; } } export default new C().hi();`,
    `class C { #hidden = 5; read() { return eval('this.#hidden'); } } export default new C().read();`,
    `function Run() { return { made: eval('new.target === Run') }; } export default new Run().made;`,
    `let result; try { eval('let = 1'); } catch (error) { result = error.name; } export default result;`,
    `export default [eval('1;;;;'), eval('{}'), eval('({})'), eval('if (1) 2; else 3'), eval('var x = 1')];`,
    `export default eval('do { 5; break; } while (0)');`,
    `export default eval(\`\${1 + 1} * 3 // comment\`);`,
  ]
  for (const source of others) yield valid('eval/details', source)
}

function* lineBreaks() {
  const heads = ['fn', '(fn)', 'box.fn', `box['fn']`, '[fn][0]', '(() => fn)()', 'box?.fn', 'new Maker()', 'slot = fn']
  const tails = ['(1, 2)', '[0]', '`text`', '.tag', '?.tag', '+ 1', '- 1', '/ 2 / 1', '* 2', '? "yes" : "no"', '?? "none"', 'in table', 'instanceof Function', '++count', '--count', ';[count] = [5]', '!count', 'async () => {}']
  for (const [head, tail] of sample(heads, tails)) {
    if (head === 'box?.fn' && tail === '`text`') continue // Early error: a tag cannot follow an optional chain.
    yield valid('asi/continuation', `
let count = 0, slot;
const fn = Object.assign(function (...args) { return ['called', args.length]; }, { 0: 'zero', tag: 'tag', valueOf: () => 12, toString: () => 'fn' });
function Maker() { return fn; }
const box = { fn }, table = { fn: 1 };
const result = ${head}
${tail}
export default [typeof result === 'function' ? 'function' : result, count, typeof slot]`)
  }

  // After each ending the parser must decide whether the next line starts a statement.
  const endings = ['{ note(0) }', 'if (g) { note(0) }', 'if (!g) note(0); else { note(1) }', 'function inner() {}', 'class Inner {}', 'x = {}', 'x = function () { return [3] }', 'x = class {}', 'x = () => {}', 'do note(0); while (!g)', 'while (!g) {}', 'x = g', 'x = [6]', 'label: { break label }', 'switch (g) {}', 'try {} catch {}', 'x = `t`', 'x = g++', 'var x2', 'import.meta']
  const starts = ['/a/g.test("a")', '(note)("paren")', '[1, 2].forEach(note)', '+note("plus")', '`template`', '!note("bang")', '++g']
  for (const [ending, start] of sample(endings, starts)) {
    if (ending === 'x = () => {}' && /^[(/[`+]/.test(start) && start !== '++g') continue // An arrow body ends the expression.
    if (ending === 'x = g++' && /^[(`[]/.test(start) || ending === 'var x2' && !/^[!]|\+\+/.test(start)) continue
    yield valid('asi/statement-end', `
const seen = [];
const note = (value, index) => { seen.push(value); return 4; };
let g = 2, x;
const a = 8;
try {
  ${ending}
  ${start}
} catch (error) { seen.push(error.name) }
export default [seen, g, ['function', 'object'].includes(typeof x) ? typeof x : x]`)
  }

  const restricted = [
    `const f = () => { return\n1 }\nexport default f() === undefined`,
    `const f = () => { return /* same\nline */ 1 }\nexport default f() === undefined`,
    `const f = () => { return ( // note\n1 ) }\nexport default f()`,
    `const f = () => { return 1\n+ 1 }\nexport default f()`,
    `const f = () => { return\u20281 }\nexport default f() === undefined`,
    `const f = () => { return a\n++\nb; }; let a = 1, b = 1; export default [f(), a, b]`,
    `let a = 1, b = 5\na\n++\nb\nexport default [a, b]`,
    `let a = 1, b = 5\na\n--\nb\nexport default [a, b]`,
    `let n = 0; for (;;) { if (n++ > 2) break\n; else continue\n; }\nexport default n`,
    `let n = 0; a: for (;;) { for (;;) { n++; if (n > 2) break a\nbreak\na } }\nvar a\nexport default n`,
    `let seen = []; a: for (const x of [1, 2]) { for (const y of [3, 4]) { seen.push(x * y); continue\na } }\nvar a; export default seen`,
    `function* g() { const got = yield\n1; return [got] }\nconst it = g(); const first = it.next(); export default [first.value === undefined, it.next(6).value]`,
    `function* g() { yield\n/a/g; return 1 } const a = 1; let out = 'x'; try { out = [...g()].length } catch (e) { out = e.name } export default out`,
    `const async = 1\nasync\nfunction f() { return 2 }\nexport default f()`,
    `let async = 1; const f = async\nexport default f`,
    `var let_ = 1\nvar yield_ = 2\nexport default let_ + yield_`,
    `class A { x\ny = 2\nz }\nexport default Object.keys(new A)`,
    `class A { get\nx() { return 1 } }\nexport default new A().x`,
    `class A { static\nx = 1 }\nexport default A.x`,
    `class A { get\n= 1\nset\n= 2 }\nexport default { ...new A }`,
    `class A { async\nx() { return 1 } }\nexport default [new A().x(), 'async' in new A]`,
    `class A { x = 1;['y'] = 2; *z() {} }\nexport default { ...new A }`,
    `class A { x = [5]\n[0]\ny = 1 }\nexport default { ...new A }`,
    `class A { static x; static\nstatic\n= 3 }\nexport default [Object.keys(A), A.static]`,
    `class A { a = 1\n'b' = 2\n3 = 3\n#c = 4\nc() { return this.#c } }\nconst o = new A; export default [{ ...o }, o.c()]`,
    `class A { async\n*x() { yield 1 } get\n*y() { yield 2 } }\nconst o = new A; export default [{ ...o }, ...o.x(), ...o.y()]`,
    `do ; while (0) var after = 1\nexport default after`,
    `let i = 0; do i++; while (i < 3) i += 10\nexport default i`,
    `if (0); else var x = 1\nexport default x`,
    `for (var i = 0; i < 2; i++)\n;\nexport default i`,
    `var x = 1; { x = 2 } { x += 1 }\nexport default x`,
    `var f = () => {}\n/x/g.test('x')\nexport default typeof f`,
    `let r; try { throw\u0020new\nError } catch (e) { r = e.name }\nexport default r`,
    `;;;{};export default 1;;`,
    `const a = 1 // trailing \u2028const b = 2\nexport default b + a`,
    `const o = { a: 1 }\nconst { a } = o\n;({ a: o.b } = { a })\nexport default o`,
    `let a = 1, b = a\n;(() => { b = 3 })()\nexport default [a, b]`,
    `const x = 5\nexport default x\n/ 5`,
    `var a = 1\r\nvar b = 2\rvar c = a\u2029+ b\nexport default c`,
  ]
  for (const source of restricted) yield valid('asi/restricted', source)
}

function* slashes() {
  const bodies = [raw`/[/]+/g`, raw`/\/\*|[*]\//`, raw`/['"${'`'}]|\u{2F}/u`, raw`/(?<n>[\]/])\k<n>/y`, raw`/=|}|\)/`]
  // Each puts a regexp literal where a division would be a misreading.
  const spots = [
    r => `const out = String(${r}.flags + ${r}.test(text));`,
    r => `const out = [1, ${r}, 2][1].source;`,
    r => `const out = !${r}.test(text);`,
    r => `const out = text && ${r}.test(text) || ${r}.source;`,
    r => `const out = text ? ${r}.flags : ${r}.source;`,
    r => `const out = typeof ${r} + typeof/**/${r}.source;`,
    r => `const out = { ${r.includes('g') ? 'get value() { return' : 'value() { return'} ${r}.source } }; `,
    r => `const read = () => ${r}; const out = read().source;`,
    r => `let out; if (text) ${r}.test(text) ? out = 1 : out = 2; else ${r}.exec('');`,
    r => `let out = 0; { } ${r}.test(text) && out++;`,
    r => `let out; switch (true) { case ${r}.test(text): out = 'hit'; break; default: ${r}; out = 'miss'; }`,
    r => 'const out = `${' + r + '.source}/${' + r + '.flags}`;',
    r => `const out = [...function* () { yield ${r}.source; yield* ${r}[Symbol.matchAll]('//'); }()].map(String);`,
    r => `const out = (await ${r}).source;`,
    r => `const out = 'source' in ${r} && ${r} instanceof RegExp;`,
    r => `let out = 'x'; do ${r}.lastIndex; while (${r}.test('')) ; out += ${r}.flags;`,
    r => `const out = []; for (const part of ${r}.source) out.push(part);`,
    r => `const out = 8 / 2 / ${r}.source.length;`,
    r => `const out = text.replace(${r}, '<$&>').split(${r});`,
    r => `const out = (void ${r}, delete ${r}.missing, ${r}.sticky);`,
  ]
  for (const [spot, body] of sample(spots, bodies)) {
    const code = spot(body)
    yield valid('slash/regexp', `const text = 'a//b/*c*/ "}" ]/]/ =';\n${code}\nexport default typeof out === 'object' && !Array.isArray(out) ? 'object' : out;`)
  }
  const operands = ['n', '(n)', 'list[0]', '{ valueOf: () => 8 }.valueOf()', '24', '2.4e1', '.5', '5.', '0x18', `'24'`, '`24`', '/2/.lastIndex', 'n++', 'n--', 'box.return', 'box.if', 'null', 'true', 'this', 'function () {}', 'class {}', '[]', 'box?.of', '+n', 'typeof n']
  const divisions = [o => `${o} / g / i`, o => `${o}/g/i`, o => `${o} /* / */ / g // /\n / i`]
  for (const [operand, divide] of sample(operands, divisions)) {
    yield valid('slash/division', `let n = 24, g = 3, i = 2;\nconst list = [n], box = { return: 36, if: 48, of: 60 };\nconst result = ${divide(operand)};\nexport default [result, n];`)
  }
  const statements = [
    `let a = 8, g = 2; a /= g; a /=/=/.source.length; export default a;`,
    `const x = { a: 6 }, a = 3, g = 1; const r = x.a /a/g; export default r;`,
    `const f = v => v; const g = 2; export default f(8) /g/ 2;`,
    `const g = 2; let r = 0; if (g) /r/g.test('r') && r++; export default r;`,
    `const g = 2; let r = 0; while (r < 1) /r/g.test('r') && r++; export default r;`,
    `const g = 2, r = (g) /g/ g; export default r;`,
    'const g = 2; export default `${`${8}`/g/g}`;',
    `export default 1 /*a*/ / /*b*/ 2 //c\n/ 4;`,
    raw`export default /[\\/\]]/.test('/') && /\\\//.test('\\/');`,
    raw`export default [/a/.source, /\n/.source, /[^/]/.source, new RegExp('/').source, new RegExp('\n').source];`,
    raw`export default 'aBc'.match(/(?i:B)c/)?.[0] ?? null;`,
    raw`export default /[\p{L}--[a-z]]/v.test('a');`,
    raw`export default 'x1y22'.replace(/(?<d>\d+)/g, (...m) => '<' + m.at(-1).d + '>');`,
    raw`export default '2026-07'.match(/(?<y>\d{4})-(?<m>\d\d)|(?<m>\d\d)\/(?<y>\d{4})/).groups.m;`,
    raw`export default /(?<=\$)\d+(?!\d|%)/.exec('9% $42')[0];`,
    raw`export default /^.$/su.test('\u{1F600}') !== /^.$/s.test('\u{1F600}');`,
    raw`const re = () => /x/g; export default [re() === re(), re().lastIndex];`,
    `const re = /a/g; const hits = []; while (re.test('aba')) hits.push(re.lastIndex); export default hits;`,
    `const a = 4, script = 2; export default [a</script/.source.length, a</**/script];`,
  ]
  for (const source of statements) yield valid('slash/details', source)
}

function* operators() {
  const lefts = ['a', 'a++', 'a--', '+a', '-a', '1', '1.5', '~a']
  const middles = ['+', '-', '*', '%', '<', '>', '>>>', '&', '&&']
  const rights = ['+b', '-b', '++b', '--b', '!b', '~b', '- -b', '+ +b', '- --b', '+ ++b', '!--b', 'typeof b', 'void b']
  let turn = 0
  for (const [middle, right] of sample(middles, rights)) {
    const left = lefts[turn++ % lefts.length]
    yield valid('print/adjacent-operators', `let a = 5, b = 3;\nconst result = ${left} ${middle} ${right};\nexport default [result, a, b];`)
  }

  const binary = ['**', '*', '%', '+', '-', '<<', '<', '===', '&', '^', '|', '&&', '||', '??']
  for (let i = 0; i < binary.length; i++) {
    for (let j = i; j < binary.length; j++) {
      const [x, y] = [binary[i], binary[j]]
      yield valid('print/precedence', `
const run = (a, b, c) => [(a ${x} b) ${y} c, a ${x} (b ${y} c), (a ${y} b) ${x} c, a ${y} (b ${x} c)];
export default [run(7, 3, 2), run(0, 5, 1), run(-2, 2, 3)${/[?]/.test(x + y) ? ', run(null, 0, 4)' : ''}];`)
    }
  }
  const exact = [
    `const a = 3; export default [(-a) ** 2, -(a ** 2), (+a) ** 2, 2 ** -a, (a ** 2) ** 3, a ** 2 ** 3];`,
    `const a = 3; export default [(typeof a) ** 1, (!a) ** 2, (~a) ** 2, (void a) ** 0];`,
    `let a = 3; export default [a++ ** 2, ++a ** 2, a-- ** 2, a];`,
    `const f = async a => (await a) ** 2; export default await f(3);`,
    `export default [(-1) ** 2, -1 * -1, - -1, -(-1), +-1, -+1, 1 - -1, 1 + +1];`,
    `const a = 1, b = 2, c = 3; export default [a - (b - c), a - b - c, a / (b / c), a / b / c, a + (b + 'x'), a + b + 'x'];`,
    `const s = 's'; export default [s + (1 + 2), s + 1 + 2, (1 + 2) + s, 1 + (2 + s)];`,
    `const a = 0.1, b = 0.2, c = 0.3; export default [(a + b) + c, a + (b + c), (a * b) * c, a * (b * c)];`,
    `const a = 5; export default [!(a in [1]), !a in [1], !(a instanceof Object), -a in { '-5': 1 }];`,
    `const o = { x: 1 }; export default [typeof o.x, typeof (o).x, (typeof o).length, typeof typeof o, !typeof o];`,
    `let x = 1; const r = (x = 2, x + (x = 3), x); export default [r, x];`,
    `let x, y, z; x = y = z = 4; x += y -= z *= 2; export default [x, y, z];`,
    `const a = 1, b = 0; export default [a ? b ? 1 : 2 : 3, (a ? b : a) ? 1 : 2, a ? (b, 5) : 6];`,
    `const a = null, b = 0, c = 2; export default [(a ?? b) || c, a ?? (b || c), (a && b) ?? c, a && (b ?? c)];`,
    `const n = 10n; export default [n ** 2n, -n, n / 3n, n << 2n, BigInt.asUintN(4, ~n), n - -n].map(String);`,
    `export default [1 < 2 < 3, 3 > 2 > 1, 1 == 1 == 1, 2 == 2 == 2, (3 > 2) > 1];`,
    `export default [[] + [], [] + {}, ({}) + [], [] == false, [0] == false, +[], +[5], +{} !== +{}];`,
    `export default [null >= 0, null > 0, null == 0, undefined == null, NaN != NaN, '10' < '9', '10' < 9];`,
    `export default [0 === -0, Object.is(-0, 0), 1 / -0, -0 + 0, -0 - 0, -(0), 0 * -1].map(v => Object.is(v, -0) ? '-0' : v);`,
    `const log = []; const v = (n, r) => (log.push(n), r); v('a', 1) + v('b', 2) * v('c', 3); v('d', 0) && v('e'); v('f', null) ?? v('g', 1); export default log;`,
    `const log = []; const o = { get a() { log.push('get'); return { set b(v) { log.push('set' + v); } }; } }; o.a.b = (log.push('rhs'), 1); export default log;`,
    `let a = 1; const b = a+++a; const c = a---a; export default [a, b, c];`,
    `let x = 5; const seen = []; while (x --> 0) seen.push(x); export default seen;`,
    `const a = 1, b = 3; let c = 2; export default [a < !--c, c-- > b, c];`,
    `for (var i = ('x' in { x: 1 }) ? 1 : 0, r = []; i < 3; i++) r.push(i); export default r;`,
    `for (var f = () => { return 'x' in { x: 1 }; }, i = 0; i < 1; i++); export default f();`,
    `for (var f = (a = ('y' in {})) => a, i = [('z' in {})], n = 0; n < 1; n++); export default [f(), i];`,
    `export default ((a, b) => a, (a) => (a, 2))(1);`,
  ]
  for (const source of exact) yield valid('print/operators', source)
}

function* parentheses() {
  const forms = {
    sequence: '(0, box.fn)', assignment: '(slot = fn)', conditional: '(flag ? fn : null)', logical: '(flag && fn)', nullish: '(null ?? box.fn)',
    arrow: `(() => 'arrow')`, async: '(async () => 1)', function: `(function () { return typeof this; })`, class: '(class { static length = 2; })',
    object: '({ length: 4 })', await: '(await fn)', new: '(new Maker)',
  }
  const spots = [
    f => `${f}()`,
    f => `${f}.length`,
    f => `${f}?.[${f}.length]`,
    f => `new ${f}`,
    f => `new ${f}().constructor === Object`,
    f => `typeof ${f} + !${f}`,
    f => `${f} instanceof Function`,
    f => `[...[${f}], ${f}].length`,
    f => `{ [typeof ${f}]: 1 }.function ?? 'other'`,
    f => `\`\${typeof ${f}}\``,
    f => `${f}\`tag\``,
    f => `typeof class extends ${f} {}`,
    f => `(async () => ${f})()`,
  ]
  for (const [[name, form], spot] of sample(Object.entries(forms), spots)) {
    yield valid(`print/parentheses-${name}`, `
const flag = true;
let slot;
const fn = function (...args) { return this === undefined ? 'free' + args.length : 'bound'; };
const box = { fn };
function Maker() { this.length = 6; }
const tell = value => typeof value === 'object' || typeof value === 'function' ? typeof value : value;
let result;
try { result = tell(await (${spot(form)})); } catch (error) { result = error.name; }
export default [result, typeof slot];`)
  }
  const heads = [
    `let log = []; (function () { log.push(1); })(); (function () { log.push(2); }()); !function () { log.push(3); }(); (() => log.push(4))(); export default log;`,
    `({}).x; ({ a: 1 }).a; ({ toString() { return 1; } }); (class {}); (function () {}); export default 1;`,
    `let a; ({ a } = { a: 1 }); (a) = 2; (a)++; export default a;`,
    `const let_ = { a: 1 }; (let_)['a'] = 2; export default let_;`,
    `export default (function () { return 'iife'; })();`,
    `export default (class { static v = 1; }).v;`,
    `export default (0, 1, 2);`,
    `export default ({ a: 1 }).a;`,
    `export default ({}).x || [1];`,
    `export default (() => { return { a: 1 }; })().a;`,
    `export default (async () => 5)() instanceof Promise;`,
    `function F() { this.a = { B: class { v = 1; } }; } export default [new (new F).a.B().v, new (new F().a.B)().v];`,
    `const f = () => class { static x = 3; }; export default [new (f())() instanceof f(), f().x];`,
    `const o = { f: function () { return function () { return this === undefined; }; } }; export default [typeof new (o.f)(), typeof new (o.f())(), o.f()()];`,
    `function A() { return { b: function () { this.v = 2; } }; } export default [new (A().b)().v, typeof new A().b];`,
    `const o = { m() { return this === o; } }; export default [(o.m)(), (0, o.m)(), (o.m || 0)(), (o?.m)(), o['m']\n()];`,
    `const o = { a: null }; export default [o.a?.b.c, (o.a?.b)?.c, o?.['a']?.()];`,
    `const f = x => y => x; export default [f(1)(2), (x => x)(3), ((x) => (x, x + 1))(4)];`,
    `const f = (a) => a in { b: 1 }; export default [f('b'), (a => a) in { b: 1 }];`,
    `export default [(1).toFixed(1), 1..toFixed(1), 1.0.toFixed(1), 1.5.toFixed(0), 1 .toFixed(1), 0x1.toString(), 1e3.toString(), (-1).toFixed(1), -1..toFixed(1)];`,
    `const c = true; export default [(c ? 1 : 2) + 3, c ? 1 : 2 + 3, (c ? 'ab' : 'c').length];`,
    `const g = function* () { const a = (yield 1) + (yield 2); return a; }; const it = g(); it.next(); it.next(10); export default it.next(20).value;`,
  ]
  for (const source of heads) yield valid('print/statement-heads', source)
}

function* literals() {
  const texts = {
    quotes: raw`it\'s "both" \`tick\``, newline: raw`a\nb\r\nc\td`, nul: raw`\0x\x001`, 'line-separators': raw`\u2028|\u2029`,
    'lone-surrogate': raw`\ud83d|\ude00`, pair: raw`\ud83d\ude00\u{1F600}`, dollar: raw`$ \${a} {b} $\{c}`, script: raw`</script><!-- --><\/style>`,
    backslash: raw`\\n\\\\`, control: raw`\x07\x1b\b\f\v`, bom: raw`\ufeff|\xa0`, useless: raw`\a\c\-\/`, unicode: 'é☃𠮷', empty: '',
  }
  const spots = [
    t => `const value = '${t}'; export default [value, value.length];`,
    t => `const value = "${t.replaceAll(raw`"both"`, raw`\"both\"`)}" + '${t}'; export default [value, value.length];`,
    t => `const value = \`<${t}\${1}${t}>\`; export default [value, value.length];`,
    t => `const value = { '${t}': 1, ['${t}' + '!']: 2 }; export default Object.entries(value);`,
    t => `const tag = (parts, ...rest) => [[...parts], [...parts.raw], rest]; export default tag\`${t}\${0}${t}\`;`,
    t => `const pick = value => { switch (value) { case '${t}': return 'hit'; default: return 'miss'; } }; export default [pick('${t}'), pick(\`${t}\`), pick('other')];`,
  ]
  for (const [[name, text], spot] of sample(Object.entries(texts), spots)) yield valid(`literal/string-${name}`, spot(text))
  const sources = [
    raw`export default 'line\
continued';`,
    'export default `a\nb\r\nc\\\nd`;',
    'const tag = s => [...s.raw]; export default tag`a\r\nb`;',
    raw`const tag = s => [s[0] === undefined, s.raw[0]]; export default tag${'`'}\unicode \xerxes \1${'`'};`,
    'const f = s => s; const same = () => f`x`; export default [same() === same(), f`x` === f`x`];',
    'const tag = (s, ...v) => s.length + v.length; export default [tag``, tag`${1}`, tag`${1}${2}`];',
    'const o = { t(s) { return [this === o, s[0]]; } }; export default [o.t`a`, o["t"]`b`];',
    'const t = s => u => s[0] + u[0]; export default t`a``b`;',
    'const t = s => ({ v: s[0] }); export default [t`a`.v, new (class { v = t`b`.v; })().v];',
    'export default `${`${`deep ${1}`} mid`} top`;',
    'export default `${{ a: 1 }.a}${(() => { return `}`; })()}${"}"}`;',
    'export default `${1}${"2"}${null}${undefined}${true}${[3, 4]}`;',
    'const o = { toString: () => "s", valueOf: () => "v" }; export default [`${o}`, o + "", "" + o, "".concat(o)];',
    'const o = { [Symbol.toPrimitive]: hint => hint }; export default [`${o}`, o + "", +o !== +o, o * 1 !== 0];',
    'let e; try { `${Symbol()}`; } catch (x) { e = x.name; } export default e;',
    'export default [0b101, 0o17, 0xFf, 1_000_000, 0x1_f, 1e3, 1E-3, .5, 5., 0.0, 1e21, 1e-7, 123456789012345680000];',
    'export default [0.1 + 0.2, 1e400, 5e-324, 1.7976931348623157e308, 0xffffffffffffffff, 9007199254740993, 4.35, 1.0000000000000002];',
    'export default [1n, 0xfn, 1_0n, 0b11n, 123456789012345678901234567890n].map(String);',
    'export default { 1: "a", 1.5: "b", 1e3: "c", 0x10: "d", .5: "e", 1n: "f", "01": "g", "-1": "h", 1e21: "i" };',
    'const o = { 1: "a", "2": "b", 1e21: "c" }; export default [o[1], o["1"], o[2], o["1e+21"], o[1e21]];',
    'export default [, 1, , 2, ,].length;',
    'export default [[,].length, [, ,].length, [1, ,].length, 0 in [,], [...[,]][0] === undefined];',
    '"use strict"; "other directive"; export default (function () { return this; })() === undefined;',
    'function f() { "use strict"; "\\x61"; return "after"; } export default f();',
    'export default (() => { ("not a directive"); return 1; })();',
    '#!/usr/bin/env node\nexport default "hashbang";',
    '/*! legal */ export default /* a */ 1 /* b */ + /** @c */ 2; /* end */ // last',
    'export default "/* no */ // no".length;',
    '\ufeffexport default 1;',
  ]
  for (const source of sources) yield valid('literal/details', source)
}

const memberKinds = {
  value: { member: k => `${k} = 3;`, use: t => `[${t}, ${t} += 2, ${t}]` },
  method: { member: k => `${k}(n = 1) { return [this.base, n]; }`, use: t => `${t}(5)` },
  getter: { member: k => `get ${k}() { return this.base + 1; }`, use: t => t },
  accessor: { member: k => `get ${k}() { return this.base; } set ${k}(next) { this.base = next * 2; }`, use: t => `[${t} = 4, ${t}, ${t}++, ${t}]` },
  async: { member: k => `async ${k}() { return await this.base; }`, use: t => `await ${t}()` },
  generator: { member: k => `*${k}() { yield this.base; yield* [7, 8]; }`, use: t => `[...${t}()]` },
  'async-generator': { member: k => `async *${k}() { yield this.base; yield Promise.resolve(9); }`, use: t => `await Array.fromAsync(${t}())` },
}
const memberKeys = [
  ['plain', '.plain'], [`'quoted key'`, `['quoted key']`], ['42', '[42]'], ['[computed]', '[computed]'], ['get', '.get'], ['static', '.static'], ['async', '.async'],
]

function* classes() {
  const keys = [...memberKeys, ['#secret', '.#secret'], ['[`${computed}2`]', `['dynamic2']`]]
  for (const [shift, [kind, { member, use }]] of Object.entries(memberKinds).entries()) {
    for (const [[key, access], isStatic] of sample(keys, [false, true], 2, shift)) {
      yield valid(`class/${isStatic ? 'static' : 'instance'}-${kind}`, `
const computed = 'dynamic';
class Host {
  static base = 10;
  base = 20;
  ${isStatic ? `static ${member(key).replace('} set ', '} static set ')}` : member(key)}
  static async probe(target) { return [${use(`target${access}`)}, target.base]; }
}
export default await Host.probe(${isStatic ? 'Host' : 'new Host'});`)
    }
  }
  const fields = [
    `const log = []; const n = v => (log.push(v), v); class A { [n('k1')] = n('v1'); static [n('k2')] = n('v2'); [n('k3')]() {} static { n('block'); } } n('defined'); new A; export default log;`,
    `const log = []; class A { constructor() { log.push(Object.keys(this).join()); } } class B extends A { x = log.push('field'); constructor() { log.push('pre'); super(); log.push(this.x); } } new B; export default log;`,
    `class A { x = this.y; y = 1; z = this.y; } export default Object.entries(new A).map(([k, v]) => k + v);`,
    `class A { read = () => this.v; v = 3; } const { read } = new A; export default read();`,
    `const x = 'outer'; class A { x = x; y = this.x + '!'; } export default { ...new A };`,
    `const x = 'outer'; class A { constructor(x) { this.p = x; } f = x; } export default { ...new A('param') };`,
    `class A { static n = 0; id = A.n++; } export default [new A().id, new A().id, A.n];`,
    `class A { static a = 1; static b = this.a + 1; static c = () => this.b; } export default A.c();`,
    `class A { static { var x = 1; { let x = 2; this.y = x; } this.z = x; } } export default [A.y, A.z, typeof x];`,
    `let peek; class A { #v = 7; static { peek = o => o.#v; } } export default peek(new A);`,
    `class A { #a = 1; static has(o) { return #a in o; } } export default [A.has(new A), A.has({}), !A.has([])];`,
    `class A { #a = 1; static t(o) { return #a in o && o.#a === 1 ? 'in' : 'out'; } } export default [A.t(new A), A.t({})];`,
    `class A { #a = 1; static r(o) { try { return o.#a; } catch (e) { return e.name; } } } export default [A.r(new A), A.r({})];`,
    `class A { #a() { return 1; } set() { try { this.#a = 2; } catch (e) { return e.name; } } } export default new A().set();`,
    `class A { get #a() { return 1; } set() { try { this.#a = 2; } catch (e) { return e.name; } } } export default new A().set();`,
    `class A { #n = 1; bump() { this.#n++; this.#n **= 3; [this.#n] = [this.#n + 1]; ({ x: this.#n } = { x: this.#n * 2 }); return this.#n; } } export default new A().bump();`,
    `class A { #x = 'outer'; make() { const host = this; return new (class B { #x = 'inner'; read() { return [this.#x, #x in host]; } })().read(); } } export default new A().make();`,
    `class A { #x = 'outer'; make() { const host = this; return new (class B { #y = 'inner'; read() { return [this.#y, host.#x]; } })().read(); } } export default new A().make();`,
    `class A { #f = v => v; #o = { m() { return this.k; }, k: 4 }; go() { return [this.#f(1), this.#o.m(), this?.#o?.k]; } } export default new A().go();`,
    `class A { static #count = 0; static make() { A.#count++; return A.#count; } } A.make(); export default A.make();`,
    `class A { static #count = 0; static make() { return this.#count++; } } class B extends A {} let r; try { B.make(); } catch (e) { r = e.name; } export default r;`,
    `class A { m() { return 'A' + this.v; } } class B extends A { v = 1; m() { return super.m() + 'B'; } n = () => super.m(); f = super.m; } const b = new B; export default [b.m(), b.n(), b.f()];`,
    `class A { get v() { return this.w; } set v(x) { this.w = x + 1; } } class B extends A { go() { super.v = 5; return [super.v, super['v'], this.w]; } } export default new B().go();`,
    `class A { static s() { return 'A'; } } class B extends A { static s() { return super.s() + 'B'; } static t = super.s(); } export default [B.s(), B.t];`,
    `class A { constructor() { this.made = new.target === B; } } class B extends A {} export default [new A().made, new B().made];`,
    `class A { constructor() { return { swapped: true }; } } class B extends A { x = 1; } export default new B;`,
    `class A { constructor(...args) { this.args = args; } } class B extends A {} export default new B(1, 2).args;`,
    `class A {} class B extends A { constructor() { const init = () => super(); init(); this.ok = 1; } } export default new B().ok;`,
    `class A {} class B extends A { constructor() { try { this.x; } catch (e) { var name = e.name; } super(); this.name = name; } } export default new B().name;`,
    `class A {} class B extends A { constructor() { super(); super(); } } let r; try { new B; } catch (e) { r = e.name; } export default r;`,
    `class A {} let r; try { A(); } catch (e) { r = e.name; } export default r;`,
    `class A extends null { static x = 1; } let r; try { new A; } catch (e) { r = e.name; } export default [A.x, r, Object.getPrototypeOf(A.prototype) === null];`,
    `const mix = Base => class extends Base { mixed() { return 'm' + (super.mixed?.() ?? ''); } }; class A extends mix(mix(Object)) {} export default new A().mixed();`,
    `class A extends (class { v = 1; }) { w = 2; } class B extends [A][0] {} export default { ...new B };`,
    `class L extends Array { sum() { return this.reduce((a, b) => a + b, 0); } } const l = L.from([1, 2, 3]); export default [l.sum(), l.map(x => x * 2).sum(), l.length];`,
    `class E extends Error { name = 'Custom'; code = 5; } let r; try { throw new E('m'); } catch (e) { r = [e.name, e.message, e.code, e instanceof Error]; } export default r;`,
    `class A { 'constructor'() { this.v = 1; } ['constructor']() { return 2; } } let r; try { r = new A().constructor(); } catch (e) { r = e.name; } export default r;`,
    `class A { static name = 'own'; static length = 9; } export default [A.name, A.length];`,
    `class A { a; b = undefined; static c; } export default [Object.keys(new A), 'c' in A, new A().a === undefined];`,
    `class P { set x(v) { this.hit = v; } } class A extends P { x = 1; } const a = new A; export default [a.x, a.hit === undefined];`,
    `class A { ['a' + 1] = 1; 'b c' = 2; 3 = 3; [Symbol.toStringTag] = 'T'; } const a = new A; export default [Object.keys(a), String(a)];`,
    `class A { f = function () { return this === undefined; }; g = () => typeof this; } const { f, g } = new A; export default [f(), g()];`,
    `class A { x = typeof arguments_; } const arguments_ = 1; export default new A().x;`,
    `const make = v => class { static v = v; get() { return v; } }; const [A, B] = [make(1), make(2)]; export default [A.v, new B().get()];`,
    `class A { *[Symbol.iterator]() { yield* [1, 2]; } } export default [...new A, ...new A];`,
    `class A { static async *[Symbol.asyncIterator]() { yield 1; yield 2; } } export default await Array.fromAsync(A);`,
    `class A { static async() { return 1; } static get() { return 2; } static set() { return 3; } static static() { return 4; } static of() { return 5; } } export default [A.async(), A.get(), A.set(), A.static(), A.of()];`,
    `class A { ; ; x = 1; ; static {} ; } export default { ...new A };`,
    `class A { static { try { throw 1; } catch { this.ok = true; } } static { label: { break label; } } static { this.n = (() => 5)(); } } export default [A.ok, A.n];`,
    `class A { static x = (class { static y = 2; static { this.z = this.y * 2; } }).z; } export default A.x;`,
  ]
  for (const source of fields) yield valid('class/semantics', source)
}

function* objects() {
  for (const [kind, { member, use }] of Object.entries(memberKinds)) {
    if (kind === 'value') continue
    for (const [key, access] of memberKeys) {
      // Object members need commas between an accessor's two halves.
      const text = member(key).replace('} set ', '}, set ')
      yield valid(`object/${kind}`, `const computed = 'dynamic';\nconst target = { base: 10, ${text} };\nexport default [${use(`target${access}`)}, target.base];`)
    }
  }
  const sources = [
    `const a = 1, b = { c: 2 }; export default { a, ...b, 'd e': 3, [\`f\${a}\`]: 4, 5: 6 };`,
    `const log = []; const n = v => (log.push(v), v); ({ [n('a')]: n(1), [n('b')]: n(2), ...n({ z: n(3) }) }); export default log.map(String);`,
    `export default { ...null, ...undefined, ...'ab', ...[9], ...1 };`,
    `export default { a: 1, ...{ a: 2, b: 3 }, b: 4 };`,
    `const o = { a: 1, a: 2, get b() { return 1; }, b: 3 }; export default o;`,
    `const p = { inherited: 1 }; const o = { __proto__: p, own: 2 }; export default [o.inherited, Object.keys(o)];`,
    `const p = { inherited: 1 }; const o = { '__proto__': p }; export default [o.inherited, Object.keys(o)];`,
    `const p = { inherited: 1 }; const o = { ['__proto__']: p }; export default [o.inherited === undefined, Object.keys(o)];`,
    `const __proto__ = { inherited: 1 }; const o = { __proto__ }; export default [o.inherited === undefined, Object.keys(o)];`,
    `const o = { __proto__() { return 1; } }; export default [Object.keys(o), o.__proto__()];`,
    `const o = { __proto__: 5, a: 1 }; export default [Object.keys(o), Object.getPrototypeOf(o) === Object.prototype];`,
    `const o = { __proto__: { hi() { return 'p' + this.n; } }, n: 1, hi() { return super.hi() + 'c'; } }; export default o.hi();`,
    `const o = { m() { return () => super.toString === Object.prototype.toString; } }; export default o.m()();`,
    `const o = { f: function () { return this === o; }, g: () => typeof this, h() { return this === o; } }; export default [o.f(), o.g(), o.h()];`,
    `const o = { m() {}, f: function () {} }; let r = []; for (const k of ['m', 'f']) { try { new o[k]; r.push('ok'); } catch (e) { r.push(e.name); } } export default r;`,
    `const o = { get: 1, set: 2, async: 3, static: 4, await: 5, get get() { return 6; } }; export default Object.entries(o).flat();`,
    `const get = 1, set = 2, async = 3; export default { get, set, async, };`,
    `const o = { async *[Symbol.asyncIterator]() { yield 1; }, *[Symbol.iterator]() { yield 2; } }; export default [...o, ...await Array.fromAsync(o)];`,
    `const o = { a: { b: [{ c: 1 }] } }; o.a.b[0].c++; o['a']['b'].push(o.a.b.length); export default o;`,
    `const o = { 'a-b': 1, 'c': 2, 'if': 3, '1': 4, '01': 5, '': 6 }; export default [o['a-b'], o['c'], o['if'], o['1'], o['01'], o[''], delete o['c'], Object.keys(o)];`,
    `const o = { b: 1, 2: 1, a: 1, 1: 1 }; export default Object.keys(o);`,
    `const o = Object.freeze({ a: 1 }); let r; try { o.a = 2; } catch (e) { r = e.name; } export default [o, r];`,
    `let r; try { delete Object.freeze([1])[0]; } catch (e) { r = e.name; } export default r;`,
  ]
  for (const source of sources) yield valid('object/semantics', source)
}

function* control() {
  const loops = {
    for: b => `for (let i = 0; i < 3; i++) { ${b} }`,
    while: b => `let i = -1; while (++i < 3) { ${b} }`,
    'do-while': b => `let i = -1; do { i++; ${b} } while (i < 2);`,
    'for-of': b => `for (const i of closing()) { ${b} }`,
    'for-in': b => `for (const i in [7, 8, 9]) { ${b} }`,
    'for-open': b => `for (let i = 0; ; i++) { if (i > 2) break; ${b} }`,
    'for-await': b => `for await (const i of [0, Promise.resolve(1), 2]) { ${b} }`,
  }
  const jumps = ['break', 'continue', 'break outer', 'continue outer', `return log.concat('returned')`, `throw 'thrown'`]
  const wraps = [
    j => `if (i == 1) ${j}; log.push('plain' + i);`,
    j => `try { if (i == 1) ${j}; log.push('try' + i); } finally { log.push('finally' + i); }`,
    j => `switch (+i) { case 1: ${j}; case 0: log.push('zero' + i); break; default: log.push('default' + i); }`,
    j => `inner: { if (i != 1) break inner; try { ${j}; } catch (e) { log.push(e); } } log.push('after' + i);`,
  ]
  for (const [shift, [name, loop]] of Object.entries(loops).entries()) for (const [jump, wrap] of sample(jumps, wraps, 2, shift)) {
    yield valid(`control/${name}`, `
const log = [];
function* closing() { try { yield 0; yield 1; yield 2; } finally { log.push('closed'); } }
async function run() {
  outer: for (const lap of ['x', 'y']) {
    log.push(lap);
    ${loop(wrap(jump))}
    log.push('end');
  }
  return log;
}
export default await run().catch(problem => [...log, problem]);`)
  }
  const flows = [
    `return 1; } finally { return 2;`, `return 1; } finally { log.push('f');`, `throw 1; } catch { return 'c'; } finally { log.push('f');`,
    `throw 1; } catch (e) { throw e + 1; } finally { return 'swallowed';`, `return log.push('expr'); } finally { log.push('f');`,
    `try { throw 1; } finally { log.push('in'); } } catch (e) { return e;`, `throw { a: [1] }; } catch ({ a: [b], c = b }) { return [b, c];`,
    `null.x; } catch ({ name }) { return name;`, `let v = 1; return v; } finally { var v2 = 3; log.push(v2);`,
    `for (;;) { try { return 'r'; } finally { break; } } return 'after'; } finally { log.push('f');`,
  ]
  for (const flow of flows) yield valid('control/finally', `const log = [];\nfunction run() { try { ${flow} } }\nexport default [run(), log];`)
  const switches = [
    `case 1: out.push('1'); case 2: out.push('2'); break; default: out.push('d');`,
    `default: out.push('d'); case 1: out.push('1'); break; case 2: out.push('2');`,
    `case 1: { let y = 'b'; out.push(y); break; } case 2: let y = 'c'; out.push(y);`,
    `case 1: case 2: default:`,
    `case (out.push('t'), 1): out.push('hit'); break; case (out.push('u'), 2): out.push('hit2');`,
    `case '1': out.push('string'); break; case 1: out.push('number');`,
    `case 1: function f() { return 'f1'; } break; case 2: out.push(f());`,
    `case 1: return ['early']; case 2: for (const k of [1, 2]) { if (k == 1) continue; out.push(k); break; } out.push('post');`,
    `case 1: switch (x) { case 1: break; } out.push('outer'); break; default: out.push('rest');`,
    `case NaN: out.push('never'); case x: out.push('self'); break; case 2: out.push('unreached');`,
  ]
  for (const body of switches) yield valid('control/switch', `const run = x => { const out = []; switch (x) { ${body} } return out; };\nexport default [run(1), run(2), run(3)];`)
  const misc = [
    `let r = []; for (var x of [1, 2]) r.push(x); for (x in { k: 1 }); export default [r, x];`,
    `const o = {}; let r = []; for (o.k of [1, 2]) r.push(o.k); for (o['j'] in { a: 1 }); export default [r, o];`,
    `let r = []; for (const [k, { v }] of Object.entries({ a: { v: 1 }, b: { v: 2 } })) r.push(k + v); export default r;`,
    `let r = []; for (const k in [1, 2]) { const f = () => k; r.push(f()); } export default r;`,
    `let a, b; for (a = 0, b = 5; a < b; a++, b--); export default [a, b];`,
    `let n = 0; for (; n < 3;) n++; for (;;) { break; } export default n;`,
    `var i = 0; for (var i, n = 3; i < n; i++); export default [i, n];`,
    `const r = []; for (let i = 0, n = 2; i < n; i++) for (let i = 5; i < 7; i++) r.push(i); export default r;`,
    `const r = []; for (const x of [1, 2, 3].filter(n => n % 2)) { if (x) r.push(x); else; } export default r;`,
    `a: b: c: for (const x of [1]) { continue a; } export default 'labels';`,
    `a: { b: { break a; } } a: { } export default 'reused';`,
    `let r = 0; a: if (true) { r = 1; if (r) break a; r = 2; } export default r;`,
    `if (true) var x = 1; else var y = 2; export default [x, y === undefined];`,
    `let r = ''; for (const c of 'a😀b') r = c + r; export default r;`,
    `const r = []; const list = [1, 2]; for (const x of list) { r.push(x); if (list.length < 4) list.push(x * 10); } export default r;`,
    `debugger; export default 1;`,
  ]
  for (const source of misc) yield valid('control/details', source)
}

function* suspension() {
  const spots = [
    s => `const out = [${s(1)}, ${s(2)}];`,
    s => `const out = \`\${${s(1)}}-\${${s(2)}}\`;`,
    s => `const out = { [${s("'k'")}]: ${s(3)}, ...${s('{ z: 1 }')} };`,
    s => `const out = ((a, b) => [b, a])(${s(1)}, ...${s('[2]')});`,
    s => `const { a = ${s(4)}, ...out } = { b: ${s(5)} }; out.a = a;`,
    s => `const out = ${s(0)} ? ${s(1)} : ${s(2)};`,
    s => `const out = ${s('null')} ?? (${s(0)} || ${s(7)});`,
    s => `let out = 1; out += ${s(2)}; out = out * ${s(3)} - -${s(1)};`,
    s => `const box = {}; box[${s("'p'")}] = ${s(1)}; const out = box;`,
    s => `let out; try { throw ${s("'bad'")}; } catch (e) { out = [e, ${s(1)}]; } finally { log.push(${s("'fin'")}); }`,
    s => `const out = []; for (const x of ${s('[1, 2]')}) { if (x > ${s(1)}) break; out.push(${s('x')}); }`,
    s => `const out = []; for (let i = ${s(0)}; i < ${s(2)}; i++) out.push(() => i); out.forEach((f, i) => { out[i] = f(); });`,
    s => `let out; switch (${s(2)}) { case ${s(1)}: out = 'one'; break; case ${s(2)}: out = 'two'; }`,
    s => `class K extends (${s('Object')}) { [${s("'m'")}] = 1; static [${s("'s'")}] = 2; } const out = [new K().m, K.s];`,
    s => `const value = 'outer'; const out = [value]; { const value = ${s(3)}; out.push(value); }`,
  ]
  const forms = {
    await: { step: v => `(await later(${v}))`, run: b => `const run = async () => { ${b} return out; };\nexport default [await run(), log];` },
    'top-level-await': { step: v => `(await later(${v}))`, run: b => `${b}\nexport default [out, log];` },
    yield: { step: v => `(yield note(${v}))`, run: b => `function* run() { ${b} return out; }\nconst it = run(); let step = it.next(); while (!step.done) step = it.next(step.value);\nexport default [step.value, log];` },
    'async-yield': { step: v => `(yield later(${v}))`, run: b => `const host = { async *run() { ${b} return out; } };\nconst it = host.run(); let step = await it.next(); while (!step.done) step = await it.next(step.value);\nexport default [step.value, log];` },
  }
  for (const [[name, { step, run }], spot] of product(Object.entries(forms), spots)) {
    yield valid(`suspend/${name}`, `const log = [];\nconst note = value => { log.push(typeof value === 'function' ? 'function' : typeof value === 'object' ? 'object' : value); return value; };\nconst later = async value => note(value);\n${run(spot(step))}`)
  }
  const sources = [
    `const log = []; const f = async () => { log.push(1); await null; log.push(3); }; const p = f(); log.push(2); await p; export default log;`,
    `const log = []; Promise.resolve().then(() => log.push('then')); log.push('sync'); await 0; log.push('awaited'); export default log;`,
    `const f = async () => { try { await Promise.reject('no'); } catch (e) { return e; } }; export default await f();`,
    `const f = async () => { try { return Promise.reject('no'); } catch { return 'caught'; } }; export default await f().catch(e => 'outside ' + e);`,
    `const f = async () => { try { return await Promise.reject('no'); } catch { return 'caught'; } }; export default await f().catch(e => 'outside ' + e);`,
    `async function f() { return await this.v + arguments.length; } export default await f.call({ v: 1 }, 1, 2);`,
    `const f = async function () { return (async () => [await this.v, arguments[0]])(); }; export default await f.call({ v: 1 }, 2);`,
    `const f = async ({ a } = {}, ...[b = a]) => [a, b]; export default [await f({ a: 1 }), await f({ a: 1 }, 2)];`,
    `const f = async (a = (() => { throw new RangeError; })()) => a; let r = 'sync'; const p = f(); r = await p.catch(e => e.name); export default r;`,
    `export default await Promise.all([1, 2, 3].map(async (n, i) => await n * i));`,
    `const g = function* () { try { yield 1; yield 2; } finally { yield 'cleanup'; } }; const it = g(); export default [it.next(), it.return('r'), it.next(), it.next()].map(s => [s.value, s.done]);`,
    `const g = function* () { while (true) try { yield 1; } catch (e) { yield 'got ' + e; } }; const it = g(); it.next(); export default [it.throw('x').value, it.next().value];`,
    `function* inner() { const got = yield 'a'; return got + '!'; } function* outer() { return yield* inner(); } const it = outer(); it.next(); export default it.next('z').value;`,
    `function* g() { yield; yield, yield; yield (1, 2); yield [yield 3]; } export default [...g()].map(v => v === undefined ? 'u' : v);`,
    `function* g() { const x = yield yield 1; return x; } const it = g(); export default [it.next().value, it.next(2).value, it.next(3).value];`,
    `function* g() { yield a => a; yield async () => {}; yield function* () {}; } export default [...g()].map(f => typeof f);`,
    `function* fib() { let [a, b] = [0, 1]; for (;;) { yield a; [a, b] = [b, a + b]; } } const out = []; for (const n of fib()) { if (n > 50) break; out.push(n); } export default out;`,
    `function* walk(n) { if (n) { yield* walk(n - 1); yield n; yield* walk(n - 1); } } export default [...walk(3)];`,
    `const log = []; async function* g() { try { yield 1; yield 2; } finally { log.push('closed'); } } for await (const x of g()) { log.push(x); break; } export default log;`,
    `async function* g() { yield* [1, Promise.resolve(2)]; yield* (async function* () { yield 3; })(); } export default await Array.fromAsync(g());`,
    `let r; try { for await (const x of [Promise.reject('bad')]); } catch (e) { r = e; } export default r;`,
    `for (const await_ of [1]) var last = await await_; export default last;`,
    `const x = await { then(resolve) { resolve('thenable'); } }; export default x;`,
    `if (await true) { var r = await (await (async () => async () => 4)())(); } export default r;`,
    `export default await (async () => { for (const x of [3, 4]) { await null; if (x == 4) return x; } })();`,
    `export default -await 1 + +await 2 + (await [3])[0] + (await { a: 4 }).a;`,
  ]
  for (const source of sources) yield valid('suspend/details', source)
  const using = [
    `const log = []; { using a = { [Symbol.dispose]() { log.push('a'); } }; using b = { [Symbol.dispose]() { log.push('b'); } }; log.push('body'); } export default log;`,
    `const log = []; { await using a = { async [Symbol.asyncDispose]() { log.push('async'); } }; log.push('body'); } export default log;`,
    `const log = []; for (using x of [1, 2].map(n => ({ n, [Symbol.dispose]() { log.push('d' + n); } }))) log.push(x.n); export default log;`,
    `const log = []; const f = () => { using x = { [Symbol.dispose]() { log.push('disposed'); } }; return log.push('value'); }; export default [f(), log];`,
    `const log = []; try { using x = { [Symbol.dispose]() { log.push('disposed'); } }; throw 'e'; } catch (e) { log.push(e); } export default log;`,
    `{ using none = null, nothing = undefined; } let r; try { using bad = {}; } catch (e) { r = e.name; } export default r;`,
  ]
  for (const source of using) yield valid('suspend/using', source)
}

function* chains() {
  const links = ['?.a', '?.a.b', '?.a?.b', '?.[key]', '?.[count++]', '.a?.b', '?.f()', '?.f?.()', '.f?.()', '?.f().a', '?.g?.(count++)', '?.a.b.c.d', `?.a['b']?.c`, '?.f?.().missing?.(count++)', '?.a.list?.[0].x']
  const wraps = [c => c, c => `(${c})?.b`, c => `delete ${c}`, c => `typeof ${c}`, c => `${c} ?? (count += 10)`]
  for (const [link, wrap] of sample(links, wraps)) {
    if (wrap('x').startsWith('delete') && /\)$/.test(link)) continue
    yield valid('chain/optional', `
let count = 0;
const key = 'a';
const plain = value => value === undefined ? 'undefined' : typeof value === 'function' ? 'function' : value;
const attempt = target => { try { return plain(${wrap(`target${link}`)}); } catch (error) { return error.name; } };
const full = { a: { b: { c: { d: 1 } }, list: [{ x: 2 }] }, f() { return this === full ? { a: 'this' } : 'lost'; } };
export default [attempt(full), attempt(null), attempt({}), count];`)
  }
  const targets = {
    local: ['let slot = start;', 'slot', 'slot'],
    member: ['const box = { slot: start };', 'box.slot', 'box'],
    computed: ['const box = { k1: start }; let n = 0;', 'box[`k${++n}`]', '[box, n]'],
    effect: ['const box = { slot: start }; let n = 0; const get = () => (n++, box);', 'get().slot', '[box, n]'],
    accessor: ['const seen = []; const box = { get slot() { seen.push("get"); return start; }, set slot(v) { seen.push(v); } };', 'box.slot', 'seen'],
  }
  for (const [[name, [setup, target, after]], op] of product(Object.entries(targets), ['||=', '&&=', '??=', '+=', '**=', '>>>=', '-='])) {
    yield valid(`chain/assign-${name}`, `const run = start => { ${setup} let hits = 0; const got = ${target} ${op} (hits++, 3); return [got, ${after}, hits]; };\nexport default [run(2), run(0), run(null)];`)
  }
}

function* moduleForms() {
  const declarations = [
    ['let', `let value = 'first';`], ['var', `var value = 'first';`], ['pattern', `let { value } = { value: 'first' };`], ['array', `let [value = 'first'] = [];`],
  ]
  const exports = [
    d => `${d} export { value as default }; value += ' then changed';`,
    d => `${d} export default value; value += ' then changed';`,
    d => `export { value as default, value as 'any string', value as if }; ${d} value = [value, typeof value];`,
    d => `export ${d} export { value as default }; { let value = 'block'; value += '!'; }`,
    d => `${d} export default (() => value)();`,
    d => `${d} const change = () => { value = 'by closure'; }; export { value as default, change }; change();`,
    d => `${d} export default [value, ((value) => value)('param'), (() => { var value; return value === undefined; })()];`,
  ]
  for (const [[kind, declaration], form] of product(declarations, exports)) yield valid(`module/${kind}`, form(declaration))
  const sources = [
    `export default 1; export const a = 2, b = a; export function f() {} export class C {} export async function g() {} export function* h() {}`,
    `export {}; export default typeof this;`,
    `export default typeof import.meta;`,
    `export default typeof arguments_ + typeof module_;`,
    `const from = 1, as = 2; export { from as as, as as from }; export default [from, as];`,
    `export { x as default }; var x = f(); function f() { return 'hoisted'; }`,
    `export const { a, b: [c, ...d] } = { a: 1, b: [2, 3, 4] }; export default [a, c, d];`,
    `export { run }; function run() { return run.count = (run.count ?? 0) + 1; } run(); export default run();`,
    `const x = 1; export default (x, 5) * 2;`,
    `export default [...'ab', ...new Map([[1, 2]])]`,
    `export default async; var async = 'word'`,
    `export default await_; var await_ = [1]`,
  ]
  for (const source of sources) yield valid('module/details', source)
}

function* inferredNames() {
  const values = ['() => {}', 'function () {}', 'class {}', 'async () => {}', '(function () {})', '(0, () => {})', 'function own() {}', 'class { static name = "static"; }']
  const spots = [
    v => `const handler = ${v}; export default handler.name;`,
    v => `let handler; handler = ${v}; export default handler.name;`,
    v => `const { handler = ${v} } = {}; export default handler.name;`,
    v => `const [handler = ${v}] = []; export default handler.name;`,
    v => `const run = (handler = ${v}) => handler.name; export default run();`,
    v => `const box = { handler: ${v}, ['computed' + 1]: ${v} }; export default [box.handler.name, box.computed1.name];`,
    v => `const box = {}; box.handler = ${v}; export default box.handler.name;`,
    v => `class Host { handler = ${v}; static other = ${v}; } export default [new Host().handler.name, Host.other.name];`,
    v => `let handler; handler ??= ${v}; export default handler.name;`,
  ]
  for (const [value, spot] of product(values, spots)) yield valid('names/inferred', spot(value))
  const declared = [
    `function first() {} class Second {} export default [first.name, Second.name];`,
    `const f = function inner() { return inner.name; }; export default [f.name, f()];`,
    `const o = { get a() { return 1; }, [Symbol('s')]() {} }; const d = Object.getOwnPropertyDescriptor(o, 'a').get.name; export default [d, o[Object.getOwnPropertySymbols(o)[0]].name];`,
    `class A { #p() {} static q(a) { return a.#p.name; } } export default A.q(new A);`,
    `export default (() => {}).name; export function kept() {}`,
    `class Shape {} class Round extends Shape {} export default [new Round().constructor.name, Object.getPrototypeOf(Round).name];`,
  ]
  for (const source of declared) yield valid('names/declared', source)
}

// These modules reject while evaluating. The rejection is the answer.
function* throws() {
  const sources = [
    `throw 'plain string'; export default 1;`, `throw new RangeError('range'); export default 1;`, `null.property; export default 1;`,
    `export default missingBinding;`, `early; let early = 1; export default early;`, `const fixed = 1; fixed = 2; export default fixed;`,
    `await Promise.reject(new TypeError('awaited')); export default 1;`, `class A { static { throw new SyntaxError('static'); } } export default 1;`,
    `const { a: { b } } = {}; export default b;`, `const [x] = 1; export default x;`, `new (class A { constructor() { this.#x; } static #x; })(); export default 1;`,
    `try { throw 1; } finally { throw new EvalError('finally'); } export default 1;`, `(function f(a = f.missing.deep) {})(); export default 1;`, `export default (() => { throw { toString: () => 'object' }; })();`,
    `class A extends 5 {} export default 1;`, `1n + 1; export default 1;`, `export default Symbol() + '';`, `eval('1 +'); export default 1;`,
  ]
  for (const source of sources) yield valid('throws/module', source)
}

function* invalidBindings() {
  const kinds = { let: 'let x;', const: 'const x = 1;', class: 'class x {}', function: 'function x() {}', var: 'var x;', pattern: 'let { y: [x] } = z;' }
  const places = {
    module: s => s, block: s => `{ ${s} }`, function: s => `function f() { ${s} }`, arrow: s => `const f = () => { if (1) { ${s} } };`,
    switch: s => { const [a, b] = s.split(' | '); return `switch (1) { case 0: ${a} default: ${b} }` },
    static: s => `class C { static { ${s} } }`,
  }
  const names = Object.keys(kinds), order = Object.keys(places)
  for (let i = 0; i < names.length; i++) {
    for (let j = i; j < names.length; j++) {
      for (const [place, wrap] of Object.entries(places)) {
        const pair = [names[i], names[j]]
        // var pairs always merge; a function merges with var or another function only at function level.
        if (pair.every(k => k === 'var')) continue
        if (['function', 'static'].includes(place) && pair.every(k => k === 'var' || k === 'function')) continue
        if ((i + j + order.indexOf(place)) % 2) continue
        yield invalid('redeclare', wrap(place === 'switch' ? `${kinds[pair[0]]} | ${kinds[pair[1]]}` : `${kinds[pair[0]]} ${kinds[pair[1]]}`))
      }
    }
  }
  const words = ['await', 'yield', 'let', 'static', 'package', 'enum', 'eval', 'arguments', 'class', 'null', 'typeof', 'this']
  const spots = [
    w => `var ${w};`, w => `const { ${w} } = {};`, w => `const f = (${w}) => 1;`, w => `function ${w}() {}`, w => `(class ${w} {});`,
    w => `try {} catch (${w}) {}`, w => `function f(...${w}) {}`, w => `[${w}] = [];`, w => `import ${w} from 'x';`,
  ]
  for (const [word, spot] of sample(words, spots, 3)) {
    yield invalid('reserved-word', spot(word))
  }
  const params = [
    'function f(a, a) {}', '(a, a) => 1;', '({ m(a, { a }) {} });', 'class A { m([a], ...a) {} }', 'async (a, a = 1) => {};', 'function* g({ a, b: a }) {}',
    'function f(a) { let a; }', '(a) => { const a = 1; };', '({ a }) => { class a {} };', '(...a) => { let a; };', 'async a => { let a; };', '({ set x(a) { let a; } });',
    'function f(a = 1) { "use strict"; }', '({ a }) => { "use strict"; };', '(...a) => { "use strict"; };', 'class A { m(a = 1) { "use strict"; } }',
    'try {} catch (e) { let e; }', 'try {} catch ({ e }) { var e; }', 'try {} catch ([e, e]) {}', 'try {} catch (e) { function e() {} }', 'try {} catch ([e]) { for (var e of []); }',
    'for (let i of []) { var i; }', 'for (const i = 0; ;) { var i; }', 'for (let i, i; ;);', 'for (let [a, a] of []);', '{ let a; { var a; } }', 'let a; { { var a; } }', 'let [a, { a }] = [];',
    'const let = 1;', 'let let = 1;', 'let [let] = [];', 'for (let let of []);', 'for (const let in {});', 'const a;', 'const a = 1, b;', 'let [a];', 'let { a };', 'for (const a; ;);', 'if (1) let\na;', 'if (1) const a = 1;', 'while (0) class A {}', 'if (1) class A {}', 'label: let\na;', 'if (1) function f() {}', 'while (0) function f() {}', 'label: function f() {}', 'if (1) async function f() {}', 'do function* g() {} while (0);',
  ]
  for (const source of params) yield invalid('binding', source)
}

function* invalidTargets() {
  const targets = ['1', `'s'`, 'null', 'this', 'a + b', '-a', 'a ? b : c', '(a, b)', 'a?.b', 'a?.[0].b', '`t`', '() => {}', 'function () {}', 'new A()', 'import.meta', 'a++', 'async () => {}', '/r/', 'eval', 'arguments']
  const writes = [
    t => `x = (${t}) = 1;`, t => `(${t}) += 1;`, t => `(${t})++;`, t => `--(${t});`, t => `for ((${t}) of []);`, t => `[(${t})] = [];`, t => `({ k: (${t}) } = {});`, t => `(${t}) ??= 1;`,
  ]
  for (const [target, write] of sample(targets, writes, 3)) yield invalid('assignment-target', write(target))
  const patterns = [
    '({ a }) = {};', '([a]) = [];', '[([a])] = [];', '({ a: ({ b }) } = {});', '[...a, b] = [];', '[...a,] = [];', '({ ...{ a } } = {});', '({ ...a, b } = {});', '({ ...[a] } = {});', '[...a = 1] = [];',
    '({ a: 1 } = {});', '({ get a() {} } = {});', '({ a() {} } = {});', '({ a = 1 });', 'f({ a = 1 });', '({ a: 1, b = 2 }).x;', '[{ a = 1 }].x;', '({ if } = {});', '({ "a" } = {});', '({ 1 } = {});', '({ [a] } = {});', '{ a } = {};',
    'let { a.b } = {};', 'let { a: b.c } = {};', 'let [a.b] = [];', 'let [(a)] = [];', 'let { a: (b) } = {};', 'let { ...{ a } } = {};', 'const { ...a, } = {};', 'function f({ a: b.c }) {}', 'function f((a)) {}', '((a)) => 1;', '([(a)]) => 1;', '({ a: (b) }) => 1;', '(a.b) => 1;', '([a.b]) => 1;', '(1) => 2;', '(a + b) => 1;', '(...a, b) => 1;', '(...a,) => 1;', '(...a = []) => 1;', '(a, ...b);', '();', '(a,);', '[a, b] += [];', '({ a }) &&= 1;', '({ a } ||= 1);', '[a]++;',
  ]
  for (const source of patterns) yield invalid('pattern', source)
}

function* invalidContexts() {
  const containers = [s => s, s => `() => { ${s} };`, s => `{ ${s} }`, s => `if (1) { ${s} }`, s => `class A { static { ${s} } }`, s => `for (;;) { (function () { ${s} }); }`]
  const jumps = ['break;', 'continue;', 'break gone;', 'continue gone;', 'here: { continue here; }', 'here: { here: ; }', 'here: { (() => { break here; }); }', 'switch (1) { case 1: continue; }']
  for (const [container, jump] of sample(containers, jumps)) yield invalid('jump', container(jump))
  const misplaced = ['super.x;', 'super();', 'new.target;']
  const outside = [s => s, s => `() => { ${s} };`, s => `{ (async () => { ${s} }); }`]
  for (const [wrap, use] of product(outside, misplaced)) yield invalid('meta-context', wrap(use))
  const supers = ['function f() { super.x; }', 'function f() { super(); }', '({ f: function () { super.x; } });', '({ m() { super(); } });', 'class A { constructor() { super(); } }', 'class A extends B { m() { super(); } }', 'class A extends B { x = super(); }', 'class A extends B { static { super(); } }', 'class A extends B { constructor() { function f() { super(); } } }', 'class A extends B { m() { super; } }', 'class A extends B { m() { new super(); } }', 'class A extends B { m() { super?.x; } }', 'class A extends B { m() { super.#x; } #x; }', 'class A extends B { m() { delete super; } }', 'function f() { new.targets; }', 'function f() { new.target = 1; }', 'function f() { new.target++; }', raw`function f() { new.t\u0061rget; }`]
  for (const source of supers) yield invalid('super', source)
  const suspends = [
    'function f() { await 1; }', '() => await 1;', '({ m() { await 1; } });', 'function f(a = await 1) {}', 'async function f(a = await 1) {}', 'async (a = await 1) => {};', 'class A { x = await 1; }', 'class A { static { await 1; } }', 'class A { static { (() => await 1); } }', 'function f() { for await (const x of []); }', 'function* g(a = yield) {}', 'function* g() { (a = yield) => {}; }', 'function* g() { function yield() {} }', 'function* g() { yield\n* 1; }', 'function* g() { yield = 1; }', 'function* g() { 1 + yield 2; }', 'function* g() { yield => 1; }', 'function f() { yield 1; }', '() => { yield 1; };', 'async function f() { (await) => 1; }', 'async await => 1;', 'async (await) => 1;', 'async function f() { await; }', 'async function f() { await ** 2; }', 'await ** 2;', 'await a ** 2;', 'for await (const x in {});', 'for await (let i = 0; ;);', 'for await (x);', 'async\n(a) => 1;', 'async a\n=> 1;', '(a)\n=> 1;', 'async () => {}();', 'async function* f() { yield await; }', raw`\u0061sync () => {};`, 'async get => { let get; };', 'class A { async constructor() {} }', 'new async () => {};', 'new await x;',
  ]
  for (const source of suspends) yield invalid('suspend', source)
  const strict = ['with (a) {}', 'var a; delete a;', 'var a; delete (a);', 'var a; delete ((a));', 'class A { #a; m() { delete this.#a; } }', 'class A { #a; m() { delete (this?.#a); } }', 'class A { #a; m() { delete ((this.#a)); } }', '010;', '08;', '09.5;', `'\\01';`, `'\\8';`, `function f() { '\\07'; }`, 'return;', 'return 1;', 'if (1) { return; }', 'class A { static { return; } }', 'class A { static { arguments; } }', 'class A { x = arguments; }', 'class A { x = () => arguments; }', 'class A { static x = [arguments.length]; }']
  for (const source of strict) yield invalid('strict', source)
}

function* invalidClasses() {
  const bodies = [
    'constructor() {} constructor() {}', `constructor() {} 'constructor'() {}`, 'get constructor() {}', 'set constructor(a) {}', '*constructor() {}', 'async *constructor() {}', 'constructor = 1;', `'constructor' = 1;`, 'static constructor = 1;',
    'static prototype() {}', 'static prototype = 1;', `static 'prototype' = 1;`, 'static get prototype() {}', '#constructor;', '#constructor() {}', 'static #constructor = 1;',
    '#a; #a;', '#a; #a() {}', 'get #a() {} get #a() {}', 'get #a() {} static set #a(v) {}', 'static #a; #a;', '#a() {} *#a() {}', 'set #a(v) {} #a;',
    'm() { this.#gone; }', 'm() { #gone in this; }', 'm() { this?.#gone; }', '#a; m() { #a; }', '#a; m() { #a + 1; }', '#a; m() { 1 + #a in this; }', '#a; m() { (#a) in this; }', '#a; m() { #a in #a in this; }', '#a; m() { ({ #a: 1 }); }', '#a; m() { const { #a: b } = this; }', '# a;', '#1;', 'm() { this.# a; } #a;', '#a; [#a] = 1;',
    'get a(b) {}', 'set a() {}', 'set a(b, c) {}', 'set a(...b) {}', 'get a;b', 'get *a() {}', 'async get a() {}', 'static static static;', 'a b;', 'a = 1 b = 2;', 'a: 1;', 'a, b;', 'a() {}, b() {}', 'a = 1, 2;', 'let a = 1;', 'function a() {}', '...a;', 'x = ;', 'static { ', 'static async { }', '[a;', '[a, b] = 1;', '[] = 1;', 'm() ;', 'm() => 1;', '"a" "b";', 'static { let a; var a; }', 'static { await; }', 'static { let await; }', 'if (1) {}', '1n2;',
  ]
  for (const [body, head] of sample(bodies, ['class A', 'x = class extends B'])) yield invalid('class-element', `${head} { ${body} }`)
  const heads = ['class {}', 'class A extends {}', 'class A extends B, C {}', 'class A extends a => a {}', 'class A extends async () => {} {}', 'class A extends a + b {}', 'class A extends (a, b {}', 'class A B {}', 'class A', 'class A {', 'class A }', 'class A() {}', 'class extends A {}', 'class A extends B extends C {}', 'class A extends -b {}', 'class A extends a ? b : c {}', 'class A extends a = b {}', 'new class { constructor( };', 'this.#x;', 'function f() { return this.#x; }', '#x in a;', '#x;']
  for (const source of heads) yield invalid('class-head', source)
  const objects = ['{ a b }', '{ a: }', '{ a: 1 b: 2 }', '{ a: 1;; }', '{ , }', '{ a,, b }', '{ get a }.b c', '{ get a(b) {} }', '{ set a() {} }', '{ set a(b, c) {} }', '{ get a: 1 }', '{ async a: 1 }', '{ *a: 1 }', '{ async *a }', '{ async\na() {} }', '{ async get a() {} }', '{ this }', '{ null }', '{ if }', '{ 1 }', `{ 'a' }`, '{ [a] }', '{ [a, b]: 1 ', '{ []: 1 }', '{ a.b: 1 }', '{ -1: 1 }', '{ `a`: 1 }', '{ #a: 1 }', '{ ...}', '{ ...a: 1 }', '{ a = 1 }', '{ __proto__: a, __proto__: b }', `{ __proto__: a, '__proto__': b }`, '{ a() {} b() {} }', '{ a() => 1 }', '{ a: 1, }.b c', '{ await }', '{ yield }', '{ eval = 1 }']
  for (const source of objects) yield invalid('object-literal', `const o = ${source};`)
}

function* invalidTokens() {
  const tokens = {
    number: ['1a', '1_', '1__0', '1._0', '1_.0', '0_1', '1e', '1e+', '1e_1', '0x', '0xg', '0b2', '0b', '0o8', '0b1_', '0x_1', '1.5n', '1e3n', '01n', '3in []', '0b12', '1.a', '1.toString()', '.5.5', '1n1', '0xn', '1.2.3', '5..5'],
    string: [`'a`, `"a`, `'a\nb'`, `'\\x1'`, `'\\xg0'`, `'\\u12'`, `'\\u{}'`, `'\\u{110000}'`, `'\\u{1'`, `"a'`, `'\\u{g}'`, `'\\'`],
    template: ['`a', '`${a`', '`${}`', '`${a b}`', '`\\1`', '`\\x`', '`\\u{`', '`\\u{110000}`', '`${`', '`a``', '`\\08`', 'a?.`b`', 'a?.b`c`', '`${a;}`'],
    regexp: ['/a', '/[/', '/a\nb/', '/(/', '/)/', '/a/gg', '/a/x', '/a/uv', '/a/G', '/*/', '/a**/', '/[b-a]/', '/{1}/u', raw`/\u{110000}/u`, raw`/\p{Nope}/u`, raw`/\k<a>/u`, '/(?<a>.)(?<a>.)/', '/(?<1>.)/', raw`/(?<a>.)\k<b>/`, '/a{2,1}/', '/(?:/', '/+/', '/?a/', '/(?<a)/', raw`/\-/u`, '/[a--b&&c]/v', '/(?ii:a)/', '/(?i-i:a)/', raw`/[\d-z]/u`, raw`/\1/u`],
    identifier: ['@', 'a # b', raw`\u0031a`, raw`a\u{20}b`, raw`\u{}a`, raw`\x61`, raw`\u006`, 'a\\', 'a\u200b', '€', '1é', 'v\u2003\u200d', '§', '😀', raw`th\u0069s`, raw`n\u0075ll`, raw`\u0061wait`, raw`\u0074ypeof a`],
    comment: ['1 /* open', '1 /* a /* b */ */', '1 */ 2', '1 // a\u2028 )'],
  }
  for (const [kind, list] of Object.entries(tokens)) {
    for (const token of list) yield invalid(`token-${kind}`, `const value = ${token};`)
  }
  for (const token of ['--> closed', '\n--> closed', '/* a\n */ --> closed', ' #!/bin/node\n1;', 'var \\u{76}ar;', raw`v\u0061r a;`, raw`l\u0065t\na`, raw`let a, \u0061;`, raw`(a, \u{61}) => 1;`, raw`class C { #a; #\u0061; }`, raw`class C { #constr\u0075ctor; }`, raw`class C { x = () => \u0061rguments; }`, raw`let a; export { a, a as '\x61' };`, raw`let \ud835\udc9c;`, raw`({ g\u0065t x() {} });`, raw`export { a \u0061s b }; let a;`]) yield invalid('token-position', token)
}

function* invalidGrammar() {
  const operands = ['*', ',', '=', '=>', '.', ')', ']', ';', 'else', 'in', '?', ':', '||', '=== =', '+ *', '...', '?.', '?? ??', '** /', 'instanceof']
  const places = [o => `const a = 1 ${o};`, o => `f(${o} 1);`, o => `if (${o}) {}`]
  for (const [operand, place] of product(operands, places)) {
    const source = place(operand)
    if (source === 'const a = 1 ;;' || source === 'f(... 1);' || source === 'if (;) {}' && operand !== ';') continue
    yield invalid('operand', source)
  }
  const mixes = ['a ?? b || c', 'a || b ?? c', 'a && b ?? c', 'a ?? b && c', 'a ?? (b) || c', '-a ** b', '+a ** b', '!a ** b', '~a ** b', 'typeof a ** b', 'void a ** b', 'delete a.b ** c', 'a = b => c || d => e', 'a || () => {}', 'a ? b', 'a ? b : ', 'a ? : c', 'a => {} ()', 'a => {} || b', 'a => {}.x', '() + 1', 'a => b => ', 'new a?.b()', 'new a?.()', 'a?.b = 1', 'new.target', 'new import("x")', 'import()', 'import(...a)', 'import', 'import.other', 'import.meta.', 'typeof', 'void', 'delete', 'new', 'throw 1', 'a b', '1 2', '(a', 'a)', '[a', 'a]', '(a, )', '[...]', 'f(a b)', 'f(,)', 'f(a,,b)', 'f(...)', 'a..b', 'a.1', 'a.[0]', 'a?.', 'a[]', 'a[b', 'a.#', 'a++b', 'a++ ++', '++a++', 'a = = b', 'a !== = b', 'a <> b', 'var a', 'if (a) b', 'function', 'function (', 'function () {', 'function () }', 'function f { }', 'function f() => 1', 'function* () {', 'async function', 'async *() => {}', '*a', 'a ||= => b']
  for (const mix of mixes) yield invalid('expression', `x = ${mix};`)
  const statements = [
    'if {}', 'if a {}', 'if () {}', 'if (a)', 'if (a) else b;', 'if (a) {} else', 'if (a) b; c; else d;', 'else {}', 'while () {}', 'while (a)', 'do a while (b);', 'do {}', 'do {} while', 'do {} while ();', 'for () {}', 'for (;) {}', 'for (a; b) {}', 'for (a; b; c; d) {}', 'for (a, b of c);', 'for (let a, b of c);', 'for (let a = 1 of b);', 'for (const a = 1 in b);', 'for (var a = 1 in b);', 'for (var [a] = 1 in b);', 'for (let of a);', 'for (async of a);', 'for (let.x of a);', 'for (a of b, c);', 'for (var a of b, c);', 'for (a => 1 of b);', 'for (var i, j in {});', 'for (a in b of c);', 'for (const x of);', 'for (x of y) let\nz;', 'for each (a in b);', 'for (let x of y; ;);', 'for (var a = 1 in b ? c : d);',
    'switch {}', 'switch () {}', 'switch (a)', 'switch (a) { b; }', 'switch (a) { case: }', 'switch (a) { case 1 }', 'switch (a) { default: default: }', 'switch (a) { case 1: default }', 'switch (a) { case 1: else }', 'case 1:', 'default:',
    'try {}', 'try a; catch {}', 'try {} catch', 'try {} catch () {}', 'try {} catch (a, b) {}', 'try {} catch (a = 1) {}', 'try {} catch (...a) {}', 'try {} catch (a.b) {}', 'try {} finally', 'try {} finally {} catch {}', 'try {} catch {} catch {}', 'catch {}', 'finally {}', 'throw;', 'throw\na;',
    'var;', 'let;', 'var a b;', 'var a,;', 'var a = ;', 'var a += 1;', 'var 1;', 'var a.b;', 'var [a;', 'var { a;', 'let a = 1, = 2;', 'let [a] b;', 'const { a: } = b;', 'const { a b } = c;', 'const { "a" } = b;', 'const [a b] = c;', 'const [...] = a;',
    '{', '}', '{ a', '(', ')', '[', ']', '{ ( }', '( { )', '[ ( ] )', 'f(() => { )', 'debugger a;', 'a: ', 'a: b: ', '1: a;', 'a.b: c;', 'function f(a {}', 'function f(a,, b) {}', 'function f(,) {}', 'function f(a) { return', 'function f(...a, b) {}', 'function f(...a,) {}', 'function f(...a = 1) {}', 'function () {}', 'function* () {}', 'async function () {}', 'function f(a b) {}', 'function f() 1', 'function async f() {}', 'function f*() {}', 'function 1f() {}', 'var f = (a, b => ;', 'async function* f {}', 'enum A { B }', 'using x;', '{ using { a } = b; }', '{ using x = a; let x; }',
  ]
  for (const source of statements) yield invalid('statement', source)

  // Drop or double one delimiter in otherwise good programs.
  const programs = ['const f = (a) => { return [a, { b: a[0] }]; };', 'class A { m(b) { if (b) { this.c = [b]; } } }', 'f({ a: [1, (2)], b() { return `${[3]}`; } });', 'for (const [k, { v }] of g(1)) { h(k, [v]); }', 'switch (f(1)) { case [2][0]: { g(); } }']
  for (const program of programs) {
    for (const [at, char] of [...program].entries()) {
      if (/[)\]}]/.test(char) && program[at + 1] !== char) yield invalid('missing-delimiter', program.slice(0, at) + program.slice(at + 1))
      if (/[([{]/.test(char) && program[at - 1] !== '$') yield invalid('wrong-delimiter', `${program.slice(0, at)}${{ '(': '[', '[': '{', '{': '(' }[char]}${program.slice(at + 1)}`)
    }
  }
}

function* invalidModules() {
  const placed = [`import a from 'x';`, `import 'x';`, `import * as a from 'x';`, `export {};`, `export default 1;`, `export const a = 1;`, `export * from 'x';`]
  const places = [s => `{ ${s} }`, s => `function f() { ${s} }`, s => `if (1) ${s}`, s => `() => { ${s} };`, s => `label: ${s}`, s => `class A { static { ${s} } }`]
  for (const [item, place] of sample(placed, places)) yield invalid('module-placement', place(item))
  const sources = [
    'export { gone };', 'export { gone as here };', 'export { gone as default };', '{ let inner; } export { inner };', 'function f(p) {} export { p };', 'export { undefined };', 'export { Object };',
    'let a; export { a, a };', 'let a, b; export { a, b as a };', 'export let a; export { a };', 'export default 1; export default 2;', 'let a; export { a as default }; export default 1;', `export * as a from 'x'; export let a;`, `export { a } from 'x'; export { a } from 'y';`, `let a; export { a as 'b', a as b };`, 'export function f() {} export class g {} export { f as g };', 'export const { a, b: a2, ...c } = {}, d = 1; export { a as c };',
    `import a, { a } from 'x';`, `import { a, b as a } from 'x';`, `import * as a from 'x'; import a from 'y';`, `import a from 'x'; let a;`, `import a from 'x'; var a;`, `import a from 'x'; function a() {}`, `import a from 'x'; { var a; }`, `import { a as eval } from 'x';`, `import { eval } from 'x';`, `import { if } from 'x';`, `import { a as if } from 'x';`, `import { default } from 'x';`, `import { 'a' } from 'x';`, `import { a as 'b' } from 'x';`,
    `import a, from 'x';`, `import a b from 'x';`, `import { a, , b } from 'x';`, `import { a } 'x';`, `import { a } from x;`, `import { a } from;`, 'import { a };', 'import * from "x";', 'import * as from "x";', 'import a, b from "x";', 'import { a }, b from "x";', 'import * as a, { b } from "x";', 'import { a.b } from "x";', 'import { ...a } from "x";', 'import { a: b } from "x";', 'import { * as a } from "x";', 'import a from `x`;', 'import "a" from "x";', 'import (a) from "x";', 'import;', 'import a;', 'import from "x"; from "y"', 'import a from "x" b;', 'import "x" + "y";',
    `import a from 'x' with { type };`, `import a from 'x' with { type: json };`, `import a from 'x' with { type: 'a', type: 'b' };`, `import a from 'x' with { type: 'a'`, `import a from 'x' with { [type]: 'a' };`, `import a from 'x' with { 'type': 'a', type: 'b' };`,
    'export a;', 'export 1;', 'export var;', 'export default;', 'export default var a;', 'export default let a;', 'export default const a = 1;', 'export default 1, 2;', 'export default a b;', 'export default { a: };', 'export default function f() {} ();', 'export default class { constructor() {} constructor() {} }', 'export default async\n() => {};', 'export { a: b };', 'export { a b };', 'export { 1 as a };', 'export { if };', `export { 'a' };`, `export { 'a' as b };`, 'export { a as 1 };', 'export { a.b };', 'export {', 'export { , };', 'export { a,, b };', 'export * as a;', 'export *;', 'export * as from;', 'export * a from "x";', `export { a } from x;`, `export * from 'x', 'y';`, 'export function () {}', 'export class {}', 'export async () => {};', 'export if (1) {}', 'export (1);', 'export async;', 'export import a from "x";', 'export default export {};', raw`let a; export { a as '\ud800' };`, raw`import { '\udc00' as a } from 'x';`,
  ]
  for (const source of sources) yield invalid('module', source)
}
