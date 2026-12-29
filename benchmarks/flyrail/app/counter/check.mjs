import assert from "node:assert/strict";

export default async function check(page) {
  const count = page.getByLabel("Count", { exact: true });
  const increase = page.getByRole("button", { name: "Increase" });
  const reset = page.getByRole("button", { name: "Reset" });

  assert.equal(await count.textContent(), "0");
  assert.equal(await reset.isDisabled(), true);
  assert.equal(await count.evaluate((node) => getComputedStyle(node).color), "rgb(29, 78, 216)");
  assert.equal(
    await increase.evaluate((node) => getComputedStyle(node).backgroundColor),
    "rgb(248, 250, 252)",
  );

  await increase.click();
  await increase.click();
  assert.equal(await count.textContent(), "2");

  await page.getByLabel("Step").selectOption("5");
  await page.getByRole("button", { name: "Decrease" }).click();
  assert.equal(await count.textContent(), "-3");

  await reset.click();
  assert.equal(await count.textContent(), "0");
  assert.equal(await page.evaluate(() => performance.getEntriesByName("ready").length), 1);
}
