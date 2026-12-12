<script setup>
import { invoke } from "@tauri-apps/api/core";
import { computed, ref, watch } from "vue";

import { describe } from "../features.js";
import { closed, opens } from "../overhang.js";

import Audio from "./popout/Audio.vue";
import Bluetooth from "./popout/Bluetooth.vue";
import Calendar from "./popout/Calendar.vue";
import Network from "./popout/Network.vue";
import Power from "./popout/Power.vue";

const props = defineProps({
    playing: { type: Object, default: null },
    // Which item is being hovered, "" for none.
    id: { type: String, default: "" },
    // Centre of the item that opened it, in page coordinates.
    x: { type: Number, default: 0 },
    snapshot: { type: Object, required: true },
    services: { type: Object, required: true },
    active: { type: Object, default: () => ({ title: "", class: "" }) }
});

const emit = defineEmits(["keep", "leave", "placed"]);

const panel = ref(null);

// One width for every panel, fixed in the stylesheet as well as here.
//
// It used to be measured after each render, which meant every change of
// content — a scan coming back, a description appearing under a switch —
// moved the panel sideways under the pointer. A constant cannot do that.
const WIDTH = 340;

// Kept inside the screen: an item at either end would otherwise open a panel
// with half of it off the edge.
const left = computed(() => {
    const margin = 8;
    return Math.min(Math.max(props.x - WIDTH / 2, margin), window.innerWidth - WIDTH - margin);
});

const guards = computed(() => props.services.guards);

// Observe the actual box, including wrapped text, delayed scans and
// newly shown controls. A different panel can reuse the same element.
function place() {
    if (props.id && panel.value) emit("placed", panel.value.getBoundingClientRect());
}

watch(panel, (element, _, cleanup) => {
    if (!element) return;
    const observer = new ResizeObserver(place);
    observer.observe(element);
    cleanup(() => observer.disconnect());
});
watch(left, place, { flush: "post" });
</script>

<template>
    <Transition name="popout" @before-enter="opens" @after-enter="place" @after-leave="closed">
        <div
            v-if="id"
            ref="panel"
            class="popout"
            :style="{ transform: `translateX(${left}px)` }"
            @mouseenter="emit('keep')"
            @mouseleave="emit('leave')"
        >
            <Network v-if="id === 'network'" :network="snapshot.network" />
            <Bluetooth v-else-if="id === 'bluetooth'" :bluetooth="services.bluetooth" />
            <Audio v-else-if="id === 'volume' && snapshot.volume" :channel="snapshot.volume" />
            <Audio v-else-if="id === 'microphone' && snapshot.microphone" :channel="snapshot.microphone" input />
            <Power v-else-if="id === 'battery'" :battery="snapshot.battery" :services="services" />
            <template v-else-if="id === 'guards'">
                <div class="headline">{{ guards.connected ? "Protected" : "Guards offline" }}</div>
                <div class="detail">
                    <template v-if="!guards.connected">Neither daemon is answering</template>
                    <template v-else-if="guards.pending > 0">
                        {{ guards.pending }} waiting on you
                    </template>
                    <template v-else>{{ guards.rules }} rules, nothing waiting</template>
                </div>
                <div class="detail">Click to open the security centre</div>
            </template>

            <template v-else-if="id === 'features'">
                <div class="headline">Feature modes</div>
                <div class="list">
                    <div
                        v-for="feature in services.features"
                        :key="feature.id"
                        class="entry"
                        :class="{ current: feature.enabled }"
                    >
                        <span class="label">{{ describe(feature.id).name }}</span>
                        <span class="trailing">{{ feature.enabled ? "On" : "Off" }}</span>
                    </div>
                </div>
                <div class="detail">Click to open the menu</div>
            </template>

            <template v-else-if="id === 'brightness'">
                <div class="headline">Brightness {{ snapshot.brightness }}%</div>
                <input
                    class="slider"
                    type="range"
                    min="1"
                    max="100"
                    :value="snapshot.brightness"
                    @input="invoke('brightness_to', { level: Number($event.target.value) })"
                />
                <div class="detail">Scroll the icon to step it</div>
            </template>

            <template v-else-if="id === 'gpu'">
                <div class="headline">Graphics</div>
                <div class="meter"><div class="fill" :style="{ width: `${snapshot.gpu ?? 0}%` }"></div></div>
                <div class="detail">{{ Math.round(snapshot.gpu ?? 0) }}% in use</div>
            </template>

            <template v-else-if="id === 'media' && playing">
                <div class="headline">{{ playing.title || playing.identity }}</div>
                <div v-if="playing.artist" class="detail wrap">{{ playing.artist }}</div>
                <div class="transport">
                    <button
                        class="control"
                        :disabled="!playing.canGoPrevious"
                        @click="invoke('media_control', { action: 'Previous' })"
                    >
                        <span class="glyph material-symbols-rounded">skip_previous</span>
                    </button>
                    <button class="control primary" @click="invoke('media_control', { action: 'PlayPause' })">
                        <span class="glyph material-symbols-rounded">
                            {{ playing.playing ? "pause" : "play_arrow" }}
                        </span>
                    </button>
                    <button
                        class="control"
                        :disabled="!playing.canGoNext"
                        @click="invoke('media_control', { action: 'Next' })"
                    >
                        <span class="glyph material-symbols-rounded">skip_next</span>
                    </button>
                </div>
                <div class="detail">{{ playing.identity }}</div>
            </template>

            <template v-else-if="id === 'cpu'">
                <div class="headline">Processor</div>
                <div class="meter"><div class="fill" :style="{ width: `${snapshot.cpu}%` }"></div></div>
                <div class="detail">{{ Math.round(snapshot.cpu) }}% in use</div>
            </template>

            <template v-else-if="id === 'memory'">
                <div class="headline">Memory</div>
                <div class="meter"><div class="fill" :style="{ width: `${snapshot.memory}%` }"></div></div>
                <div class="detail">
                    {{ snapshot.memoryUsedGb.toFixed(1) }} of {{ snapshot.memoryTotalGb.toFixed(1) }} GiB
                </div>
            </template>

            <template v-else-if="id === 'active'">
                <div class="headline">{{ active.class || "Desktop" }}</div>
                <div class="detail wrap">{{ active.title || "Nothing focused" }}</div>
            </template>

            <Calendar v-else-if="id === 'clock'" />
            <template v-else-if="id === 'logo'">
                <div class="headline">Caelestia++</div>
                <div class="detail">Click to open the launcher</div>
            </template>
        </div>
    </Transition>
</template>
