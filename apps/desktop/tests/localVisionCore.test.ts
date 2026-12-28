import test from "node:test";
import assert from "node:assert/strict";
import { localVisionMarker } from "../src/localVisionCore.ts";

test("local vision marker preserves the image pixel center after preview scaling", () => {
  assert.deepEqual(localVisionMarker(0, 0, 100, 50), { left: "0.5%", top: "1%" });
  assert.deepEqual(localVisionMarker(99, 49, 100, 50), { left: "99.5%", top: "99%" });
});

test("local vision marker rejects malformed and off-image predictions", () => {
  for (const [x, y, w, h] of [[-1, 0, 100, 50], [100, 0, 100, 50], [0, 50, 100, 50], [NaN, 0, 100, 50], [0.2, 0, 100, 50], [0, 0, 0, 50]]) {
    assert.equal(localVisionMarker(x, y, w, h), null);
  }
});
