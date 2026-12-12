import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

test("the bar popouts render each panel from its own controls", async t => {
    const vite = await createServer({
        root: fileURLToPath(new URL("..", import.meta.url)),
        server: { middlewareMode: true, hmr: false, watch: null },
        optimizeDeps: { noDiscovery: true }
    });
    t.after(() => vite.close());
    const { default: Popout } = await vite.ssrLoadModule("/src/components/Popout.vue");
    globalThis.window = { innerWidth: 1920 };
    t.after(() => { delete globalThis.window; });
    const features = ["maxPerf", "antiHeat", "lidStay", "caffeine", "future"].map(id => ({ id, enabled: false }));
    const render = (id, snapshot = {}, services = {}) =>
        renderToString(createSSRApp(Popout, { id, snapshot, services: { features, ...services } }));
    const html = await render("features");
    for (const name of ["Maximum performance", "Anti-Heat", "Stay awake on lid close", "Caffeine", "future"]) {
        assert.ok(html.includes(name), name);
    }

    const sound = { volume: { level: 37 }, microphone: { level: 15, muted: true } };
    const output = await render("volume", sound);
    const input = await render("microphone", sound);
    assert.match(output, /Volume 37%/);
    assert.match(output, /Output device/);
    assert.match(output, /Open settings/);
    assert.match(input, /Microphone muted/);
    assert.match(input, /Input device/);
    assert.doesNotMatch(input, /Open settings/);

    const battery = { level: 80, onMains: true, charging: false };
    const power = { available: ["balanced"], dynamic: true, dynamicTier: "yield" };
    const modes = await render("battery", { battery }, { power, bedMode: null });
    assert.match(modes, /Plugged in, not charging/);
    assert.match(modes, /paused — Max performance on/);
    assert.doesNotMatch(modes, /Bed mode/);
    assert.match(await render("network", { network: { kind: "ethernet" } }), /Wired/);
    assert.match(await render("bluetooth", {}, { bluetooth: { powered: true } }), /Nothing paired/);
});
