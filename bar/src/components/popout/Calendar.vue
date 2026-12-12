<script setup>
import { onBeforeUnmount, onMounted, ref } from "vue";

let midnight;
const today = ref("");
const week = ref(0);
function calendar() {
    const date = new Date();
    today.value = date.toLocaleDateString([], { weekday: "long", day: "numeric", month: "long", year: "numeric" });

    // The ISO week belongs to the year of its Thursday.
    const thursday = new Date(date.getFullYear(), date.getMonth(), date.getDate() + 3 - ((date.getDay() + 6) % 7));
    const first = new Date(thursday.getFullYear(), 0, 4);
    week.value = 1 + Math.round(((thursday - first) / 86_400_000 - 3 + ((first.getDay() + 6) % 7)) / 7);

    const now = date.getTime();
    midnight = setTimeout(calendar, date.setHours(24, 0, 0, 20) - now);
}

onMounted(calendar);
onBeforeUnmount(() => clearTimeout(midnight));
</script>

<template>
    <div class="headline">{{ today }}</div>
    <div class="detail">Week {{ week }}</div>
</template>
