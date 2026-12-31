// Compares the computed styles of compiled CSS with those of the source CSS in Chromium. Plain CSS
// is its own reference. A CSS Module has a hand-written one, with the class `title` of
// `card.module.css` written as `card-title`. Pass case names to run only those.
//
// Every request is answered from memory. One to another origin, or for a missing file, is a failure.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, extname, join, resolve } from 'node:path'
import { runInNewContext } from 'node:vm'
import { chromium } from 'playwright'

const base = realpathSync(mkdtempSync(join(tmpdir(), 'flyrail-css-')))
const output = join(base, 'out.js')
const bin = resolve(import.meta.dirname, '../../../../tmp/flyrail-js/release', process.platform === 'win32' ? 'flyrail-js.exe' : 'flyrail-js')
const compile = (config, entry) => spawnSync(bin, ['rails', config, entry, output], { encoding: 'utf8' })
const read = ext => readFileSync(join(base, `out.${ext}`), 'utf8')

const origin = 'http://flyrail.test'
const types = { '.css': 'text/css', '.html': 'text/html', '.svg': 'image/svg+xml' }
const icon = '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>'
const red = 'rgb(255, 0, 0)'
const green = 'rgb(0, 128, 0)'
const blue = 'rgb(0, 0, 255)'
const black = 'rgb(0, 0, 0)'
const white = 'rgb(255, 255, 255)'

// files:    sources, by path from the directory of the case
// imports:  what the JS entry imports, in order. Default: main.css
// links:    the reference stylesheets, in order. Default: `imports`
// native:   the reference for CSS Modules, instead of `links`
// composed: the reference classes of names that compose others
// html:     the body, given the class names of each module. `data-t` names an element
// expect:   styles that the reference itself must have, so that a case cannot pass by doing nothing
// views:    the viewports and media to compare in, each with its own `expect` if it has one
// times:    the milliseconds to hold animations at
// loads:    files that the reference must request. Both pages must request the same files
const cases = {
  nesting: {
    files: {
      'main.css': `
        .card { color: red; margin-top: 1px;
          .title { color: green; .deep & { padding-left: 3px } }
          & > .child { color: blue }
          > .child { padding-top: 4px }
          + .next { color: green }
          ~ .later { padding-top: 5px }
          &.active { border-top: 2px solid blue }
          .dark & { background-color: black }
          &:not(.plain):has(> .child)::before { content: "a  b"; color: green }
          @media (min-width: 1px) { margin-top: 2px; .title { margin-left: 6px } }
          @supports (display: grid) { display: grid; & .title { margin-right: 7px } }
          margin-top: 3px;
        }
        #strong, .weak { & p { color: green } }
        .weak p { color: red }
        .twice { & & { color: green } }
        .outer { .middle { .inner { color: blue } &.inner { color: red } } }
        h2 { .heading & { color: green } &.big { font-size: 40px } }
      `,
    },
    html: () => `
      <div class="deep dark"><section class="card active" data-t="card">
        <b class="title" data-t="title">t</b><i class="child" data-t="child">c</i>
      </section><div class="next" data-t="next"></div><div class="later" data-t="later"></div></div>
      <div class="weak"><p data-t="weak">p</p></div>
      <div class="twice"><div class="twice" data-t="twice"></div></div>
      <div class="outer"><div class="middle inner" data-t="both"><b class="inner" data-t="inner"></b></div></div>
      <div class="heading"><h2 class="big" data-t="heading">h</h2></div>`,
    expect: {
      card: { 'margin-top': '3px', 'background-color': black, color: red, display: 'grid' },
      'card::before': { content: '"a  b"', color: green },
      title: { color: green, 'padding-left': '3px', 'margin-left': '6px', 'margin-right': '7px' },
      child: { color: blue, 'padding-top': '4px' },
      next: { color: green },
      later: { 'padding-top': '5px' },
      weak: { color: green },
      twice: { color: green },
      both: { color: red },
      inner: { color: blue },
      heading: { color: green, 'font-size': '40px' },
    },
  },

  selectors: {
    files: {
      'main.css': `
        .sm\\:flex , .w-1\\/2 { display : flex }
        .\\31 0 .\\66 oo { color: green }
        .é { color: blue }
        [ data-a ~= "two" ] { color: red }
        [data-b="x  ]{y"] { color: green }
        [data-c = "LOUD" i] { color: blue }
        li:nth-child( 2n + 1 of .odd ) { color: green }
        li:nth-last-child(-n+1) { padding-top: 2px }
        :is( ul , ol ) > li + li ~ li { margin-top: 3px }
        :where(#none, .low) { color: red }
        .low { color: green }
        .kids :not(b , i) { color: blue }
        .kids:has(> em) > * { margin-left: 4px }
        div *:empty { padding-left: 5px }
        .a/* no space */.b { color: green }
        .a /* a space */ .c { color: blue }
        input:checked + label { color: green }
        input:disabled ~ label { font-weight: 700 }
        ul li::marker { color: red }
        q::before { content: "\\201C /* text */  " } q::after { content: '\\'' "}" }
      `,
    },
    html: () => `
      <div class="sm:flex" data-t="escaped"></div><div class="w-1/2" data-t="slash"></div>
      <div class="10"><b class="foo" data-t="digits"></b></div><div class="é" data-t="unicode"></div>
      <b data-a="one two" data-t="word"></b><b data-b="x  ]{y" data-t="bracket"></b><b data-c="loud" data-t="case"></b>
      <ul><li data-t="li1">1</li><li class="odd" data-t="li2">2</li><li class="odd" data-t="li3">3</li>
        <li class="odd" data-t="li4">4</li></ul>
      <p class="low" data-t="low"></p>
      <div class="kids"><b data-t="b">b</b><em data-t="em">e</em></div>
      <div><s data-t="empty"></s></div>
      <div class="a b" data-t="joined"></div><div class="a"><b class="c" data-t="spaced"></b></div>
      <input type="checkbox" checked disabled><label data-t="label">l</label><q data-t="q">q</q>`,
    expect: {
      escaped: { display: 'flex' },
      slash: { display: 'flex' },
      digits: { color: green },
      unicode: { color: blue },
      word: { color: red },
      bracket: { color: green },
      case: { color: blue },
      li2: { color: green },
      li4: { color: green, 'padding-top': '2px', 'margin-top': '3px' },
      low: { color: green },
      em: { color: blue, 'margin-left': '4px' },
      empty: { 'padding-left': '5px' },
      joined: { color: green },
      spaced: { color: blue },
      label: { color: green, 'font-weight': '700' },
      'q::before': { content: '"\u201c/* text */  "' },
      'q::after': { content: '"\'}"' },
    },
  },

  layers: {
    files: {
      'main.css': `
        @layer base, theme.light, theme.dark, last;
        @layer last { .a { color: green } .b { color: red !important } }
        @layer base { .a#a { color: red } .b { color: green !important } .c { color: green } }
        @layer theme { .d { color: green }
          @layer dark { .d { color: red } .e { color: green } }
          @layer light { .e#e { color: red } } }
        @layer { .f { color: red } }
        @layer { .f { color: green } }
        .g { color: green }
        @layer last { #g { color: red } .c { color: red; color: revert-layer } }
        .h { @layer base { color: red; padding-top: 1px } @layer last { color: green } }
      `,
    },
    html: () => 'abcdefgh'.split('').map(name => `<p id="${name}" class="${name}" data-t="${name}">x</p>`).join(''),
    expect: {
      ...Object.fromEntries('abcdefg'.split('').map(name => [name, { color: green }])),
      h: { color: green, 'padding-top': '1px' },
    },
  },

  scope: {
    files: {
      'main.css': `
        @scope (.card) to (.slot) {
          :scope { border-top: 1px solid red; color: blue }
          p { color: red }
          & > .title { color: green }
          > .title { padding-top: 2px }
          .title { em { color: blue } }
          @media (min-width: 1px) { p { margin-left: 3px } }
        }
        @scope (.light) { p { background-color: white } }
        @scope (.dark) { p { background-color: black } }
        @scope (.list, :is(.menu > .items)) to (:scope > .stop) { b { color: green } }
      `,
    },
    html: () => `
      <div class="card" data-t="card"><p data-t="in">p</p><h2 class="title" data-t="title">t<em data-t="em">e</em></h2>
        <div class="slot" data-t="slot"><p data-t="out">p</p></div></div>
      <div class="light"><div class="dark"><p data-t="dark">p</p></div></div>
      <div class="dark"><div class="light"><p data-t="light">p</p></div></div>
      <div class="menu"><div class="items"><b data-t="item">b</b><div class="stop"><b data-t="stop">b</b></div></div></div>`,
    expect: {
      card: { 'border-top-width': '1px' },
      in: { color: red, 'margin-left': '3px' },
      title: { color: green, 'padding-top': '2px' },
      em: { color: blue },
      out: { color: blue, 'margin-left': '0px' },
      dark: { 'background-color': black },
      light: { 'background-color': white },
      item: { color: green },
      stop: { color: black },
    },
  },

  custom_properties: {
    files: {
      'main.css': `
        @property --size { syntax: "<length>"; inherits: false; initial-value: 7px }
        :root { --c: green; --C: red; --list:  1px ,  2px; --empty:; --space: ; --gap: 2px  4px;
          --json: { "a": [1, 2]; b: c }; --sum: 1px + 2px; --neg: -3px }
        .a { color: var(--c); padding: var( --gap ) }
        .b { color: var(--C) }
        .c { color: var(--missing, var(--also-missing, blue)) }
        .d { color: red; color: var(--space) green var(--empty) }
        .e { color: red; background-color: red; background-color: var(--json) }
        .f { --size: 2em; font-size: 10px; width: var(--size) }
        .f > * { width: var(--size) }
        .g { --c: blue !important; --c: red; color: var(--c) }
        .h { --loop: var(--loop2); --loop2: var(--loop); color: var(--loop, green) }
        .i { width: calc((var(--sum)) * 2); margin-left: var(--neg); text-shadow: 1px 1px var(--missing,) }
        .j { --c: initial; color: var(--c, blue) }
        .k { padding-top: env( safe-area-inset-nope , 6px ) }
        .k { --token: @import; }
      `,
    },
    html: () => 'abcdefghijk'.split('').map(name =>
      `<div class="${name}" data-t="${name}">${name === 'f' ? '<div data-t="registered"></div>' : 'x'}</div>`).join(''),
    expect: {
      a: { color: green, 'padding-left': '4px' },
      b: { color: red },
      c: { color: blue },
      d: { color: green },
      e: { 'background-color': 'rgba(0, 0, 0, 0)' },
      f: { width: '20px' },
      registered: { width: '7px' },
      g: { color: blue },
      h: { color: green },
      i: { width: '6px', 'margin-left': '-3px', 'text-shadow': `${black} 1px 1px 0px` },
      j: { color: blue },
      k: { 'padding-top': '6px' },
    },
  },

  calc: {
    files: {
      'main.css': `
        .box { width: 200px; font-size: 10px; --n: 3; --w: 10px }
        .a { width: calc( 100% - 2em ) }
        .b { width: calc((10px + 5px) * 2 - 6px / 3) }
        .c { width: calc(10px - -2px); height: calc(1px + +2px) }
        .d { width: clamp( 10px , 50% , 60px ); height: min(5px, 1em) }
        .e { width: max(10px, calc(var(--w) * var(--n))); margin-left: calc(var(--w) * -1) }
        .f { width: calc(1px * (2 + (3 * (4 - 1)))) }
        .g { width: 33px; width: calc(1px+2px) }
        .h { width: 34px; width: calc(1px/**/+ 2px) }
        .i { width: calc(1px/* a */ + /* b */2px) }
        .j { width: round(up, 11px, 5px); height: calc(10px * sin(90deg)); order: calc(7 / 2) }
        .k { width: 1e2px; height: 1E1px; margin-left: +.5px; margin-top: -0.25em }
        .l { width: calc(100%/3 - 2*1em - 2*0px) }
        .m { width: calc(infinity * 1px); height: calc(pi * 1px); width: calc(4px*2) }
      `,
    },
    html: () => `<div class="box">${'abcdefghijklm'.split('').map(name => `<div class="${name}" data-t="${name}"></div>`).join('')}</div>`,
    expect: {
      a: { width: '180px' },
      b: { width: '28px' },
      c: { width: '12px', height: '3px' },
      d: { width: '60px', height: '5px' },
      e: { width: '30px', 'margin-left': '-10px' },
      f: { width: '11px' },
      g: { width: '33px' },
      i: { width: '3px' },
      j: { width: '15px', height: '10px' },
      k: { width: '100px', height: '10px', 'margin-left': '0.5px', 'margin-top': '-2.5px' },
      m: { width: '8px' },
    },
  },

  conditionals: {
    files: {
      'main.css': `
        @media ( min-width : 700px ) { .a { color: green } }
        @media (400px <= width < 700px) { .a { color: blue } }
        @media not all and (min-width: 700px) { .b { color: blue } }
        @media screen and (min-width: 700px), print { .b { color: green } }
        @media (min-width: calc(600px + 100px)) { @media (min-height: 1px) { .c { color: green } } }
        @media only print { .d { color: red } }
        @media (prefers-color-scheme: dark) { .e { color: white } }
        @media (prefers-reduced-motion: reduce) and (not (min-width: 9999px)) { .f { color: green } }
        @supports (display: grid) and (not (display: nope)) { .g { color: green } }
        @supports not (display: grid) { .g { color: red } }
        @supports selector(:has(> a)) or (display: nope) { .h { color: green } }
        @supports (--x: a) and (width: calc(1px + 2px)) { .i { color: green } }
        .wrap { container: side / inline-size; width: 50% }
        .theme { container-name: theme; --mode: dark }
        @container side (width > 300px) { .j { color: green } }
        @container side ( min-width : 100px ) and (max-width: 300px) { .j { color: blue } }
        @container (inline-size > 9999px) { .j { color: red } }
        @container style(--mode: dark) { .k { color: green } }
        @container theme style( --mode : light ) { .k { color: red } }
        .j { width: 10cqw }
      `,
    },
    html: () => `${'abcdefghi'.split('').map(name => `<p class="${name}" data-t="${name}">x</p>`).join('')}
      <div class="wrap"><p class="j" data-t="j">x</p></div><div class="theme"><p class="k" data-t="k">x</p></div>`,
    views: [
      { width: 800, expect: { a: { color: green }, b: { color: green }, c: { color: green }, d: { color: black },
        g: { color: green }, h: { color: green }, i: { color: green }, j: { color: green }, k: { color: green } } },
      { width: 500, expect: { a: { color: blue }, b: { color: blue }, c: { color: black }, j: { color: blue } } },
      { width: 300, colorScheme: 'dark', expect: { a: { color: black }, e: { color: white } } },
      { width: 800, reducedMotion: 'reduce', expect: { f: { color: green } } },
      { width: 500, media: 'print', expect: { b: { color: green }, d: { color: red } } },
    ],
  },

  functions: {
    files: {
      'main.css': `
        @function --double( --x <length> , --y: 1px ) returns <length> {
          result: calc(var(--x) * 2 + var(--y));
          @media (width < 600px) { result: var(--x) }
        }
        .a { width: --double(10px); height: --double( 10px , 5px ) }
        .b { --on: yes; color: if(style(--on: yes): green; else: red) }
        .c { color: if( media(width < 600px): blue ; supports(display: grid): green ; else: red ) }
      `,
    },
    html: () => 'abc'.split('').map(name => `<div class="${name}" data-t="${name}">x</div>`).join(''),
    views: [
      { width: 800, expect: { a: { width: '21px', height: '25px' }, b: { color: green }, c: { color: green } } },
      { width: 500, expect: { a: { width: '10px' }, c: { color: blue } } },
    ],
  },

  values: {
    files: {
      'main.css': `
        .a { color: rgb( 0 128 0 / 50% ); background-color: rgb(from red r g b / 0.5); border-color: color-mix( in srgb , red 50% , blue ) }
        .b { font: italic 700 12px / 1.5 "A  B" , serif; font-feature-settings: "liga" 0 , "kern" }
        .c { display: grid; width: 90px; grid-template: [ top ] "a  b" 10px [ mid ] "c c" 20px / 1fr 2fr; aspect-ratio: 16 / 9 }
        .c > * { grid-area: 1 / 2 / -1 / span 1 }
        .d { transform: translate( 1px , -2px ) rotate( -45deg ) scale(.5); transition: color 1s ease-in , width 2s steps( 2 , end ) }
        .e { margin: 1px/**/2px; margin-left: 5px ! important; margin-left: 6px }
        .f { color: green; color: nonsense(1, 2); width: 10 px; COLOR: GREEN }
        .g { background: linear-gradient( to right , red 0 , blue calc( 100% - 1px ) ) 1px 2px / 3px 4px no-repeat , green }
        .h { width: 5px; inset: auto 0 -1px +2px; position: relative; unicode-bidi: isolate; -webkit-line-clamp: 2 }
        .i { all: unset; color: green }
        @unknown thing { .f { color: red } }
        @media (nonsense) { .f { color: red } }
      `,
    },
    html: () => 'abcdefghi'.split('').map(name =>
      `<div class="${name}" data-t="${name}">${name === 'c' ? '<b data-t="cell"></b>' : 'x'}</div>`).join(''),
    expect: {
      a: { color: 'rgba(0, 128, 0, 0.5)' },
      b: { 'line-height': '18px', 'font-family': '"A  B", serif' },
      cell: { 'grid-row-end': '-1', 'grid-column-end': 'span 1' },
      e: { 'margin-right': '2px', 'margin-left': '5px' },
      f: { color: green },
      g: { 'background-color': green, 'background-repeat': 'no-repeat, repeat' },
      h: { left: '2px', bottom: '-1px' },
      i: { color: green, display: 'inline' },
    },
  },

  animations: {
    files: {
      'main.css': `
        @keyframes move { from { left: 0; color: red } 25% , 50% { left: 40px } to { left: 100px; color: blue } }
        @keyframes "fade out" { 0% { opacity: 1; animation-timing-function: steps( 2 , end ) } 100% { opacity: 0 } }
        @keyframes grow { to { width: calc( var(--w) * 2 ) } }
        @keyframes twice { to { top: 1px } }
        @keyframes twice { to { top: 50px } }
        @layer low { @keyframes layered { to { left: 9px } } }
        @media (min-width: 1px) { @keyframes conditional { from { height: 10px } to { height: 30px } } }
        .a { position: relative; animation: 100s linear move }
        .b { -webkit-animation: "fade out" 100s 10s both reverse , move 50s cubic-bezier( .1 , .7 , 1 , .1 ) infinite alternate }
        .c { --w: 50px; width: 10px; animation: grow 100s linear forwards }
        .d { position: relative; top: 0; left: 0; animation-name: twice , layered; animation-duration: 100s; animation-timing-function: linear }
        .e::after { content: "x"; display: block; animation: conditional 100s linear }
        .f { animation: move 100s linear paused; animation-delay: -25s; animation-composition: add }
        .g { animation: missing 100s }
      `,
    },
    html: () => 'abcdefg'.split('').map(name => `<div class="${name}" data-t="${name}">x</div>`).join(''),
    times: [25_000, 0, 60_000, 200_000],
    expect: {
      a: { left: '40px' },
      c: { width: '32.5px' },
      d: { top: '12.5px', 'animation-name': 'twice, layered' },
      'e::after': { height: '15px' },
      g: { 'animation-name': 'missing' },
    },
  },

  imports: {
    files: {
      'main.css': `@charset "utf-8";
        /* a comment before the imports */
        @layer reset, theme;
        @import "./parts/theme.css" layer(theme) screen;
        @import url( parts/reset.css ) layer(reset);
        @import './wide.css' supports( display: grid ) screen and (min-width: 600px);
        @import "never.css" supports(display: nope);
        @import url("print.css") print , (max-width: 300px);
        @import "anonymous.css" layer;
        @import "never.css" layer(later) supports(display: nope);
        @layer earlier { .order { color: red } }
        @layer later { .order { color: green } }
        .own { color: green }`,
      'parts/theme.css': '@import "../shared.css"; .a { color: green } .b { background-image: url(../images/icon.svg) }',
      'parts/reset.css': '.a#a { color: red } .c { color: green }',
      'shared.css': '.a { color: red; padding-top: 1px } .own { color: red }',
      'wide.css': '.d { color: green }',
      'never.css': '.a, .b, .c, .d { color: red !important }',
      'print.css': '.e { color: blue }',
      'anonymous.css': '.c { margin-top: 2px } .own#own { color: red }',
      'images/icon.svg': icon,
    },
    html: () => ['a', 'b', 'c', 'd', 'e', 'own', 'order'].map(name => `<p id="${name}" class="${name}" data-t="${name}">x</p>`).join(''),
    views: [
      { width: 800, expect: { a: { color: green, 'padding-top': '1px' }, c: { color: green, 'margin-top': '2px' },
        d: { color: green }, e: { color: black }, own: { color: green } } },
      { width: 500, expect: { d: { color: black } } },
      { width: 250, expect: { e: { color: blue } } },
      { width: 800, media: 'print', expect: { a: { color: red }, e: { color: blue } } },
    ],
  },

  // The JS graph decides the order, and importing a stylesheet again from JS does not move it.
  // A stylesheet that two others `@import` applies in both places.
  order: {
    files: {
      'widget.js': `import './widget.css'; import './first.css'`,
      'first.js': `import './first.css'; import './widget.js'`,
      'widget.css': '@import "shared.css"; .a { color: red } .b { color: green }',
      'first.css': '.a { color: blue } .c { color: red }',
      'main.css': '@import "shared.css"; .c { color: green }',
      'shared.css': '.a { color: green } .d { color: green } .b { color: red }',
    },
    imports: ['widget.js', 'main.css', 'first.js'],
    links: ['widget.css', 'first.css', 'main.css'],
    html: () => 'abcd'.split('').map(name => `<p class="${name}" data-t="${name}">x</p>`).join(''),
    expect: { a: { color: green }, b: { color: red }, c: { color: green }, d: { color: green } },
  },

  urls: {
    files: {
      'main.css': `
        @import "deep/er/sheet.css";
        @font-face { font-family: Near; src: url( "fonts/near.woff2" ) format("woff2"); unicode-range: U+0041-005A, U+30?? }
        @font-face { font-family: Near; src: url(fonts/unused.woff2); unicode-range: U+0061 }
        .font { font-family: Near, serif }
        .bare { background: url(images/icon.svg) no-repeat , url( './images/two.svg?v=1&w=2#part' ) }
        .set { background-image: image-set( "images/one x.svg" 1x , url(images/two.svg) 2x ) }
        .odd { background-image: url(images/one\\ x.svg), url("images/a(b)'c.svg") }
        .data { background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'/%3E"), url(data:,{};) }
        .root { background-image: url(/urls/images/icon.svg) }
        .list { list-style-image: url(images/icon.svg); cursor: url(images/icon.svg) 1 2 , pointer }
        .mask { mask: url(images/icon.svg) center / 4px 4px; border-image: url(images/two.svg) 1 / 2px stretch }
        .local { clip-path: url(#clip); filter: url( "#blur" ) }
        .text::before { content: url(images/icon.svg) " url(not.svg)" }
      `,
      'deep/er/sheet.css': `
        @namespace svg url(http://www.w3.org/2000/svg);
        .deep { --image: url(../../images/icon.svg); background-image: url("../images/deep.svg") }
        .custom { --image: url(/urls/images/two.svg); background-image: var(--image) }
        svg|rect { fill: green }`,
      'deep/images/deep.svg': icon,
      'images/icon.svg': icon,
      'images/two.svg': icon,
      'images/one x.svg': icon,
      "images/a(b)'c.svg": icon,
      'fonts/near.woff2': 'not a font',
      'fonts/unused.woff2': 'not a font',
    },
    html: () => `<p class="font" data-t="font">ABC</p>
      ${['bare', 'set', 'odd', 'data', 'root', 'list', 'mask', 'local', 'text', 'deep', 'custom'].map(name =>
        `<p class="${name}" data-t="${name}">x</p>`).join('')}
      <svg width="9" height="9"><defs><clipPath id="clip"><rect width="99" height="99"/></clipPath>
        <filter id="blur"><feOffset/></filter></defs><rect width="9" height="9" data-t="svg"/></svg>`,
    loads: ['fonts/near.woff2', 'images/icon.svg', 'images/two.svg', 'images/one%20x.svg', 'deep/images/deep.svg'],
    expect: {
      root: { 'background-image': `url("${origin}/urls/images/icon.svg")` },
      deep: { 'background-image': `url("${origin}/urls/deep/images/deep.svg")` },
      custom: { 'background-image': `url("${origin}/urls/images/two.svg")` },
      local: { 'clip-path': 'url("#clip")' },
      svg: { fill: green },
    },
  },

  modules: {
    files: {
      'main.css': '.plain { color: green } .title { font-style: italic }',
      'card.module.css': `
        .title { color: green } .title:hover , .title.on { padding-top: 1px }
        #box > .title { margin-top: 2px }
        .sm\\:x { color: blue }
        .card { color: red;
          .title { padding-left: 3px }
          &.on { padding-left: 4px }
          :global(.plain) & { padding-right: 5px }
          :global { .plain { padding-left: 6px } :local(.on) { margin-right: 7px } }
          &:not(:global(.plain), .off):has(> .title) { margin-left: 8px }
        }
        :global(.plain) .on { margin-bottom: 9px }
        :global .free .title { color: blue }
        .title:nth-child( 1 of .on ) { border-top: 1px solid }
        @layer base { .layered { color: red } }
        .layered { color: green }
        @media (min-width: 1px) { .card .deep { color: blue } }`,
      'other.module.css': '.title { color: blue } .card { margin-left: 20px } .on { color: red }',
    },
    imports: ['main.css', 'card.module.css', 'other.module.css'],
    native: `
      .plain { color: green } .title { font-style: italic }
      .card-title { color: green } .card-title:hover, .card-title.card-on { padding-top: 1px }
      #card-box > .card-title { margin-top: 2px }
      .card-sm\\:x { color: blue }
      .card-card { color: red;
        .card-title { padding-left: 3px }
        &.card-on { padding-left: 4px }
        .plain & { padding-right: 5px }
        & .plain { padding-left: 6px }
        & .card-on { margin-right: 7px }
        &:not(.plain, .card-off):has(> .card-title) { margin-left: 8px }
      }
      .plain .card-on { margin-bottom: 9px }
      .free .title { color: blue }
      .card-title:nth-child(1 of .card-on) { border-top: 1px solid }
      @layer base { .card-layered { color: red } }
      .card-layered { color: green }
      @media (min-width: 1px) { .card-card .card-deep { color: blue } }
      .other-title { color: blue } .other-card { margin-left: 20px } .other-on { color: red }`,
    html: ({ card, other }) => `
      <div class="plain" data-t="plain"><div class="${card.card}" id="${card.box}" data-t="card">
        <b class="${card.title} ${card.on}" data-t="title">x</b><i class="plain" data-t="inner">x</i>
        <u class="${card.deep}" data-t="deep">x</u></div></div>
      <div class="${other.card}" data-t="other"><b class="${other.title}" data-t="otherTitle">x</b></div>
      <div class="free"><b class="title" data-t="global">x</b><b class="${card.title}" data-t="local">x</b></div>
      <b class="${card['sm:x']}" data-t="escaped">x</b><b class="${card.layered}" data-t="layered">x</b>`,
    expect: {
      card: { color: red, 'padding-right': '5px', 'margin-left': '8px' },
      title: { color: green, 'padding-top': '1px', 'margin-top': '2px', 'padding-left': '3px', 'margin-right': '7px',
        'margin-bottom': '9px', 'border-top-width': '1px', 'font-style': 'normal' },
      inner: { 'padding-left': '6px' },
      deep: { color: blue },
      other: { 'margin-left': '20px' },
      otherTitle: { color: blue },
      global: { color: blue, 'font-style': 'italic' },
      local: { color: green },
      escaped: { color: blue },
      layered: { color: green },
    },
  },

  composition: {
    files: {
      'parts/base.module.css': '.base { color: red; padding-top: 1px } .big { composes: base; font-size: 30px }',
      'card.module.css': `
        .button { composes: big from "./parts/base.module.css"; composes: reset from global; color: green }
        .primary { composes: button later; margin-left: 2px }
        .later { margin-left: 1px; margin-right: 3px }`,
      'main.css': '.reset { border-top: 4px solid blue }',
    },
    imports: ['main.css', 'card.module.css'],
    native: `
      .reset { border-top: 4px solid blue }
      .base-base { color: red; padding-top: 1px } .base-big { font-size: 30px }
      .card-button { color: green }
      .card-primary { margin-left: 2px }
      .card-later { margin-left: 1px; margin-right: 3px }`,
    composed: {
      'card-button': 'card-button base-big base-base reset',
      'card-primary': 'card-primary card-button base-big base-base reset card-later',
    },
    html: ({ card }) => `<p class="${card.button}" data-t="button">x</p><p class="${card.primary}" data-t="primary">x</p>`,
    expect: {
      button: { color: green, 'font-size': '30px', 'padding-top': '1px', 'border-top-width': '4px' },
      primary: { color: green, 'margin-left': '1px', 'margin-right': '3px' },
    },
  },

  module_scope: {
    files: {
      'card.module.css': `
        @scope (.card) to (.slot) {
          :scope { color: blue }
          .title { color: green }
          > .title { padding-top: 1px }
          :global(.title) { color: red }
          p { margin-left: 2px }
        }
        @scope (:global(.host)) to (:global(.end)) { .title { margin-top: 3px } }`,
    },
    imports: ['card.module.css'],
    native: `
      @scope (.card-card) to (.card-slot) {
        :scope { color: blue }
        .card-title { color: green }
        > .card-title { padding-top: 1px }
        .title { color: red }
        p { margin-left: 2px }
      }
      @scope (.host) to (.end) { .card-title { margin-top: 3px } }`,
    html: ({ card }) => `
      <div class="${card.card}" data-t="card"><b class="${card.title}" data-t="title">x</b><b class="title" data-t="global">x</b>
        <p data-t="p">x</p><div class="${card.slot}"><b class="${card.title}" data-t="slotted">x</b></div></div>
      <div class="host"><b class="${card.title}" data-t="hosted">x</b><div class="end"><b class="${card.title}" data-t="ended">x</b></div></div>`,
    expect: {
      card: { color: blue },
      title: { color: green, 'padding-top': '1px' },
      global: { color: red },
      p: { 'margin-left': '2px' },
      slotted: { color: blue },
      hosted: { 'margin-top': '3px' },
      ended: { 'margin-top': '0px' },
    },
  },

  // Names that are not classes. The two modules use the same ones for different things.
  module_names: {
    files: {
      'card.module.css': `
        @keyframes spin { from { left: 0 } to { left: 100px } }
        @keyframes ease { to { top: 100px } }
        @counter-style stars { system: cyclic; symbols: "*"; suffix: " " }
        .spin { position: relative; animation: 100s linear spin }
        .ease { position: relative; top: 0; animation: ease 100s ease; animation-timing-function: linear }
        .list { position: relative; top: 0; animation-name: spin , ease , none; animation-duration: 100s }
        .quoted { position: relative; -webkit-animation: "spin" 100s linear }
        .fallback { position: relative; animation: var(--missing, spin) 100s linear }
        .stars { counter-reset: n 2; list-style: inside stars }
        .stars::before { content: counter( n , stars ) counters(n, ".", upper-roman) }
        .side { container: side / inline-size; width: 200px }
        @container side (width > 100px) { .item { color: green } }`,
      'other.module.css': `
        @keyframes spin { from { left: 0 } to { left: 1000px } }
        .spin { position: relative; animation: spin 100s linear }
        .side { container: side / inline-size; width: 50px }
        @container side (width > 10px) { .item { color: blue } }`,
    },
    imports: ['card.module.css', 'other.module.css'],
    native: `
      @keyframes card-spin { from { left: 0 } to { left: 100px } }
      @keyframes card-ease { to { top: 100px } }
      @counter-style card-stars { system: cyclic; symbols: "*"; suffix: " " }
      .card-spin { position: relative; animation: 100s linear card-spin }
      .card-ease { position: relative; top: 0; animation: card-ease 100s ease; animation-timing-function: linear }
      .card-list { position: relative; top: 0; animation-name: card-spin, card-ease, none; animation-duration: 100s }
      .card-quoted { position: relative; -webkit-animation: "card-spin" 100s linear }
      .card-fallback { position: relative; animation: var(--missing, card-spin) 100s linear }
      .card-stars { counter-reset: n 2; list-style: inside card-stars }
      .card-stars::before { content: counter(n, card-stars) counters(n, ".", upper-roman) }
      .card-side { container: card-side / inline-size; width: 200px }
      @container card-side (width > 100px) { .card-item { color: green } }
      @keyframes other-spin { from { left: 0 } to { left: 1000px } }
      .other-spin { position: relative; animation: other-spin 100s linear }
      .other-side { container: other-side / inline-size; width: 50px }
      @container other-side (width > 10px) { .other-item { color: blue } }`,
    html: ({ card, other }) => `
      ${['spin', 'ease', 'list', 'quoted', 'fallback', 'stars'].map(name => `<div class="${card[name]}" data-t="${name}">x</div>`).join('')}
      <div class="${other.spin}" data-t="otherSpin">x</div>
      <div class="${card.side}" data-t="side"><b class="${card.item}" data-t="item">x</b><b class="${other.item}" data-t="stray">x</b></div>
      <div class="${other.side}"><b class="${other.item}" data-t="otherItem">x</b></div>`,
    times: [50_000, 0],
    expect: {
      spin: { left: '50px', 'animation-name': 'card-spin' },
      ease: { top: '50px' },
      quoted: { left: '50px' },
      fallback: { left: '50px' },
      stars: { 'list-style-type': 'card-stars' },
      otherSpin: { left: '500px' },
      side: { 'container-name': 'card-side' },
      item: { color: green },
      stray: { color: black },
      otherItem: { color: blue },
    },
  },

  module_urls: {
    files: {
      'parts/card.module.css': `
        @import "./plain.css";
        @font-face { font-family: Card; src: url(../fonts/card.woff2) }
        .card { font-family: Card; background-image: url(../images/icon.svg);
          .icon { background-image: url("images/near.svg") }
          @media (min-width: 1px) { mask-image: url(images/near.svg) } }`,
      'parts/plain.css': '.plain { background-image: url(images/near.svg) }',
      'parts/images/near.svg': icon,
      'images/icon.svg': icon,
      'fonts/card.woff2': 'not a font',
    },
    imports: ['parts/card.module.css'],
    native: `
      @font-face { font-family: Card; src: url(fonts/card.woff2) }
      .plain { background-image: url(parts/images/near.svg) }
      .card-card { font-family: Card; background-image: url(images/icon.svg); mask-image: url(parts/images/near.svg) }
      .card-card .card-icon { background-image: url(parts/images/near.svg) }`,
    html: ({ card }) => `<div class="${card.card}" data-t="card">x<p class="${card.icon}" data-t="icon">x</p></div><p class="plain" data-t="plain">x</p>`,
    loads: ['fonts/card.woff2', 'images/icon.svg', 'parts/images/near.svg'],
    expect: {
      card: { 'background-image': `url("${origin}/module_urls/images/icon.svg")` },
      icon: { 'background-image': `url("${origin}/module_urls/parts/images/near.svg")` },
      plain: { 'background-image': `url("${origin}/module_urls/parts/images/near.svg")` },
    },
  },
}

function put(path, content) {
  const file = join(base, path)
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, content)
}

const moduleName = path => path.match(/([^/]+)\.module\.css$/)?.[1]

/** Compiles a JS entry for the case, and evaluates it for the class names of each CSS Module. */
function build(name, { files, imports }) {
  for (const [path, content] of Object.entries(files)) put(`app/${name}/${path}`, content)
  const modules = imports.map(moduleName).filter(Boolean)
  put(`app/${name}/entry.js`, `${imports.map(path => {
    const local = moduleName(path)
    return local ? `import ${local} from './${path}'` : `import './${path}'`
  }).join('\n')}\nexport const sheets = { ${modules.join(', ')} }`)
  const result = compile(join(base, 'config.json'), `/${name}/entry.js`)
  if (result.error) throw result.error
  assert.equal(result.status, 0, result.stderr)
  return { css: read('css'), sheets: runInNewContext(`${read('js')};FlyrailBundle.sheets`), modules }
}

/** Class names as the hand-written reference has them. */
const nativeSheets = (composed = {}) => new Proxy({}, {
  get: (_, sheet) => new Proxy({}, {
    get: (_, name) => composed[`${sheet}-${name}`] ?? `${sheet}-${name}`,
  }),
})

/** Runs in the page. Holds every animation at `time`, then reads every style of every element. */
function snapshot({ time, properties }) {
  const animations = document.getAnimations()
  for (const animation of animations) {
    animation.pause()
    animation.currentTime = time
  }
  const styles = {}
  const nodes = [document.documentElement, ...document.querySelectorAll('body, body *')]
  nodes.forEach((node, index) => {
    for (const pseudo of ['', '::before', '::after', '::marker']) {
      const style = getComputedStyle(node, pseudo || null)
      const values = styles[(node.dataset.t ?? `${node.localName}[${index}]`) + pseudo] = {}
      for (const property of style) values[property] = style.getPropertyValue(property)
      // The compiler can collapse whitespace in these and make their URLs absolute. What a URL
      // resolves to is compared where the property is used.
      for (const property of properties) {
        values[property] = style.getPropertyValue(property).replace(/\s+/g, ' ').trim().replace(/url\([^)]*\)/g, 'url()')
      }
    }
  })
  animations.forEach((animation, index) => {
    const { effect } = animation
    styles[`animation[${index}]`] = {
      name: animation.animationName,
      target: (effect.target.dataset.t ?? effect.target.localName) + (effect.pseudoElement ?? ''),
      timing: JSON.stringify(effect.getTiming()),
      keyframes: JSON.stringify(effect.getKeyframes()),
    }
  })
  return styles
}

/** Loads the page, and returns its styles in each view at each time, and the files it requested. */
async function observe(browser, responses, path, { views, times, loads, properties }) {
  const context = await browser.newContext()
  try {
    const requests = new Set()
    const failures = []
    await context.route('**/*', route => {
      const url = new URL(route.request().url())
      const pathname = decodeURIComponent(url.pathname)
      if (url.origin !== origin) {
        failures.push(`remote request: ${url}`)
        return route.abort()
      }
      if (pathname === '/favicon.ico') return route.fulfill({ status: 404 })
      const body = responses[pathname]
      if (body === undefined) {
        failures.push(`missing file: ${url}`)
        return route.fulfill({ status: 404 })
      }
      if (!['.css', '.html'].includes(extname(pathname))) requests.add(url.pathname + url.search)
      return route.fulfill({ body, contentType: types[extname(pathname)] ?? 'application/octet-stream' })
    })
    const page = await context.newPage()
    const snapshots = []
    for (const [index, { width = 800, height = 600, media = null, colorScheme = 'light', reducedMotion = 'no-preference' }] of views.entries()) {
      await page.setViewportSize({ width, height })
      await page.emulateMedia({ media, colorScheme, reducedMotion })
      if (index === 0) await page.goto(origin + path, { waitUntil: loads ? 'networkidle' : 'load' })
      for (const time of times) snapshots.push(await page.evaluate(snapshot, { time, properties }))
    }
    await context.unrouteAll({ behavior: 'wait' })
    if (failures.length) assert.fail(`${path}\n  ${failures.join('\n  ')}`)
    return { snapshots, requests: [...requests].sort() }
  } finally { await context.close() }
}

function differences(native, compiled) {
  const found = []
  for (const element of new Set([...Object.keys(native), ...Object.keys(compiled)])) {
    const [expected = {}, actual = {}] = [native[element], compiled[element]]
    for (const property of new Set([...Object.keys(expected), ...Object.keys(actual)])) {
      if (expected[property] !== actual[property]) {
        found.push(`${element} ${property}: expected ${expected[property]}, got ${actual[property]}`)
      }
    }
  }
  return found
}

async function check(browser, name, test) {
  const { files, native, html, composed, expect, loads, times = [0] } = test
  const imports = test.imports ?? ['main.css']
  const views = test.views ?? [{ expect }]
  const { css, sheets, modules } = build(name, { files, imports })

  const links = native ? ['native.css'] : test.links ?? imports
  const document = (hrefs, body) => `<!doctype html><html><head><meta charset="utf-8">
    ${hrefs.map(href => `<link rel="stylesheet" href="${href}">`).join('')}</head><body>${body}</body></html>`
  const responses = {
    ...Object.fromEntries(Object.entries({ ...files, 'native.css': native }).map(([path, content]) => [`/${name}/${path}`, content])),
    '/pages/native.html': document(links.map(path => `/${name}/${path}`), html(nativeSheets(composed))),
    // Not in the directory of any source, so that a URL left relative cannot resolve.
    '/assets/build/compiled.css': css,
    '/pages/compiled.html': document(['/assets/build/compiled.css'], html(sheets)),
  }
  const properties = [...new Set(Object.values(files).join('\n').match(/--[a-z][\w-]*/gi))]
  const options = { views, times, loads, properties }
  const expected = await observe(browser, responses, '/pages/native.html', options)
  const actual = await observe(browser, responses, '/pages/compiled.html', options)

  // `spin_<suffix>` to `card-spin`, as the reference has it.
  let text = JSON.stringify(actual.snapshots)
  for (const module of modules) {
    const suffix = sheets[module].x.slice(1)
    text = text.replace(new RegExp(`([\\w-]+)${suffix}`, 'g'), `${module}-$1`)
  }
  const snapshots = JSON.parse(text)

  for (const path of loads ?? []) {
    assert.ok(expected.requests.some(url => url.split('?')[0] === `/${name}/${path}`), `the reference did not load ${path}`)
  }
  expected.snapshots.forEach((reference, index) => {
    const view = views[Math.floor(index / times.length)]
    const time = times[index % times.length]
    const { expect: wanted = {}, ...conditions } = view
    const label = `${JSON.stringify(conditions)} at ${time}ms`
    if (time === times[0]) {
      for (const [element, styles] of Object.entries(wanted)) {
        for (const [property, value] of Object.entries(styles)) {
          const found = reference[element]?.[property]
          assert.equal(found, value, `the reference is wrong, ${label}: ${element} ${property}: expected ${value}, got ${found}`)
        }
      }
    }
    const found = differences(reference, snapshots[index])
    if (found.length) {
      const more = found.length > 20 ? `\n  and ${found.length - 20} more` : ''
      assert.fail(`${label}\n  ${found.slice(0, 20).join('\n  ')}${more}\n${css}`)
    }
  })
  // Without `loads`, the page does not wait for its files.
  if (loads) assert.deepEqual(actual.requests, expected.requests)
}

try {
  const names = process.argv.slice(2)
  for (const name of names) assert.ok(Object.hasOwn(cases, name), `unknown case ${name}`)
  const selected = names.length ? names : Object.keys(cases)
  put('config.json', JSON.stringify({ root: 'app' }))
  const browser = await chromium.launch()
  let failed = 0
  try {
    for (const name of selected) {
      try {
        await check(browser, name, cases[name])
      } catch (error) {
        failed++
        console.error(`${name}: ${error.message}\n`)
      }
    }
  } finally { await browser.close() }
  if (failed) {
    console.error(`${failed} of ${selected.length} CSS cases failed`)
    process.exitCode = 1
  } else {
    console.log(`${selected.length} CSS cases have the same computed styles as their source`)
  }
} finally {
  rmSync(base, { recursive: true, force: true })
}
