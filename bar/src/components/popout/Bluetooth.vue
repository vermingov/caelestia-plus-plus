<script setup>
import { invoke } from "@tauri-apps/api/core";
import { shallowRef } from "vue";

import { useRefresh } from "./refresh.js";

const props = defineProps({ bluetooth: { type: Object, required: true } });
const devices = shallowRef([]);
const { reloadAfter } = useRefresh(async current => {
    const found = await invoke("bluetooth_devices");
    if (current()) devices.value = found;
});

function toggleBluetooth() {
    return reloadAfter(invoke("bluetooth_radio", { on: !props.bluetooth.powered }), 900);
}

function toggleDevice(device) {
    return reloadAfter(invoke("bluetooth_connect", { address: device.address, connect: !device.connected }), 900);
}

function forget(device) {
    return reloadAfter(invoke("bluetooth_forget", { address: device.address }), 600);
}

async function toggleDiscovering() {
    await invoke("bluetooth_discover", { on: !props.bluetooth.discovering });
}
</script>

<template>
    <div class="row">
        <div class="headline">Bluetooth</div>
        <button class="toggle" :class="{ on: bluetooth.powered }" @click="toggleBluetooth">
            {{ bluetooth.powered ? "On" : "Off" }}
        </button>
    </div>

    <div class="row">
        <div class="detail">Discovering</div>
        <button
            class="toggle"
            :class="{ on: bluetooth.discovering }"
            @click="toggleDiscovering"
        >
            {{ bluetooth.discovering ? "On" : "Off" }}
        </button>
    </div>

    <div class="caption">
        {{ devices.length }} device{{ devices.length === 1 ? "" : "s" }} available<template
            v-if="bluetooth.connected"
        >
            ({{ bluetooth.connected }} connected)</template
        >
    </div>

    <div class="list">
        <div
            v-for="device in devices"
            :key="device.address"
            class="entry"
            :class="{ current: device.connected }"
            @click="toggleDevice(device)"
        >
            <span class="glyph material-symbols-rounded">
                {{ device.connected ? "bluetooth_connected" : "bluetooth" }}
            </span>
            <span class="label">{{ device.name }}</span>
            <!-- Forgetting is deliberate, so it is its own target
                 rather than something the row does. -->
            <button class="ghost" title="Forget" @click.stop="forget(device)">
                <span class="glyph material-symbols-rounded">close</span>
            </button>
        </div>
        <div v-if="!devices.length" class="detail">Nothing paired</div>
    </div>

    <button class="wide" @click="invoke('open_settings')">
        <span class="glyph material-symbols-rounded">settings</span>
        Open settings
    </button>
</template>
