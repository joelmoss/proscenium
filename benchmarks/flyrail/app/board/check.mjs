import assert from "node:assert/strict";

const style = (locator, property) =>
  locator.evaluate((node, name) => getComputedStyle(node)[name], property);

export default async function check(page) {
  const column = (name) => page.getByRole("region", { name, exact: true });
  const cards = page.getByRole("listitem");
  const card = page.getByRole("button", { name: "Design the billing export" });
  const details = page.getByRole("complementary", { name: "Task details" });

  assert.equal(await cards.count(), 48);
  for (const name of ["Backlog", "In progress", "Review", "Done"]) {
    assert.equal(await column(name).getByRole("listitem").count(), 12);
  }

  // Shared mixin, computed variant and layer order.
  const search = page.getByLabel("Search tasks");
  for (const control of [search, card]) {
    assert.equal(await style(control, "borderRadius"), "7px");
    assert.equal(await style(control, "padding"), "8px");
  }
  const badge = cards.getByText("high", { exact: true }).first();
  assert.equal(await style(badge, "backgroundColor"), "rgb(254, 226, 226)");

  // A global class overrides the card's own padding.
  await page.getByLabel("Compact").check();
  assert.equal(await style(card, "padding"), "4px");

  await search.fill("billing");
  assert.equal(await cards.count(), 4);
  assert.equal(await page.getByRole("status").textContent(), "4 of 48 tasks");

  // The details panel is loaded on the first click.
  assert.equal(await details.count(), 0);
  await card.click();
  await details.waitFor();
  assert.equal(await details.getByRole("heading").textContent(), "Design the billing export");
  assert.equal(await style(details, "borderTopColor"), "rgb(124, 58, 237)");
  assert.equal(await style(details.getByRole("button"), "borderRadius"), "7px");

  // Moving the card from the panel updates the columns.
  const done = column("Done").getByRole("listitem");
  assert.equal(await done.count(), 1);
  await details.getByLabel("Status").selectOption("done");
  assert.equal(await done.count(), 2);
  assert.equal(await column("Done").getByRole("button", { name: /^Design the billing/ }).count(), 1);

  await details.getByRole("button", { name: "Close" }).click();
  assert.equal(await details.count(), 0);
  assert.equal(await page.evaluate(() => performance.getEntriesByName("ready").length), 1);
}
