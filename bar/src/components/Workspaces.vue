<script setup>
import { invoke } from "@tauri-apps/api/core";
import { computed, ref, watch } from "vue";

const props = defineProps({
    workspaces: { type: Array, default: () => [] },
    // The shell's own bar options: a fixed group that pages rather than a row
    // whose length changes under the pointer every time a workspace empties,
    // plus the three looks the config can ask for.
    options: {
        type: Object,
        default: () => ({
            shown: 5,
            occupiedBg: true,
            activeTrail: true,
            showWindows: false,
            label: "",
            occupiedLabel: "",
            activeLabel: ""
        })
    }
});

const shown = computed(() => Math.max(1, props.options.shown));

const focused = computed(() => props.workspaces.find(workspace => workspace.focused)?.id ?? 1);

// The group the focused workspace falls in: 1–5, then 6–10, and so on.
const offset = computed(() => Math.floor((focused.value - 1) / shown.value) * shown.value);

const pips = computed(() =>
    Array.from({ length: shown.value }, (_, index) => {
        const id = offset.value + index + 1;
        const workspace = props.workspaces.find(entry => entry.id === id);
        const occupied = (workspace?.windows ?? 0) > 0;
        const isFocused = id === focused.value;

        // The config can put a character in place of the number — one for
        // every pip, and separate ones for the occupied and focused states.
        const label =
            (isFocused && props.options.activeLabel) ||
            (occupied && props.options.occupiedLabel) ||
            props.options.label ||
            String(id);

        return { id, occupied, focused: isFocused, label, windows: workspace?.windows ?? 0 };
    })
);

// A filled track behind the run of occupied pips, as the shell draws it: it
// says which part of the row has anything on it without marking each one.
const occupiedRun = computed(() => {
    const occupied = pips.value.map(pip => pip.occupied);
    const first = occupied.indexOf(true);
    if (first === -1) return null;
    const last = occupied.lastIndexOf(true);
    return { first, count: last - first + 1 };
});

const track = ref(null);
const destination = ref(null);
const marker = ref({ x: 0, width: 0, shown: false });

function measureMarker() {
    const current = track.value?.querySelector(".ws.focused");
    if (!current) {
        destination.value = null;
        return;
    }
    const { offsetLeft: x, offsetWidth: width } = current;
    const previous = destination.value;
    if (!previous || previous.x !== x || previous.width !== width) {
        destination.value = { x, width, shown: true };
    }
}

// Each page has a fixed set of keyed pips. Observe their actual sizes so a
// wider label can move the marker even if the whole row stays the same width.
watch([track, offset, shown], ([row], _, cleanup) => {
    if (!row) return;
    const observer = new ResizeObserver(measureMarker);
    observer.observe(row);
    for (const pip of row.querySelectorAll(".ws")) observer.observe(pip);
    cleanup(() => observer.disconnect());
}, { flush: "post" });
watch(focused, measureMarker, { flush: "post" });

// Stretch across both positions for one frame, then settle. Replacing the
// destination or unmounting cancels whichever frame is still pending.
watch([destination, () => props.options.activeTrail], ([to, trail], _, cleanup) => {
    const from = marker.value;
    if (!to || !trail || !from.shown || from === to) {
        marker.value = to ?? { ...from, shown: false };
        return;
    }
    const left = Math.min(from.x, to.x);
    const right = Math.max(from.x + from.width, to.x + to.width);
    marker.value = { x: left, width: right - left, shown: true };
    let frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => { marker.value = to; });
    });
    cleanup(() => cancelAnimationFrame(frame));
});

// Scrolling the row walks the workspaces, the way it does in the shell's bar.
function onWheel(event) {
    invoke("cycle_workspace", { forward: event.deltaY > 0 });
}
</script>

<template>
    <div ref="track" class="workspaces" @wheel.prevent.stop="onWheel">
        <div
            class="marker"
            :style="{
                transform: `translateX(${marker.x}px)`,
                width: `${marker.width}px`,
                opacity: marker.shown ? 1 : 0
            }"
        ></div>

        <!-- Behind the pips, covering the run that has windows on it. -->
        <div
            v-if="options.occupiedBg && occupiedRun"
            class="occupied-bg"
            :style="{
                left: `${3 + occupiedRun.first * 24}px`,
                width: `${occupiedRun.count * 24 - 2}px`
            }"
        ></div>

        <div
            v-for="pip in pips"
            :key="pip.id"
            class="ws"
            :class="{ focused: pip.focused, occupied: pip.occupied }"
            @click="invoke('focus_workspace', { id: pip.id })"
        >
            {{ pip.label }}
            <span v-if="options.showWindows && pip.windows" class="count">{{ pip.windows }}</span>
        </div>
    </div>
</template>
