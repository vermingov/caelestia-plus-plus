<script setup>
import { invoke } from "@tauri-apps/api/core";
import { computed, ref } from "vue";

import { describe } from "../../features.js";

const props = defineProps({
    battery: { type: Object, default: null },
    services: { type: Object, required: true }
});
const power = computed(() => props.services.power);

const profileNames = {
    "power-saver": "Power saver",
    balanced: "Balanced",
    performance: "Performance"
};

const profileGlyphs = {
    "power-saver": "energy_savings_leaf",
    balanced: "balance",
    performance: "rocket_launch"
};

// Whichever mode the pointer is over, so its description is the one shown.
const focusedFeature = ref("");

// Picking a profile by hand takes it back from the auto-switcher, which is
// what the shell does too: the two cannot both be driving.
async function choosePower(name) {
    if (props.services.power.dynamic) await invoke("dynamic_profile", { on: false });
    await invoke("power_profile", { profile: name });
}

async function toggleFeature(id) {
    await invoke("feature_toggle", { id });
}

// The auto-switcher's current pick, in the words the shell uses for it.
const tierName = computed(() => {
    const tier = props.services.power.dynamicTier;
    if (tier === "yield") return "paused — Max performance on";
    if (!tier) return "starting…";
    return profileNames[tier] ?? tier;
});

const remaining = computed(() => {
    const minutes = props.battery?.minutes;
    if (minutes === null || minutes === undefined) return "";
    const hours = Math.floor(minutes / 60);
    const rest = minutes % 60;
    const spell = hours > 0 ? `${hours} hr${hours === 1 ? "" : "s"} ${rest} mins` : `${rest} mins`;
    return props.battery.charging ? `Time until charged: ${spell}` : `Time remaining: ${spell}`;
});

// Charging is a state, not a duration: the bar has no business guessing at
// hours remaining from a single capacity reading.
//
// Plugged in and not charging is its own state and has to be said out loud.
// A laptop held at a charge threshold, or on a USB-C supply too weak to
// charge it, sits there for hours — and "On battery" is simply untrue while
// the cable is in.
const batteryLabel = computed(() => {
    if (!props.battery) return "";
    if (props.battery.charging) return "Charging";
    return props.battery.onMains ? "Plugged in, not charging" : "On battery";
});
</script>

<template>
    <template v-if="battery">
        <div class="headline">{{ remaining || `${battery.level}%` }}</div>
        <div class="meter">
            <div
                class="fill"
                :class="{ charging: battery.charging }"
                :style="{ width: `${battery.level}%` }"
            ></div>
        </div>
        <div class="detail">{{ battery.level }}% · {{ batteryLabel }}</div>
    </template>

    <!-- Thermal throttling and the like: the machine is not
         giving what the profile asks for, and saying so is the
         difference between a slow laptop and a broken one. -->
    <div v-if="power.degraded" class="warning">
        <span class="glyph material-symbols-rounded">warning</span>
        <span>Performance degraded — {{ power.degraded.replaceAll("-", " ") }}</span>
    </div>

    <!-- The profile switch lives here whether or not there is a
         battery: on a desktop it is the whole popout. One row of
         dials rather than a list, because they are one choice. -->
    <div v-if="power.available.length" class="dials">
        <button
            v-for="name in power.available"
            :key="name"
            class="dial"
            :class="{ on: name === power.profile && !power.dynamic }"
            :title="profileNames[name] ?? name"
            @click="choosePower(name)"
        >
            <span class="glyph material-symbols-rounded">{{ profileGlyphs[name] ?? "balance" }}</span>
        </button>

        <!-- The auto-switcher, which takes the choice over rather
             than being one of the choices: it is on top of a
             profile, not instead of one. -->
        <button
            class="dial"
            :class="{ on: power.dynamic }"
            title="Auto-switch by load"
            @click="invoke('dynamic_profile', { on: !power.dynamic })"
        >
            <span class="glyph material-symbols-rounded">auto_mode</span>
        </button>
    </div>

    <div v-if="power.dynamic" class="detail">
        Auto-switching by load{{ power.dynamicTier ? ` — now: ${tierName}` : "" }}
    </div>

    <!-- The modes that change how the machine behaves on battery,
         each with the sentence that says what it actually does. -->
    <div class="switches">
        <div
            v-if="services.bedMode !== null"
            class="switch-row"
            @mouseenter="focusedFeature = 'bedMode'"
            @click="invoke('bed_mode')"
        >
            <span class="glyph material-symbols-rounded">bed</span>
            <span class="label">Bed mode</span>
            <span class="switch" :class="{ on: services.bedMode }">
                <span class="knob">
                    <span class="material-symbols-rounded">
                        {{ services.bedMode ? "check" : "close" }}
                    </span>
                </span>
            </span>
        </div>

        <div
            v-for="feature in services.features"
            :key="feature.id"
            class="switch-row"
            @mouseenter="focusedFeature = feature.id"
            @click="toggleFeature(feature.id)"
        >
            <span class="glyph material-symbols-rounded">{{ describe(feature.id).glyph }}</span>
            <span class="label">{{ describe(feature.id).name }}</span>
            <span class="switch" :class="{ on: feature.enabled }">
                <span class="knob">
                    <span class="material-symbols-rounded">{{ feature.enabled ? "check" : "close" }}</span>
                </span>
            </span>
        </div>
        <!-- Reserved whether or not anything is hovered, so that
             moving between switches does not resize the panel
             under the pointer. -->
        <div class="detail wrap description">
            {{ describe(focusedFeature, "Hover a mode to see what it does").detail }}
        </div>
    </div>
</template>
