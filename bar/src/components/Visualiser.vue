<script setup>
import { onBeforeUnmount, onMounted, ref } from "vue";

import { useListen } from "../listen.js";

const listen = useListen();
const canvas = ref(null);
// The pill's height, and it has to stay in step with --height in the
// stylesheet: the canvas is positioned from the top of the bar, so anything
// taller than the pill hangs out of the bottom of it.
const HEIGHT = 38;

/// Thin bars with air between them, repeated across the whole width — the
/// shape the shell's own visualiser has. A band wide enough to read
/// individually stops being a spectrum and starts being a bar chart.
const BAND = 2;
const GAP = 3;

let context = null;
let width = 0;
let scale = 0;

function draw([levels, live]) {
    if (!context) return;
    // Some displays change scale after resizing or without a resize event.
    if (scale !== (window.devicePixelRatio || 1)) resize();

    context.clearRect(0, 0, width, HEIGHT);
    if (!live || !levels.length) return;

    // Behind the bar's own content, so it is a texture rather than a thing to
    // read: loud enough to notice moving, quiet enough that the clock on top
    // of it stays legible.
    context.globalAlpha = 0.14;
    context.fillStyle = "#fff";

    // As many thin bands as the width takes, with the spectrum repeated and
    // mirrored across them: twenty-eight bands stretched over 1920px would be
    // fence posts, and a single unmirrored sweep leaves half the bar dead.
    const pitch = BAND + GAP;
    const bands = Math.floor(width / pitch);
    const cycle = levels.length * 2;

    for (let i = 0; i < bands; i++) {
        // Walk the spectrum out and back, so bass meets bass where the
        // pattern repeats rather than cutting from treble to bass.
        const step = i % cycle;
        const level = levels[step < levels.length ? step : cycle - 1 - step] / 255;
        const height = Math.max(1, level * HEIGHT * 0.75);
        // Plain rectangles, not rounded ones. A radius of one on a band two
        // pixels wide softens a single row nobody can see, and building and
        // filling a path per band cost the web process over a third more than
        // four hundred rectangles the canvas can batch.
        context.fillRect(i * pitch, HEIGHT - height, BAND, height);
    }
}

// An output can change resolution without replacing its bar. Resizing
// the backing store also resets the context transform.
function resize() {
    const ratio = window.devicePixelRatio || 1;
    if (width === window.innerWidth && scale === ratio) return;
    scale = ratio;
    width = window.innerWidth;
    canvas.value.width = width * scale;
    canvas.value.height = HEIGHT * scale;
    context.scale(scale, scale);
}

onMounted(() => {
    context = canvas.value.getContext("2d");
    if (!context) return;
    resize();
    window.addEventListener("resize", resize);
    // Frames go straight to the canvas. No other bar component depends on
    // them, and a disabled visualiser needs no listener.
    return listen("spectrum", event => draw(event.payload));
});
onBeforeUnmount(() => window.removeEventListener("resize", resize));
</script>

<template>
    <!-- Behind the whole bar, at low opacity: the shell's own visualiser is a
         texture across the pill rather than a widget in a slot, and this is
         the same idea. -->
    <canvas ref="canvas" class="visualiser" :style="{ height: `${HEIGHT}px` }"></canvas>
</template>
