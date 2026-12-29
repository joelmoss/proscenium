// Benchmark only. Ten copies of the Three.js r108 sources, as in the benchmark of esbuild's FAQ,
// imported whole and then by name. FLYRAIL_THREE is the src directory of an r108 checkout.
import assert from 'node:assert/strict'
import { readFile, realpath } from 'node:fs/promises'
import { join } from 'node:path'
import { createContext, runInContext } from 'node:vm'
import * as esbuild from 'esbuild'

const timeout = 30_000
const revision = '108'
const library = 'Three.js'
const copies = Array.from({ length: 10 }, (_, i) => `copy${i + 1}`)
const selected = ['Matrix4', 'Object3D', 'REVISION', 'Vector3']
const renamed = 'THREE.Vector3: .getPositionFromMatrix() has been renamed to .setFromMatrixPosition().'

const fullEntry = copies.map(copy => `import * as ${copy} from './${copy}/${library}';
export { ${copy} };
`).join('')

// Only named imports, and ordinary objects around them, so that no module namespace is needed.
const selectiveEntry = `${copies.map(copy =>
  `import { ${selected.map(name => `${name} as ${copy}${name}`).join(', ')} } from './${copy}/${library}';\n`).join('')}
${copies.map(copy => `export const ${copy} = { ${selected.map(name => `${name}: ${copy}${name}`).join(', ')} };\n`).join('')}`

// polyfills.js restores Math.sign when it is missing, and Three.Legacy.js adds renamed methods to
// prototypes. A bundle that drops either effect fails the probe.
const setup = `
  delete Math.sign
  globalThis.messages = []
  globalThis.console = Object.fromEntries(['log', 'warn', 'error'].map(level =>
    [level, (...values) => { messages.push([level, ...values]) }]))
  globalThis.initial = Object.keys(globalThis)`

// Runs inside the bundle's realm. Changing DefaultUp comes last, since it alters the first copy.
const probe = `(() => {
  'use strict'
  const list = ${JSON.stringify(copies)}.map(copy => FlyrailBundle[copy])
  const added = Object.keys(globalThis).filter(key => key !== 'initial' && key !== 'FlyrailBundle' && !initial.includes(key))
  const loaded = messages.splice(0)
  const each = list.map(({ REVISION, Vector3, Matrix4, Object3D }) => {
    const move = new Matrix4().makeTranslation(4, 5, 6)
    const parent = new Object3D(), child = new Object3D()
    parent.position.set(1, 0, 0)
    child.position.set(0, 2, 0)
    parent.add(child)
    parent.updateMatrixWorld(true)
    return {
      revision: REVISION,
      moved: new Vector3(1, 2, 3).applyMatrix4(move).toArray(),
      restored: new Vector3(5, 7, 9).applyMatrix4(new Matrix4().getInverse(move)).toArray(),
      determinant: new Matrix4().makeScale(2, 3, 4).determinant(),
      world: child.getWorldPosition(new Vector3()).toArray(),
      legacy: new Vector3().getPositionFromMatrix(move).toArray(),
      firstId: parent.id,
      nextId: child.id - parent.id,
      linked: child.parent === parent && child.position instanceof Vector3 && child.matrix instanceof Matrix4,
      owners: list.map(other => new Vector3() instanceof other.Vector3),
    }
  })
  const distinct = ['Vector3', 'Matrix4', 'Object3D'].map(name => new Set(list.map(copy => copy[name])).size)
  list[0].Object3D.DefaultUp.set(0, 0, 1)
  const up = list.map(({ Object3D }) => new Object3D().up.toArray())
  return JSON.stringify({
    exports: Object.keys(FlyrailBundle).sort(), names: list.map(copy => Object.keys(copy).sort()),
    added, loaded, messages, sign: [Math.sign(-3), Math.sign(0), Math.sign(7)], each, distinct, up,
  })
})()`

const fullProbe = `(() => {
  'use strict'
  return JSON.stringify(${JSON.stringify(copies)}.map(copy => {
    const THREE = FlyrailBundle[copy]
    const mesh = new THREE.Mesh(new THREE.BoxBufferGeometry(1, 1, 1), new THREE.MeshBasicMaterial({ color: 'red' }))
    const ray = new THREE.Raycaster(new THREE.Vector3(0.1, 0.2, 5), new THREE.Vector3(0, 0, -1))
    const hits = ray.intersectObject(mesh)
    return {
      vertices: mesh.geometry.attributes.position.count,
      color: mesh.material.color.getHexString(),
      hits: hits.map(hit => [Number(hit.distance.toFixed(6)), hit.object === mesh]),
      clamped: THREE.Math.clamp(9, 0, 5),
      side: THREE.DoubleSide,
      shader: THREE.ShaderChunk.common.includes('#define PI 3.14159265359'),
      alias: THREE.CubeGeometry === THREE.BoxGeometry,
    }
  }))
})()`

// A new realm for each load, because the bundle and the probe both change the one they run in.
function execute(code, full) {
  const context = createContext({})
  runInContext(setup, context)
  runInContext(code, context, { filename: 'bundle.js', timeout })
  const read = source => JSON.parse(runInContext(source, context, { timeout }))
  return { common: read(probe), full: full ? read(fullProbe) : undefined }
}

function checker(full) {
  return code => {
    const seen = execute(code, full)
    const { names, each, ...common } = seen.common
    const [{ firstId }] = each

    assert.deepEqual(common, {
      exports: copies.toSorted(),
      added: [],
      loaded: [],
      messages: copies.map(() => ['warn', renamed]),
      sign: [-1, 0, 1],
      distinct: [copies.length, copies.length, copies.length],
      up: copies.map((_, i) => (i ? [0, 1, 0] : [0, 0, 1])),
    })
    // Every copy counts its own objects, so all of them give the same first id.
    assert.ok(Number.isInteger(firstId), 'Object3D ids must be integers')
    assert.deepEqual(each, copies.map((_, i) => ({
      revision,
      moved: [5, 7, 9],
      restored: [1, 2, 3],
      determinant: 24,
      world: [1, 2, 0],
      legacy: [4, 5, 6],
      firstId,
      nextId: 1,
      linked: true,
      owners: copies.map((_, other) => other === i),
    })))

    if (full) {
      assert.equal(names[0].length, 435, 'Three.js exports')
      for (const name of selected) assert.ok(names[0].includes(name), `Missing export ${name}`)
      assert.deepEqual(seen.full, copies.map(() => ({
        vertices: 24, color: 'ff0000', hits: [[4.5, true]], clamped: 5, side: 2, shader: true, alias: true,
      })))
    }
    assert.deepEqual(names, copies.map(() => (full ? names[0] : selected)), 'Names in each copy')

    assert.deepEqual(execute(code, full), seen, 'A second load gave another result')
  }
}

// esbuild's own graph decides what is reachable, so nothing else in the directory is read.
async function sources() {
  assert.ok(process.env.FLYRAIL_THREE, 'Set FLYRAIL_THREE to the src directory of Three.js r108')
  const directory = await realpath(process.env.FLYRAIL_THREE)
  const { metafile } = await esbuild.build({
    absWorkingDir: directory, entryPoints: [`./${library}`], bundle: true, format: 'esm', write: false,
    metafile: true, logLevel: 'silent', target: 'esnext',
  })
  for (const [path, { imports }] of Object.entries(metafile.inputs)) {
    assert.ok(path.endsWith('.js') && !path.startsWith('../'), `Unexpected input ${path}`)
    for (const { path: target, original, kind, external } of imports) {
      // esbuild lists its own helpers as an external import.
      if (target === '<runtime>') continue
      assert.ok(kind === 'import-statement' && !external && /^\.\.?\/.*\.js$/.test(original), `Unexpected import in ${path}`)
    }
  }
  const paths = Object.keys(metafile.inputs).sort()
  return Promise.all(paths.map(async path => ({ path, source: await readFile(join(directory, path), 'utf8') })))
}

export async function workloads() {
  const files = await sources()
  // Both graphs share these entries, and the copies share each source string.
  const shared = copies.flatMap(copy => files.map(({ path, source }) => ({ path: `${copy}/${path}`, source })))
  assert.equal(shared.length + 1, 3691, 'Files in the Three.js r108 graph')
  return [
    { name: 'three.js r108 x10, full', files: [{ path: 'entry.js', source: fullEntry }, ...shared], check: checker(true) },
    { name: 'three.js r108 x10, selective', files: [{ path: 'entry.js', source: selectiveEntry }, ...shared], check: checker(false) },
  ]
}
