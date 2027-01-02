import { expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

// Static imports, because that is how app and test code is written - and because Bun only
// dispatches its plugin load hook for static imports (see lib/proscenium/runtime/bun.js).
//
// This one module covers six resolution shapes at once: a full path, an extensionless specifier,
// a package with no filename, a transitive dependency, an app path reached from inside a package,
// and out-of-root pnpm link:/file: dependencies.
import "/lib/importing/package.js";
import * as pkg from "pkg";
import { railsEnv, nodeEnv } from "/lib/bun_fixtures/env.js";

test("root-absolute, extensionless, package and out-of-root specifiers all resolve", () => {
  expect(true).toBe(true);
});

// ESM packages only. Unbundled mode serves each module on its own, and a CommonJS package (React
// 18's index.js, for one) cannot be loaded that way - the same limitation
// `config.proscenium.bundle = false` already has in the browser.
test("bare npm packages resolve through proscenium", () => {
  expect(pkg).toBeDefined();
});

// As an editor or coding agent sets one, in BUN_OPTIONS. It loads after the plugin is registered,
// so the plugin is asked for a file Rails has no URL for. A process of its own, as a preload is
// only read at startup.
test.each([
  ["elsewhere", (dir) => join(dir, "preload.cjs")],
  ["in a directory above the app", () => resolve(`../preload-${process.pid}.cjs`)],
])("a preload from outside the app is left to Bun: %s", async (_, pathIn) => {
  const dir = mkdtempSync(join(tmpdir(), "proscenium-preload-"));
  const preload = pathIn(dir);
  try {
    const marker = join(dir, "ran");
    writeFileSync(preload, `require("node:fs").writeFileSync(${JSON.stringify(marker)}, "");`);

    const run = Bun.spawn([process.execPath, "test", "test/js/i18n.test.js"], {
      env: { ...process.env, BUN_OPTIONS: `--preload=${preload}` },
      stdout: "ignore",
      stderr: Bun.file(join(dir, "output")),
    });
    const status = await run.exited;

    expect(await Bun.file(join(dir, "output")).text()).toContain("0 fail");
    expect(status).toBe(0);
    expect(await Bun.file(marker).exists()).toBe(true);
  } finally {
    rmSync(preload, { force: true });
    rmSync(dir, { recursive: true, force: true });
  }
}, 30_000);

test("proscenium.env and process.env are substituted at build time", () => {
  expect(railsEnv).toBe("test");
  expect(nodeEnv).toBe("test");
});
