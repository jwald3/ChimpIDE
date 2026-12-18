import { test } from "node:test";
import assert from "node:assert/strict";
import { formatPrice } from "../src/priceFormatter.ts";

test("formats cents as dollars", () => {
  assert.equal(formatPrice(1234), "$12.34");
});

test("rejects non-finite input", () => {
  assert.throws(() => formatPrice(Number.NaN), RangeError);
});
