<script>
// Opening the panel again must wait for a pending radio change. No
// credentials or access point lists survive the previous component.
let radioWrite;
</script>

<script setup>
import { invoke } from "@tauri-apps/api/core";
import { computed, onBeforeUnmount, ref, shallowRef } from "vue";

import { useRefresh } from "./refresh.js";

const props = defineProps({ network: { type: Object, required: true } });
const networks = shallowRef([]);
const wifiEnabled = ref(null);
const wired = shallowRef([]);
const scanning = ref(false);
const joining = ref("");
const password = ref("");
const failure = ref("");
const busy = ref(false);

const networkLabel = computed(() => {
    if (props.network.kind === "ethernet") return "Wired";
    if (props.network.kind === "wifi") return "Wireless";
    return "No connection";
});

const { reload, reloadAfter, invalidate } = useRefresh(async current => {
    if (radioWrite) {
        await radioWrite;
        if (!current()) return;
    }
    // A slow list must not block the radio switch.
    invoke("wifi_enabled").catch(() => null).then(enabled => {
        if (current()) wifiEnabled.value = enabled;
    });
    const [wifi, ethernet] = await Promise.all([invoke("wifi_list"), invoke("ethernet_list")]);
    if (current()) {
        networks.value = wifi;
        wired.value = ethernet;
    }
});

let scanTimer;
let closed = false;
onBeforeUnmount(() => {
    closed = true;
    clearTimeout(scanTimer);
});

// nmcli returns before the scan has finished. Give it its full delay
// even if a separate radio or Ethernet change is settling.
async function rescan() {
    scanning.value = true;
    try {
        await invoke("wifi_rescan");
    } catch (error) {
        if (!closed) scanning.value = false;
        throw error;
    }
    if (closed) return;
    scanTimer = setTimeout(async () => {
        try {
            await reload();
        } finally {
            if (!closed) scanning.value = false;
        }
    }, 2200);
}

function toggleEthernet(device) {
    return reloadAfter(invoke("ethernet_set", { interface: device.interface, connect: !device.connected }), 1200);
}

// A network that has been joined before, or an open one, needs nothing from
// anybody; anything else asks for the password in place.
async function choose(entry) {
    if (entry.active) return;
    if (entry.secured && !entry.known) {
        joining.value = entry.ssid;
        password.value = "";
        failure.value = "";
        return;
    }
    await join(entry.ssid, "");
}

async function join(ssid, secret) {
    busy.value = true;
    failure.value = "";
    try {
        await invoke("wifi_join", { ssid, password: secret });
        if (closed) return;
        joining.value = "";
        password.value = "";
        await reload();
    } catch (error) {
        if (!closed) failure.value = String(error);
    } finally {
        if (!closed) busy.value = false;
    }
}

async function toggleRadio() {
    if (wifiEnabled.value === null) return;
    const on = !wifiEnabled.value;
    wifiEnabled.value = null;
    invalidate();
    const write = invoke("wifi_radio", { on }).catch(error => console.error("Wi-Fi switch failed", error));
    radioWrite = write;
    await reloadAfter(write, 900);
    if (radioWrite === write) radioWrite = null;
}
</script>

<template>
    <div class="row">
        <div class="headline">{{ networkLabel }}</div>
        <button class="toggle" :class="{ on: wifiEnabled }" :disabled="wifiEnabled === null" @click="toggleRadio">
            Wi-Fi {{ wifiEnabled === null ? "…" : wifiEnabled ? "On" : "Off" }}
        </button>
    </div>

    <div v-if="network.kind === 'wifi'" class="meter">
        <div class="fill" :style="{ width: `${network.strength}%` }"></div>
    </div>

    <div class="caption">
        {{ networks.length }} network{{ networks.length === 1 ? "" : "s" }} available
    </div>

    <div class="list">
        <TransitionGroup name="entry">
            <div
                v-for="entry in networks"
                :key="entry.ssid"
                class="entry"
                :class="{ current: entry.active }"
                @click="choose(entry)"
            >
                <span class="glyph material-symbols-rounded">
                    {{ entry.secured ? "wifi_lock" : "wifi" }}
                </span>
                <span class="label">{{ entry.ssid }}</span>
                <span class="trailing">{{ entry.strength }}%</span>
            </div>
        </TransitionGroup>
        <div v-if="!networks.length" class="detail">Nothing in range</div>
    </div>

    <button class="wide" :disabled="scanning" @click="rescan">
        <span class="glyph material-symbols-rounded" :class="{ spinning: scanning }">refresh</span>
        {{ scanning ? "Scanning…" : "Rescan networks" }}
    </button>

    <!-- Wired devices, which the shell's popout lists under the
         same roof: a dock or a USB adapter is something you
         connect and disconnect like anything else. -->
    <template v-if="wired.length">
        <div class="headline">Ethernet</div>
        <div class="caption">
            {{ wired.length }} device{{ wired.length === 1 ? "" : "s" }} available
        </div>
        <div class="list">
            <div
                v-for="device in wired"
                :key="device.interface"
                class="entry"
                :class="{ current: device.connected }"
                @click="toggleEthernet(device)"
            >
                <span class="glyph material-symbols-rounded">lan</span>
                <span class="label">{{ device.connection || device.interface }}</span>
                <span class="trailing">{{ device.connected ? "Connected" : "Off" }}</span>
            </div>
        </div>
    </template>

    <!-- Asked for in place rather than in a dialog: the panel is
         already the thing being looked at. -->
    <form v-if="joining" class="ask" @submit.prevent="join(joining, password)">
        <input
            v-model="password"
            class="field"
            type="password"
            :placeholder="`Password for ${joining}`"
            autofocus
        />
        <button class="toggle on" type="submit" :disabled="busy">
            {{ busy ? "…" : "Join" }}
        </button>
    </form>
    <div v-if="failure" class="detail wrap alert">{{ failure }}</div>
</template>
