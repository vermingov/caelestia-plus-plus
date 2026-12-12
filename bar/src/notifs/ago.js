import { ref, watch } from "vue";

/**
 * "now", "4m", "2h", "3d": how long ago something happened, as short as the
 * shell's own said it.
 */
export function ago(time, now) {
    const minutes = Math.floor((now - time) / 60000);
    if (minutes < 1) return "now";
    const hours = Math.floor(minutes / 60);
    const days = Math.floor(hours / 24);
    if (days > 0) return `${days}d`;
    if (hours > 0) return `${hours}h`;
    return `${minutes}m`;
}

// One clock for visible timestamps. Refresh immediately after an idle spell.
export function useNow(visible, every = 20000) {
    const now = ref(Date.now());
    watch(visible, (active, _, cleanup) => {
        if (!active) return;
        now.value = Date.now();
        const timer = setInterval(() => (now.value = Date.now()), every);
        cleanup(() => clearInterval(timer));
    }, { immediate: true });
    return now;
}
