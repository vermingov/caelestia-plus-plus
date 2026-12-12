import { onBeforeUnmount, onMounted } from "vue";

// Finish device writes after a panel closes. Only the current panel's
// latest read can replace its list or schedule more work.
export function useRefresh(read) {
    let open = true;
    let version = 0;
    let settling;

    function invalidate() {
        version++;
        clearTimeout(settling);
    }

    async function reload() {
        if (!open) return;
        const request = ++version;
        await read(() => open && request === version);
    }

    async function reloadAfter(write, delay) {
        await write;
        if (!open) return;
        clearTimeout(settling);
        settling = setTimeout(reload, delay);
    }

    onMounted(reload);
    onBeforeUnmount(() => {
        open = false;
        invalidate();
    });
    return { reload, reloadAfter, invalidate };
}
