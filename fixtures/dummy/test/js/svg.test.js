import { expect, test } from "bun:test";
import AtIcon from "/lib/bun_fixtures/svg.jsx";

test("an svg imported from jsx is a component", () => {
  expect(AtIcon().type).toBe("svg");
});
