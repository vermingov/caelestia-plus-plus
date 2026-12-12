<script setup>
import { openLink } from "./api.js";

// Render only text segments from markup.js, never HTML supplied by the sender.
defineProps({
    parts: { type: Array, required: true }
});
</script>

<template>
    <p class="body">
        <template v-for="(run, index) in parts" :key="index">
            <a
                v-if="run.href"
                :class="{ bold: run.bold, italic: run.italic }"
                @click.stop.prevent="openLink(run.href)"
                >{{ run.text }}</a
            >
            <span v-else :class="{ bold: run.bold, italic: run.italic, underline: run.underline }">{{
                run.text
            }}</span>
        </template>
    </p>
</template>
