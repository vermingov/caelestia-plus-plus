import assert from "node:assert/strict";
import test from "node:test";
import { nextTick, ref } from "vue";

import { useNow } from "./notifs/ago.js";

test("the shared notification clock only runs while timestamps are visible", async t => {
    let time = 0;
    let tick;
    t.mock.method(Date, "now", () => time);
    t.mock.method(globalThis, "setInterval", fn => (tick = fn));
    t.mock.method(globalThis, "clearInterval", () => { tick = undefined; });

    const count = ref(0);
    const now = useNow(() => count.value > 0);
    assert.equal(tick, undefined);

    time = 60000;
    count.value = 1;
    await nextTick();
    assert.equal(now.value, time);
    const active = tick;
    count.value = 2;
    await nextTick();
    assert.equal(tick, active);
    time += 20000;
    tick();
    assert.equal(now.value, time);

    count.value = 0;
    await nextTick();
    assert.equal(tick, undefined);
});
