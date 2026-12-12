import { listen } from "@tauri-apps/api/event";
import { onBeforeUnmount } from "vue";

// Tauri registers listeners asynchronously. A config change can remove a
// component while its registration is still on the way back from the host.
export function useListen() {
    const stops = [];
    let closed = false;
    onBeforeUnmount(() => {
        closed = true;
        for (const stop of stops) stop();
    });

    return async (name, handle) => {
        if (closed) return;
        const stop = await listen(name, event => {
            if (!closed) return handle(event);
        });
        if (closed) stop();
        else stops.push(stop);
    };
}
