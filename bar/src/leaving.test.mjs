import assert from "node:assert/strict";
import test from "node:test";

import { whenPointerLeaves } from "./leaving.js";

const boxes = () => [{ left: 0, right: 20, top: 0, bottom: 20 }];

test("closing needs consecutive misses after the first entry", async t => {
    let tick;
    t.mock.method(globalThis, "setInterval", fn => { tick = fn; });
    const outside = [60, 60];
    const inside = [10, 10];
    const points = [outside, outside, inside, outside, inside, outside, outside];
    let leaves = 0;
    const stop = whenPointerLeaves(boxes, () => leaves++, {
        locate: async () => points.shift(), requireEntry: true, misses: 2
    });
    while (points.length > 1) {
        await tick();
        assert.equal(leaves, 0);
    }
    await tick();
    assert.equal(leaves, 1);
    stop();
});

test("one pointer request at a time and no late dismissal after stopping", async t => {
    let tick;
    t.mock.method(globalThis, "setInterval", fn => { tick = fn; });
    let finish;
    let calls = 0;
    const stop = whenPointerLeaves(boxes, () => assert.fail("stale dismissal"), {
        locate: () => {
            calls++;
            return new Promise(resolve => { finish = resolve; });
        }
    });
    const pending = tick();
    tick();
    assert.equal(calls, 1);
    stop();
    finish([60, 60]);
    await pending;
});
