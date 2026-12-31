import * as esbuild from 'esbuild'
import { minify as oxc } from 'oxc-minify'
import { minify as swc } from '@swc/core'
import { minify as terser } from 'terser'
import { transform as lightning } from 'lightningcss'

// Input is one already bundled, already tree-shaken ESM chunk or stylesheet. Each engine sees a
// single file, so import specifiers, export names, property names and CSS class names survive.
const PROFILES = {
  compact: { names: false, syntax: false },
  names: { names: true, syntax: false },
  syntax: { names: false, syntax: true },
  full: { names: true, syntax: true }
}

// Permits modern output from Terser and SWC, which otherwise print and compress for ES5.
const ECMA = 2020

const variants = (engine, build) =>
  Object.entries(PROFILES).map(([profile, flags]) => ({ engine, profile, run: build(flags) }))

// `neutral` avoids the browser platform's NODE_ENV define. The async API reuses one unref'd service.
const esbuildRun = options => async (source, filename) => {
  const { code } = await esbuild.transform(source, {
    target: 'esnext',
    platform: 'neutral',
    charset: 'utf8',
    legalComments: 'none',
    sourcemap: false,
    logLevel: 'silent',
    minifyWhitespace: true,
    ...options,
    sourcefile: filename
  })
  return code
}

// Unused top-level declarations are removed by the other compressors, but esbuild has a separate
// switch for them. Imports still run for their side effects.
const esbuildJavascript = ({ names, syntax }) =>
  esbuildRun({
    loader: 'js',
    format: 'esm',
    minifyIdentifiers: names,
    minifySyntax: syntax,
    treeShaking: syntax
  })

const oxcJavascript = ({ names, syntax }) => {
  const options = {
    module: true,
    compress: syntax && { target: 'esnext' },
    mangle: names && { toplevel: true },
    codegen: { removeWhitespace: true, comments: false, legalComments: 'none' },
    sourcemap: false
  }

  return async (source, filename) => {
    // Oxc resolves with diagnostics, and possibly empty code, instead of rejecting.
    const { code, errors } = await oxc(filename, source, options)
    if (errors.length) {
      throw new Error(`${filename}: ${errors.map(e => e.codeframe ?? e.message).join('\n')}`)
    }
    return code
  }
}

const swcJavascript = ({ names, syntax }) => {
  const options = {
    module: true,
    ecma: ECMA,
    compress: syntax && { ecma: ECMA, module: true, toplevel: true },
    mangle: names && { toplevel: true },
    format: { ecma: ECMA, comments: false },
    sourceMap: false
  }

  // SWC's minify API has no filename option.
  return async (source, filename) => {
    try {
      return (await swc(source, options)).code
    } catch (cause) {
      throw new Error(`${filename}: ${cause.message}`, { cause })
    }
  }
}

const terserRun = (compress, mangle) => async (source, filename) => {
  const { code } = await terser(
    { [filename]: source },
    {
      module: true,
      ecma: ECMA,
      compress,
      mangle,
      format: { comments: false },
      sourceMap: false
    }
  )
  return code
}

const terserJavascript = ({ names, syntax }) => terserRun(syntax && {}, names && { toplevel: true })

export const javascript = [
  ...variants('esbuild', esbuildJavascript),
  ...variants('oxc', oxcJavascript),
  ...variants('swc', swcJavascript),
  ...variants('terser', terserJavascript)
]

// Compare with 'control', not 'compact': the compressor drops redundant braces even with
// every pass off. Nothing here mangles names.
// The passes cooperate, so their savings do not add up to `syntax`: `if (false)` for example needs
// both `evaluate` and `conditionals`, and no profile here inlines functions or variables.
const ISOLATED = {
  control: {},
  fold: { evaluate: true },
  dead: { dead_code: true, side_effects: true, unused: true },
  simplify: {
    arrows: true,
    booleans: true,
    comparisons: true,
    computed_props: true,
    conditionals: true,
    directives: true,
    if_return: true,
    join_vars: true,
    loops: true,
    negate_iife: true,
    properties: true,
    sequences: true,
    switches: true,
    typeofs: true
  }
}

export const isolated = Object.entries(ISOLATED).map(([profile, passes]) => ({
  engine: 'terser',
  profile,
  run: terserRun({ defaults: false, ...passes }, false)
}))

// Lightning CSS has no option to drop the leading `/*!` comments it preserves.
const LICENCES = /^(?:\/\*![^]*?\*\/\s*)+/

const lightningCss = (source, filename) =>
  lightning({
    filename,
    code: Buffer.from(source),
    minify: true,
    cssModules: false,
    sourceMap: false
  })
    .code.toString()
    .replace(LICENCES, '')

// The `css` loader, unlike `local-css`, never renames classes. Malformed CSS is only a warning to
// esbuild by default.
const esbuildCss = syntax =>
  esbuildRun({
    loader: 'css',
    minifySyntax: syntax,
    logOverride: { 'css-syntax-error': 'error' }
  })

export const css = [
  { engine: 'esbuild', profile: 'compact', run: esbuildCss(false) },
  { engine: 'esbuild', profile: 'full', run: esbuildCss(true) },
  { engine: 'lightningcss', profile: 'full', run: lightningCss }
]
