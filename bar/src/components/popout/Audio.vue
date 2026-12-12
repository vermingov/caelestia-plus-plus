<script setup>
import { invoke } from "@tauri-apps/api/core";
import { computed, shallowRef } from "vue";

import { useRefresh } from "./refresh.js";

const props = defineProps({
    input: Boolean,
    channel: { type: Object, required: true }
});
const nodes = shallowRef([]);
const { reloadAfter } = useRefresh(async current => {
    const [outputs, inputs] = await invoke("audio_nodes");
    if (current()) nodes.value = props.input ? inputs : outputs;
});
const headline = computed(() => {
    if (props.channel.muted) return props.input ? "Microphone muted" : "Muted";
    return (props.input ? "Microphone " : "Volume ") + props.channel.level + "%";
});

function chooseNode(node) {
    const kind = props.input ? "source" : "sink";
    return reloadAfter(invoke("audio_default", { kind, name: node.name }), 400);
}
</script>

<template>
    <div class="headline">{{ headline }}</div>
    <input
        class="slider"
        type="range"
        min="0"
        max="100"
        :value="channel.level"
        @input="invoke(input ? 'mic_to' : 'volume_to', { level: Number($event.target.value) })"
    />

    <div class="caption">{{ input ? "Input" : "Output" }} device</div>
    <div class="list">
        <div
            v-for="node in nodes"
            :key="node.name"
            class="entry"
            :class="{ current: node.default }"
            @click="chooseNode(node)"
        >
            <span class="glyph material-symbols-rounded">{{ input ? "mic" : "speaker" }}</span>
            <span class="label">{{ node.description }}</span>
        </div>
    </div>

    <div class="detail">Click the icon to {{ channel.muted ? "unmute" : "mute" }}</div>

    <button v-if="!input" class="wide" @click="invoke('open_settings')">
        <span class="glyph material-symbols-rounded">settings</span>
        Open settings
    </button>
</template>
