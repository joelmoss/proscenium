// Benchmark only. JSX modules for the automatic runtime of React 18, built from structural
// combinations. Lowering may import react/jsx-runtime, or react when a key follows a spread. Each
// valid module exports plain data describing the elements it made, never an element. Values which
// JSON would lose are exported as strings starting with a tilde, and props as ordered pairs.
const raw = String.raw

// Appended to every valid module as a hoisted declaration.
const show = raw`
function show(value) {
  if (value === undefined) return '~undefined';
  if (typeof value === 'function') return '~function ' + (value.label ?? '');
  if (typeof value === 'symbol') return '~symbol';
  if (typeof value === 'number' && !Number.isFinite(value)) return '~' + value;
  if (value === null || typeof value !== 'object') return value;
  if (Array.isArray(value)) return value.map(show);
  if (value.$$typeof) {
    const tag = typeof value.type === 'symbol' ? '~fragment' : show(value.type);
    return { tag, key: value.key, ref: show(value.ref), props: pairs(value.props) };
  }
  return { object: pairs(value) };
}
function pairs(value) { return Object.entries(value).map(([name, item]) => [name, show(item)]); }
`

// Expands components, for cases where what they return matters.
const render = raw`
function render(node) {
  if (Array.isArray(node)) return node.flatMap(render);
  if (node === null || node === undefined || typeof node === 'boolean') return [];
  if (typeof node !== 'object') return [String(node)];
  const { type, props, key } = node;
  if (typeof type === 'symbol') return render(props.children);
  if (typeof type === 'function') {
    return render(type.prototype?.render ? new type(props).render() : type(props));
  }
  const { children, ...rest } = props;
  return [{ tag: type, key, props: show(rest), children: render(children) }];
}
`

const shown = (body, value) => `${body}\nexport default show(${value});\n${show}`
const rendered = (body, value) => `${body}\nexport default render(${value});\n${show}${render}`

function* permutations(items, size) {
  if (size === 0) {
    yield []
    return
  }
  for (const item of items) {
    for (const rest of permutations(items.filter(other => other !== item), size - 1)) yield [item, ...rest]
  }
}

function* textWhitespace() {
  // Compilers disagree about trimming a no-break space beside a line break, so none is placed there.
  const pieces = [
    'alpha', 'alpha beta', 'alpha   beta', 'al\u00a0pha', '{value}', '{" "}', '<b/>', '&amp;',
    `it's // not "code"`, 'tab\tinside', '/* text */', '\u{1f600} caf\u00e9',
  ]
  const layouts = [
    (x, y) => `${x}${y}`,
    (x, y) => `${x} ${y}`,
    (x, y) => ` ${x}  ${y} `,
    (x, y) => `\n  ${x}\n  ${y}\n`,
    (x, y) => `\n\n  ${x}\n\n\n  ${y}\n\n`,
    (x, y) => `${x}\n${y}`,
    (x, y) => `  ${x}  \n  ${y}  `,
    (x, y) => `\t${x}\t\n\t${y}\t`,
    (x, y) => `\r\n  ${x}\r\n  ${y}\r\n`,
    (x, y) => `\n  ${x}{/* gap */}\n  ${y}\n`,
    (x, y) => `${x}{}${y}`,
  ]
  for (const [i, x] of pieces.entries()) {
    for (const [j, layout] of layouts.entries()) {
      const y = pieces[(i + j + 1) % pieces.length]
      yield shown(`const value = 'V';\nconst node = <p>${layout(x, y)}</p>;`, 'node')
    }
  }
  const blanks = ['', ' ', '   ', '\t', '\n', ' \n ', '\n\n\t', '\r\n', '\u00a0', '\u2003']
  for (const blank of blanks) {
    yield shown('', `<p>${blank}</p>`)
    yield shown('', `<p>${blank}<b/>${blank}</p>`)
    yield shown('', `<>${blank}{1}${blank}{2}${blank}</>`)
  }
}

function* entities() {
  const forms = [
    '&amp;', '&lt;', '&gt;', '&quot;', '&apos;', '&nbsp;', '&copy;', '&Eacute;', '&hearts;', '&thetasym;',
    '&#65;', '&#x41;', '&#x1F600;', '&#128512;', '&#0065;', '&#x2028;', '&#123;', '&#60;b&#62;',
    '&amp;lt;', '&amp;amp;', '&unknown;', '&', '& ;', '&amp', '&#;', '&#x;', '&#xZZ;', '&#12a;', '&&amp;&', '&Amp;',
  ]
  for (const form of forms) {
    yield shown('', `<p>${form}</p>`)
    yield shown('', `<p>\n  one ${form} two\n  ${form}three${form}\n</p>`)
    yield shown('', `<p title="${form}" lang='a${form}b' />`)
    yield shown(`const value = 1;`, `<p>${form}{value}${form}<i>${form}</i></p>`)
    yield shown('', `<p title={"${form}"}>{'${form}'}{\`${form}\`}</p>`)
  }
}

function* attributes() {
  const kinds = [
    n => n,
    n => `${n}="double"`,
    n => `${n}='single'`,
    n => `${n}='say "hi"'`,
    n => `${n}="it's {not} <code>"`,
    n => raw`${n}="C:\new\u0041\"`,
    n => `${n}={1 + 1}`,
    n => `${n}=<i>x</i>`,
    n => `${n}=<><i/>y</>`,
    n => `${n}={<i ${n}={<b/>}/>}`,
    n => `${n}={{ a: 1, 'b-c': [2] }}`,
    n => `${n}={((x) => ({ x }))(3)}`,
    n => `data-${n}-x="dash"`,
    n => `xlink:${n}="colon"`,
    n => raw`${n}={/[}"'>]\/{2}/.source}`,
    n => `${n}={/* } */ 5 /* " */}`,
    n => `${n}\n  =\n  {6}`,
    n => `/* > */ ${n} /* = */ = /* " */ "comment"`,
    n => `// > line\n ${n}={void 0}`,
    n => `{...{ ${n}: null }}`,
  ]
  for (let i = 0; i < kinds.length; i++) {
    for (let j = i + 1; j < kinds.length; j++) {
      if ((i + j) % 4 === 0) continue
      const [one, two] = (i + j) % 2 ? [i, j] : [j, i]
      const list = `${kinds[one]('p')} ${kinds[two]('q')}`
      yield shown('', (i + j) % 3 ? `<a ${list}\n/>` : `<a ${list}\n>body</a>`)
    }
    yield shown('', `<a ${kinds[i]('p')} ${kinds[(i + 7) % kinds.length]('p')}\n/>`)
  }
  const names = [
    'class', 'for', 'if', 'default', 'new', 'await', 'constructor', 'toString', '$', '_', 'a1', 'a-', 'a--b',
    'aria-label', 'xml:lang', 'x-y:z-w', 'caf\u00e9', 'children',
  ]
  for (const name of names) {
    yield shown('', `<a ${name} />`)
    yield shown('', `<a ${name}="1" z ${name}={2}>{[3].map(n => n)}</a>`)
  }
}

// Every order of a key, a spread holding a key, a plain spread, an attribute and a ref. A key which
// follows a spread takes the createElement path.
function* spreadKeyOrder() {
  const items = [
    `key={log('key', 'own')}`,
    `{...log('keyed', { key: 'spread', a: 1 })}`,
    `{...log('plain', { a: 2, b: 3 })}`,
    `a={log('a', 4)}`,
    `ref={log('ref', target)}`,
    `{...log('children', { children: 'spread', ref: null })}`,
  ]
  const setup = `const order = [];
const target = { current: 0 };
function log(name, value) { order.push(name); return value; }`
  for (const size of [1, 2, 3]) {
    for (const [i, list] of [...permutations(items, size)].entries()) {
      const child = ['{log("child", 5)}', '', '{log("first", 6)}<i key={log("inner", 7)} />'][i % 3]
      const node = child ? `<li ${list.join(' ')}>${child}</li>` : `<li ${list.join(' ')} />`
      yield shown(`${setup}\nconst node = ${node};`, '[node, order]')
    }
  }
}

function* spreads() {
  const values = [
    'null', 'undefined', 'false', '0', '""', '"ab"', '[7, 8]', '{}', '{ a: 1 }', '(() => ({ a: 1 }))()',
    '(() => ({ get a() { return ++reads } }))()', 'Object.create({ hidden: 1 }, { a: { value: 2, enumerable: true } })',
    'new (class { a = 1; #b = 2; get c() { return 3 } })()', '{ ...{ a: 1 }, b: 2 }', '{ children: [1, 2] }',
    'flag && { a: 1 }', '!flag && { a: 1 }', 'flag ? { a: 1 } : { b: 1 }', '(reads++, { a: reads })',
    '{ [`a${reads}`]: <i/> }', '<i a="props"/>.props', '{ "data-a": 1, "x:y": 2 }',
  ]
  const uses = [
    v => `<a {...${v}} />`,
    v => `<a a="before" {...${v}} />`,
    v => `<a {...${v}} a="after">text</a>`,
    v => `<a {/* why */...${v}} {...${v}}><b {...${v}}/></a>`,
  ]
  for (const value of values) {
    for (const use of uses) yield shown('let reads = 0;\nconst flag = true;\nconst node = ' + use(value) + ';', '[node, reads]')
  }
}

function* keys() {
  const values = [
    '"plain"', '{1}', '{0}', '{""}', '{null}', '{undefined}', '{true}', '{NaN}', '{[1, 2]}', '{{ toString: () => "obj" }}',
    '{`t${1}`}', '"&lt;&#65;"', '{<i/>.type}', '{10n}',
  ]
  for (const value of values) {
    const key = `key=${value}`
    yield shown('', `<a ${key} />`)
    yield shown('', `<a b ${key} c><i/>x</a>`)
    yield shown('const rest = { b: 1 };', `<a {...rest} ${key}>x</a>`)
    yield shown('const { type: Group } = <></>;', `<Group ${key}><i/><b/></Group>`)
    yield shown('const Item = () => null;\nconst rest = { key: undefined, b: 2 };', `[<Item ${key} {...rest} />, <Item {...{ key: 'z' }} {...{}} />]`)
  }
}

function* childSequences() {
  const kinds = [
    'text', '{1}', '{""}', '{null}', '{undefined}', '{false}', '<i/>', '<></>', '{/* none */}', '{}',
    '{[1, <b key="b"/>]}', '{on ? <u/> : "off"}', '{`t${on}`}', '{() => 1}',
  ]
  const setup = 'const on = true;\n'
  for (const [i, one] of kinds.entries()) {
    yield shown(`${setup}const node = <p>${one}</p>;`, 'node')
    yield shown(`${setup}const node = <p children="attribute">${one}</p>;`, 'node')
    for (const [j, two] of kinds.entries()) {
      if ((i + j) % 3 === 0) continue
      const inner = one === 'text' || two === 'text' ? `${one}${two}` : `\n  ${one}\n  ${two}\n`
      yield shown(`${setup}const node = <p>${inner}</p>;`, 'node')
    }
  }
}

function* nesting() {
  const wraps = [
    x => `<p>${x}</p>`,
    x => `<>${x}<hr/></>`,
    x => `<Box label="b">before ${x}</Box>`,
    x => `<p title={${x.startsWith('<') ? x : `<>${x}</>`}} />`,
    x => `<ul>{[1, 2].map((n) => <li key={n}>{n}${x}</li>)}</ul>`,
    x => `<p>{on && <b>${x}</b>}{!on && <s>${x}</s>}</p>`,
  ]
  const setup = `const on = true;
const Box = ({ label, children }) => <section id={label}>{children}</section>;`
  for (const a of wraps) {
    for (const b of wraps) {
      for (const c of wraps) {
        if (a === b || b === c) continue
        const source = a(b(c('leaf')))
        yield rendered(setup, source)
      }
    }
  }
}

const shapes = [
  '<i/>',
  '<i a="1">text</i>',
  '<><i/>{two}</>',
  '<View.Part key="k" {...rest}>{two}<b/></View.Part>',
  '<View render={(n) => <b>{n}</b>} />',
]
const shapeSetup = `const two = 2;
const rest = { r: 1 };
const View = () => null;
View.label = 'View';
View.Part = () => null;
View.Part.label = 'Part';`

function* contexts() {
  const forms = [
    e => ['', `(${e})`],
    e => ['', `[${e}, , ${e}].length + [${e}].length`],
    e => ['', `{ one: ${e}, [${e}.key]: 1 }`],
    e => ['', `two ? ${e} : null`],
    e => ['', `!two ? null : ${e}`],
    e => ['', `two && ${e}`],
    e => ['', `null ?? ${e}`],
    e => ['', `(0, ${e})`],
    e => ['', `[typeof ${e}, !${e}, void ${e}]`],
    e => ['', `[${e} === ${e}, ${e} instanceof Object, 'props' in ${e}]`],
    e => ['', `[...[${e}], ...${e}.key ?? []]`],
    e => ['', `${e}.props`],
    e => ['', `${e}?.["props"]`],
    e => ['', '`a${' + e + '.key}b${typeof ' + e + '}`'],
    e => ['const tag = (strings, ...values) => [strings.raw, values];', 'tag`x${' + e + '}\\n${' + e + '}`'],
    e => [`const make = () => ${e};`, 'make()'],
    e => [`const make = () => (${e});`, '[make(), make() === make()]'],
    e => [`function make() { return ${e} }`, 'make()'],
    e => [`function make() {\n  return (\n    ${e}\n  );\n}`, 'make()'],
    e => [`function make() {\n  return\n  ${e}\n}`, 'make()'],
    e => [`function make() { if (two) return${e}; else return 0 }`, 'make()'],
    e => [`function make(node = ${e}) { return node }`, '[make(), make(1)]'],
    e => [`const { node = ${e}, ...others } = { a: 1 };`, '[node, others]'],
    e => [`const [node = ${e}] = [];`, 'node'],
    e => [`let node; node = ${e}`, 'node'],
    e => [`let node = null; node ??= ${e}\nlet other = 1; other &&= ${e}`, '[node, other]'],
    e => [`let node\nif (two) node = ${e}\nelse node = 0`, 'node'],
    e => [`let node;\nswitch (two) { case 1: node = 0; break; case 2: node = ${e}; default: }`, 'node'],
    e => [`const nodes = [];\nfor (let i = 0, node = ${e}; i < 2; i++) nodes.push(node, i)`, 'nodes'],
    e => [`const nodes = [];\nfor (const node of [${e}, ${e}]) { nodes.push(node) }`, 'nodes'],
    e => [`let caught;\ntry { throw ${e} } catch (node) { caught = node } finally { ${e} }`, 'caught'],
    e => [`function* make() { const sent = yield ${e}; yield* [sent, ${e}] }\nconst it = make();`, '[it.next().value, it.next(3).value, it.next().value]'],
    e => [`const make = async () => ${e};\nconst node = await make();`, 'node'],
    e => [`const node = await ${e};`, 'node'],
    e => [`class Made { node = ${e}; static node = ${e}; #hidden = ${e}; read() { return this.#hidden } }`, '[new Made().node, Made.node, new Made().read()]'],
    e => [`class Made { static node; static { this.node = ${e} } get own() { return ${e} } }`, '[Made.node, new Made().own]'],
    e => [`const made = { get node() { return ${e} }, make() { return ${e} } };`, '[made.node, made.make()]'],
    e => [`const nodes = [1, 2].map((n) => [n, ${e}]);`, 'nodes'],
    e => [`const node = ((x) => x)(${e});`, 'node'],
    e => [`const node = new (class { constructor(x) { this.x = x } })(${e}).x;`, 'node'],
    e => [`outer: { ${e}; break outer }\nconst node = ${e}`, 'node'],
    e => [`var node = ${e}, next = ${e};\n;[1].forEach(() => { node = [node, next] })`, 'node'],
    e => [`export const node = ${e};\nexport { node as again };`, 'node'],
    e => [`let n = 0;\ndo ${e}\nwhile (++n < 2)`, 'n'],
  ]
  for (const form of forms) {
    for (const shape of shapes) {
      const [body, value] = form(shape)
      yield shown(`${shapeSetup}\n${body}`, value)
    }
  }
}

function* closures() {
  // Each source leaves a list of values or functions; each use puts them in an element.
  const captures = [
    'const reads = [];\nfor (let i = 0; i < 3; i++) reads.push(() => i);',
    'const reads = [];\nfor (var i = 0; i < 3; i++) reads.push(() => i);',
    'const reads = [];\nfor (const i in { a: 1, b: 2 }) reads.push(() => i);',
    'const reads = [];\nfor (const { i, j = i } of [{ i: 1 }, { i: 2, j: 3 }]) reads.push(() => i + j);',
    'let count = 0;\nconst next = () => ++count;\nconst reads = [next, next, () => count];',
    'const adder = (a) => (b = a) => a + b;\nconst reads = [adder(1), () => adder(2)(5)];',
    'const reads = [1, 2].map(function (n) { return () => n * this.by }, { by: 10 });',
    'const reads = [1, 2].map(function (n) { const read = () => this.by + n; return read }, { by: 10 });',
    'function outer(x) { { const x = "inner"; var read = () => x } return [read, () => x] }\nconst reads = outer("outer");',
    'function outer() { return [() => late, typeof hoisted]; function hoisted() {} }\nconst late = "late";\nconst reads = [outer()[0], () => outer()[1]];',
    'const reads = [];\ntry { throw "e" } catch (error) { reads.push(() => error) }',
    'class Store { #n = 1; read = () => this.#n++ }\nconst store = new Store();\nconst reads = [store.read, store.read];',
    'function rest(first, ...others) { return () => [first, others.length, arguments.length].join() }\nconst reads = [rest(1), rest(1, 2, 3)];',
    'const reads = [function self(n = 3) { return n ? n + self(n - 1) : 0 }];',
  ]
  const uses = [
    'reads.map((read, i) => <li key={i}>{read()}</li>)',
    'reads.map((read, i) => <li key={i} onClick={() => read()} />).map((node) => node.props.onClick())',
    '<ul>{reads.map((read) => <li key={`k${read()}`} {...{ value: read() }} />)}</ul>',
    '((List) => List({ children: (read) => <b>{read()}</b> }))(({ children }) => <>{reads.map((read) => children(read))}</>)',
    '<p first={reads[0]()} last={reads.at(-1)()}>{reads.map((read) => read()).join("|")}</p>',
    'reads.reduce((inner, read) => <div data-value={read()}>{inner}</div>, <br/>)',
    '(function* () { for (const read of reads) yield <i>{read()}</i> })().next().value',
  ]
  for (const capture of captures) {
    for (const use of uses) yield shown(capture, use)
  }
}

function* tags() {
  const setups = [
    ['', 'div'], ['', 'my-element'], ['', 'My-element'], ['', 'svg:path'], ['', 'h1'], ['', 'constructor'], ['', 'var'],
    ['const div = () => null; div.label = "shadow";', 'div'],
    ['const Div = "div";', 'Div'],
    ['const $ = "dollar";', '$'],
    ['const _ = "under";', '_'],
    ['const $a1 = "mixed";', '$a1'],
    ['const \u00c9l = "unicode";', '\u00c9l'],
    ['const ui = { item: "li" };', 'ui.item'],
    ['const ui = { deep: { Item: "li" } };', 'ui.deep.Item'],
    ['const UI = { default: "keyword", class: "x" };', 'UI.default'],
    ['const UI = { class: "keyword" };', 'UI.class'],
    ['const UI = new Proxy({}, { get: (_, name) => `proxy-${String(name)}` });', 'UI.Any'],
    ['let reads = 0;\nconst UI = { get Item() { return `read-${++reads}` } };', 'UI.Item'],
    ['class Item { render() { return null } static label = "class" }', 'Item'],
    ['const Item = Object.assign(() => null, { label: "assigned" });', 'Item'],
    ['const { type: Group } = <></>;', 'Group'],
    ['const [Item, { Other = Item }] = ["array", {}];', 'Other'],
  ]
  const uses = [
    t => `<${t}/>`,
    t => `<${t}>x<${t} a="1"></${t}></${t}>`,
    t => `< ${t} a={<${t}/>} > {1} </ ${t} >`,
    t => `<${t}\n  // comment\n  a\n>{/* c */}<${t}/></${t}\n>`,
    t => `[<${t} key="1"/>, <${t} {...{ a: 1 }}>y</${t}>].map((node) => node)`,
  ]
  for (const [setup, tag] of setups) {
    for (const use of uses) yield shown(setup, use(tag))
  }
  const receivers = [
    ['class Host { Part = "own"; make() { return USE } }', 'new Host().make()'],
    ['class Host { static Part = "static"; static node = USE }', 'Host.node'],
    ['class Host { static Part = "static"; static { this.node = (() => USE)() } }', 'Host.node'],
    ['const host = { Part: "object", make() { return [1].map(() => USE) } };', 'host.make()'],
    ['function make() { return USE }', 'make.call({ Part: "called" })'],
    ['class Base { get Part() { return "getter" } }\nclass Host extends Base { make = () => USE }', 'new Host().make()'],
  ]
  for (const [body, value] of receivers) {
    for (const use of ['<this.Part/>', '<this.Part a="1">x</this.Part>', '<><this.Part/><p>{<this.Part key="k"/>}</p></>']) {
      yield shown(body.replace('USE', use), value)
    }
  }
}

function* fragments() {
  const inners = [
    '', 'text', '{1}', '<i/>', '<></>', '<i/><b/>', '\n  one\n  <i/>\n', '{[<i key="1"/>]}', '{null}', '<><i/></>{" "}<><b/></>',
  ]
  const uses = [
    x => `<>${x}</>`,
    x => `< >${x}</ >`,
    x => `<\n>${x}</ /* close */>`,
    x => `<p a={<>${x}</>}><>${x}</></p>`,
    x => `<Group key="g">${x}</Group>`,
    x => `[<Group {...{ key: 's' }}>${x}</Group>, <>${x}</>].map((node) => node.type === Group && node)`,
  ]
  for (const inner of inners) {
    for (const use of uses) yield shown('const Group = (<></>).type;', use(inner))
  }
}

// Places where a lexer must choose between JSX, comparison, division, regular expressions,
// comments, strings and templates.
function* lexing() {
  const values = [
    'a < b', 'a<b', 'a <b, b> a', '[a < b, <b/>]', '[a<b, a>b]', 'a < <b/>.props.x', '(a < b) > c', 'a << b >> c',
    '<b/>.props / 2', '<b></b>.type / 2 / 1', '(<b/>) / a / b', '[<b/>, /b/.source]', '[<b>{/}/.source}</b>]',
    '<b>{/</.test("<")}</b>', '<b>{/[/}]/.source}</b>', '<b>{a / b}{b / a}</b>', '<b>{a++ / b}{/x/g.flags}</b>',
    '<b>/not a regexp/</b>', '<b>// not a comment</b>', '<b>/* not a comment */</b>', '<b>{// a comment }\n1}</b>',
    '<b>{/* } </b> */ 1}</b>', '<b>{"</b>"}</b>', "<b>{'}'}</b>", '<b>{`}`}</b>', '<b>{`${`}${1}`}`}</b>',
    '<b>{`${<i>`</i>}`.length}</b>', '<b>{`<i>${{ x: "}" }.x}</i>`}</b>', '<b>"unclosed</b>', "<b>don't</b>",
    '<b>`tick ${a}</b>', '<b>\\n \\u0041 \\</b>', '<b>a = b; c, d</b>', '<b>()[]?:|&^%$#@!~*+-</b>', '<b>;</b>',
    '<b>import x from "y"; export default 1</b>', '<b>return function class</b>', '<b>{{ a: 1 }.a}</b>',
    '<b>{({}).a}</b>', '<b>{{}}</b>.props', '<b>{[{ a: { b: 1 } }][0].a.b}</b>', '<b>{function () { return "}" }()}</b>',
    '<b>{class { static x = 1 }.x}</b>', '<b>{((x) => { { return x } })(1)}</b>', '<b>{(a, b)}</b>', '<b>{a ? b : c}</b>',
    '<b>{a > b}</b>', '<b>{a < b}</b>', '<b>{a >> b}{a >= b}{a => b}</b>', '<b x={a > b} y={a / b}/>', '<b x="/>"/>',
    `<b x='</b>'>y</b>`, '<b x="{a}"/>', '<b x="// y"/>', '<b x="/* y */"/>', '<b x={"\\""} y="\\"/>', '<b x="a\tb"/>',
    '<b x={`"${a}"`}/>', '<b x=\n"1"\n/>', '<b\u00a0x="1"/>', '<b\tx="1"/>', '<b x="1"y="2"/>', '<b x="1"{...{ z: 1 }}y/>',
    '<b x={1}y={2}>{3}</b>', '<b/* c */x="1"/* d *//>', '<b// c\nx="1"/>', '<b x="1"/ >', '<b><b><b/></b><b/></b>',
    '<b><i></i></b>', '<b>{<i>{<u>{1}</u>}</i>}</b>', '(<b/>, <i/>)', '(<b x="1"/>)["props"]["x"]', '<b x="1"/>?.props?.x',
    '{ b: <b/>, i: <i/> }', '((x) => <b>{x}</b>)(1)', '(<b/>) ? 1 : 2', '<b/> ? <i/> : <u/>', '<b/> || 1', '<b/> && 1',
    '<b/> ?? 1', '<b/> !== <b/>', '[<b/>].concat(<i/>)', '`${<b x="}"/>.props.x}`', '!<b/>', 'typeof<b/>', 'void <b/>',
    '-<b/>', '<b/> + ""', '<b/> * 1', '<b>&lt;/b&gt;</b>', '<b>{"\\u007d"}{"&amp;"}</b>', '<b>{/*<!-- c -->*/}</b>',
    '<b>{a}{" "}{b}{","}</b>', '<b>{a}, {b}</b>', '<b>\u2028</b>', '<b x="\u2028"/>', '<b>\u{1f468}\u200d\u{1f469}</b>',
    '<b>#!</b>', '<b>@decorator</b>', '<b>{"use strict"}</b>', '<b>{a}/{b}</b>', '<b>{a}//{b}</b>', '<b>{a} = {b}</b>',
    '<b>{"a"}{`b`}{/c/.source}</b>', '<b>{(() => {})()}</b>', '<b>{[]}</b>', '<b>{-1}{+1}{!1}{~1}</b>', '<b>{a?.b}{a?.5:1}</b>',
    '<b>{a--}{--a}</b>', '<b>{b ** a ** 1}</b>', '<b>{0.1 + 0.2}{1e3}{0xff}{1_000}{.5}{5.}</b>',
  ]
  for (const value of values) yield shown('let a = 1, b = 2, c = 3;', value)
  const statements = [
    ['const x = <b/>\nconst y = <i/>', '[x, y]'],
    ['const x = <b/>\n;[1].map(() => 1)', 'x'],
    ['const x = <b/>\n["type"]', 'x'],
    ['const x = <b/>\n.type', 'x'],
    ['const x = 8\n/2/1', 'x'],
    ['const x = <b/>\nlet y = 1\n++y', '[x, y]'],
    ['<b/>;\n<i/>;\nconst x = 1', 'x'],
    ['{ <b/> }\nconst x = 1', 'x'],
    ['if (<b/>) var x = 1', 'x'],
    ['var x = 0; while (x < 1) x++, <b/>', 'x'],
    ['const f = () => <b/>\nconst x = f()', 'x'],
    ['const f = () => { <b/> }\nconst x = f()', 'x'],
    ['const x = /<b>/.test("<b>")', 'x'],
    ['const x = 1 /<b/>.props.x', 'x'],
    ['let n = 1; const x = n++ < 2, y = n-- > 1', '[x, y, n]'],
    ['const x = [1]\nconst y = x[0] < 2, z = <b/>', '[y, z]'],
    ['const x = ({}) < 1, y = (1) < 2', '[x, y]'],
    ['/* <b> */ const x = 1 // </b>', 'x'],
    ['"use strict"; const x = <b>"use strict"</b>', 'x'],
    ['const async = (x) => x, x = async(<b/>)', 'x'],
    ['const of = [<b/>]; let x; for (x of of) ;', 'x'],
    ['const get = <b/>, set = { get, set: 1 }', 'set'],
    ['label: for (;;) { <b/>; break label }\nconst x = 1', 'x'],
    ['const type = "t", x = <b type={type} type2/>', 'x'],
  ]
  for (const [body, value] of statements) yield shown(body, value)
}

function* evaluationOrder() {
  const setup = `const order = [];
function mark(name, value) { order.push(name); return value }
function fail(name) { order.push(name); throw new RangeError(name) }
const UI = { get Tag() { return mark('tag', 'x-tag') }, get Bad() { return fail('bad') } };`
  const nodes = [
    '<UI.Tag a={mark("a", 1)} b={mark("b", 2)}>{mark("c", 3)}</UI.Tag>',
    '<UI.Tag a={mark("a", 1)} key={mark("k", 2)} b={mark("b", 3)}>{mark("c", 4)}</UI.Tag>',
    '<UI.Tag a={fail("a")} b={mark("b", 2)}>{mark("c", 3)}</UI.Tag>',
    '<UI.Tag a={mark("a", 1)}>{fail("c")}{mark("d", 3)}</UI.Tag>',
    '<UI.Tag key={fail("k")} a={mark("a", 1)}>{mark("c", 3)}</UI.Tag>',
    '<UI.Tag {...mark("s", { get a() { return fail("get") } })} b={mark("b", 2)}/>',
    '<UI.Tag {...mark("s", { get a() { return mark("get", 1) } })} a={mark("a", 2)}/>',
    '<UI.Tag {...mark("s", {})} key={mark("k", 1)}>{mark("c", 2)}</UI.Tag>',
    '<UI.Bad a={mark("a", 1)}/>',
    '<UI.Tag key={{ toString() { return mark("string", "k") } }} a={mark("a", 1)}/>',
    '<UI.Tag key={{ toString() { return fail("string") } }} a={mark("a", 1)}/>',
    '<UI.Missing.Tag a={mark("a", 1)}/>',
  ]
  const uses = [
    n => n,
    n => `<p before={mark("before", 0)}>${n}{mark("after", 0)}</p>`,
    n => `<p slot={${n}} key={mark("outer key", 0)}>{mark("after", 0)}</p>`,
    n => `<>{mark("before", 0)}${n}<i>{mark("after", 0)}</i></>`,
    n => `mark("skip", false) && ${n}`,
    n => `[1, 2].map((n) => mark(n, ${n}))`,
    n => `((node = ${n}, next = mark("next", node.type)) => next)()`,
  ]
  for (const node of nodes) {
    for (const use of uses) {
      yield shown(`${setup}
let result;
try { result = ${use(node)} } catch (error) { result = error.constructor === RangeError ? error.message : error instanceof TypeError }`, '[result, order]')
    }
  }
}

function* components() {
  const definitions = [
    'const C = (props) => <b {...props} />;',
    'const C = ({ a = 1, children, ...rest }) => <b data-a={a} {...rest}>{children}</b>;',
    'function C({ a: { b: [first] = [0] } = {}, children = "none" }) { return <b title={first}>{children}</b> }',
    'function C({ children }) { return children ?? null }',
    'function C({ children }) { return [].concat(children).reverse().map((child, i) => <i key={i}>{child}</i>) }',
    'function C({ children }) { return typeof children === "function" ? children(<u/>, 2) : <s>{children}</s> }',
    'const C = ({ a }) => <b a={a} />;\nC.defaultProps = { a: "default" };',
    'class C { constructor(props) { this.props = props } render() { const { a, children } = this.props; return <b a={a}>{children}</b> } }',
    'class Base { constructor(props) { this.props = props } render() { return <b>{this.body()}</b> } }\nclass C extends Base { body() { return <i>{this.props.children}</i> } render() { return <>{super.render()}!</> } }',
    'const wrap = (Inner) => (props) => <div><Inner {...props} wrapped /></div>;\nconst C = wrap(({ wrapped, children }) => wrapped && <b>{children}</b>);',
    'const C = ({ depth = 2, children }) => depth ? <div><C depth={depth - 1}>{children}</C></div> : children;',
    'let calls = 0;\nfunction C({ children }) { const id = ++calls; return <b id={id}>{children}{id}</b> }',
    'const C = ({ as: Tag = "span", ...props }) => <Tag {...props} />;',
    'const C = ({ slots: { head: Head, ...slots } = {}, children }) => <>{Head && <Head {...slots} />}{children}</>;',
  ]
  const uses = [
    '<C/>',
    '<C a="given">one</C>',
    '<C a={undefined} title="t">one{2}<i/></C>',
    '<C a={{ b: [5] }}><C><C/></C></C>',
    '<C as="q" slots={{ head: (p) => <h1 {...p} />, id: "h" }} children="attribute" />',
    '<>{[1, 2].map((n) => <C key={n}>{n}</C>)}<C {...{ children: ["x", "y"] }} /></>',
  ]
  for (const definition of definitions) {
    for (const use of uses) yield rendered(definition, use)
  }
  const renderProp = 'const C = ({ children, ...props }) => <s>{children(<u/>, props)}</s>;'
  yield rendered(renderProp, '<C n={2}>{(node, { n }) => <em>{node}{n}</em>}</C>')
  yield rendered(renderProp, '<C children={(node) => <C>{(inner) => <>{node}{inner}</>}</C>} />')
}

// User bindings named like the helpers a compiler is likely to add.
function* helperNames() {
  const names = ['jsx', '_jsx', 'jsxs', '_jsxs', 'Fragment', '_Fragment', 'createElement', '_createElement', 'React', '$jsx', '_jsxRuntime', 'e']
  const elements = ['<p/>', '<p>{NAME}<i/></p>', '<>{NAME}</>', '<p {...{ a: 1 }} key={typeof NAME}>{NAME}</p>']
  const scopes = [
    (n, e) => [`const ${n} = 'mine';\nconst node = ${e};`, `[node, ${n}]`],
    (n, e) => [`function make(${n}) { return ${e} }`, `make('argument')`],
    (n, e) => [`const node = (() => { let ${n} = 'inner'; { var other = ${e} } return [other, ${n}] })();`, 'node'],
    (n, e) => [`let node;\ntry { throw 'caught' } catch (${n}) { node = ${e} }`, 'node'],
    (n, e) => [`function ${n}() { return 'called' }\nconst node = [${e}, ${n}()];`, 'node'],
    (n, e) => [`const make = ({ ${n} = 'default' }) => ${e};`, `[make({}), typeof ${n}]`],
  ]
  for (const [i, name] of names.entries()) {
    for (const [j, element] of elements.entries()) {
      for (const [k, scope] of scopes.entries()) {
        if ((i + j + k) % 2) continue
        const [body, value] = scope(name, element.replaceAll('NAME', name))
        yield shown(body, value)
      }
    }
  }
}

// Nothing here depends on a check which esbuild or Oxc's parser leaves out: scope errors, stray > and
// } in text (esbuild only warns), or the contents of a regular expression.
function* invalidElements() {
  const elements = [
    '<a></b>', '<a><b></a></b>', '<a>', '<a><b></a>', '<a', '<a b', '<a b=', '<a b="', '<a/', '</a>', '<a></a', '<></a>', '<a></>',
    '<>', '<><a></>', '<a.b></a.c>', '<a.b></a>', '<a:b></a:c>', '<a-b></a_b>', '<A></a>', '<a.></a.>', '<a..b/>', '<.a/>',
    '<a:/>', '<a:b:c/>', '<a:b.c/>', '<a.b:c/>', '<1a/>', '<a[0]/>', '<a()/>', '<"a"/>', '<{a}/>', '<#a/>',
    '<a b=1/>', '<a b=c/>', '<a b={}/>', '<a b={/* c */}/>', '<a b=`c`/>', '<a b=={1}/>', '<a "b"/>', '<a {b}/>', '<a {...}/>',
    '<a {...b, ...c}/>', '<a {b: 1}/>', '<a ...b/>', '<a b.c="1"/>', '<a [b]="1"/>', '<a 1b/>', '<a =b/>', '<a b="1" = "2"/>',
    '<a b={1/>', '<a b={1}}/>', '<a b:="1"/>', '<a b:c:d="1"/>', '<a, b/>', '<a>{</a>', '<a>{1</a>',
    '<a><</a>', '<a>1 < 2</a>', '<a>{"</a>', '<a>{/* </a>', '<a>{// c }</a>', '<a b></a b>',
    '<a></a/>', '<a/></a>', '<a/><b/>', '<a></a><b></b>', '<></><></>', '<a b=<c>/>', '<a b=<c/>', '<a><!-- c --></a>', '<!a/>', '<?a?>',
  ]
  const places = [
    e => `const node = ${e};`,
    e => `export default (${e});`,
    e => `const make = () => { return ${e} };`,
    e => `const node = <p>{${e}}</p>;`,
    e => `const node = <p slot={${e}}>text</p>;`,
    e => 'const text = `${' + e + '}`;',
    e => `const list = [${e}, 1];`,
  ]
  for (const [i, element] of elements.entries()) {
    for (const [j, place] of places.entries()) {
      if (j === 0 || (i + j) % 2) yield place(element)
    }
  }
}

function* invalidExpressions() {
  const expressions = [
    'const x = 1', 'let x', 'return 1', 'if (a) {}', 'for (;;) {}', 'throw 1', 'a b', '1 +', 'a;', 'a; b', 'a,', ',a', '...', 'a...b',
    '(a', 'a)', '[a', 'a ? b', 'a ? : b', 'function () { return', '=> 1', '(1) => 2', 'a = ', '1 = 2', 'import x from "y"', 'export default 1',
    '/a', '"a', 'new', 'typeof', 'a..b', 'a?.', '{ a: }', '{ a b }', 'class { x( }', 'break', 'yield 1', 'with (a) b',
    'a ?? b || c', '-1 ** 2', 'new.target', 'async () => { await }', '({ a = 1 })', '1a', '"\\u{110000}"',
  ]
  const uses = [
    x => `const a = 1, b = 2, c = 3;\nconst node = <p>{${x}}</p>;`,
    x => `const a = 1, b = 2, c = 3;\nconst node = <p q={${x}} />;`,
    x => `const a = 1, b = 2, c = 3;\nconst node = <p {...${x}} />;`,
  ]
  for (const expression of expressions) {
    for (const use of uses) yield use(expression)
  }
}

function* invalidTargets() {
  yield* [
    '<a/> = 1', '<a/>++', '--<a/>', '<a/> += 1', '[<a/>] = [1]', '({ x: <a/> } = {})', 'for (<a/> of []) ;', 'for (<a/> in {}) ;',
    'const <a/> = 1', 'let f = (<a/>) => 1', 'function f(<a/>) {}',
  ]
}

function* invalidUses() {
  yield* [
    'function <a/>() {}', 'class <a/> {}', 'class A extends <a> {}',
    'const x = { <a/> }', 'const x = { <a/>: 1 }', 'const x = { get <a/>() {} }', 'class A { <a/> = 1 }', 'import <a/> from "x"',
    'export <a/>', 'export { <a/> }', 'export const <a/> = 1', 'const x = y.<a/>', 'const x = y?.<a/>', 'const x = <a/> <b/>',
    'const x = 1 <a/>', 'const x = <a/> 1', 'const x = <a/> y', 'if <a/> {}', 'while <a/> ;', 'try { } catch (<a/>) { }',
    'switch (1) { <a/> }', 'switch (1) { case <a/> 1 }', '<a/>: 1', 'break <a/>', 'throw\n<a/>', 'new <a/', 'const x = `${<a>}`',
    'const x = async <a/>', 'const x = (<a/>', 'const x = [<a/>', 'const x = <a/>)', 'const x = <a/>]', 'const x = <a/>}',
    'const x = () => <a/> => 1', 'const x = <a/>.', 'const x = <a/>[', 'const x = <a/>(', 'const x = <a/> ? 1', 'const x = <a/> +',
    'export default <a/>; export default <b/>',
    'function f() { return <a>{await g()}</a> }',
    'function* f() { const g = () => <a>{yield 1}</a> }',
    'const enum = <a/>', 'const x = <a b={1} {...} />',
    'const x; <a/>',
  ]
}

const valid = {
  'jsx-text-whitespace': textWhitespace,
  'jsx-entities': entities,
  'jsx-attributes': attributes,
  'jsx-spread-key-order': spreadKeyOrder,
  'jsx-spreads': spreads,
  'jsx-keys': keys,
  'jsx-child-sequences': childSequences,
  'jsx-nesting': nesting,
  'jsx-contexts': contexts,
  'jsx-closures': closures,
  'jsx-tags': tags,
  'jsx-fragments': fragments,
  'jsx-lexing': lexing,
  'jsx-evaluation-order': evaluationOrder,
  'jsx-components': components,
  'jsx-helper-names': helperNames,
}
const invalid = {
  'jsx-invalid-elements': invalidElements,
  'jsx-invalid-expressions': invalidExpressions,
  'jsx-invalid-targets': invalidTargets,
  'jsx-invalid-uses': invalidUses,
}

export function* cases() {
  for (const [families, ok] of [[valid, true], [invalid, false]]) {
    for (const [family, sources] of Object.entries(families)) {
      for (const source of sources()) yield { family, source, valid: ok }
    }
  }
}
