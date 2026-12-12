const features = {
    maxPerf: {
        name: "Maximum performance",
        glyph: "bolt",
        detail: "Pins CPU and GPU at their limits, tuned to this machine"
    },
    antiHeat: {
        name: "Anti-Heat",
        glyph: "ac_unit",
        detail: "Runs cooler at full speed: undervolt and early fans, never power caps"
    },
    lidStay: {
        name: "Stay awake on lid close",
        glyph: "laptop",
        detail: "The lid stops suspending the machine; the screen still turns off"
    },
    caffeine: {
        name: "Caffeine",
        glyph: "coffee",
        detail: "Nothing idles, blanks or locks while this is on"
    },
    gameMode: {
        name: "Game mode",
        glyph: "sports_esports",
        detail: "Quietens the desktop and keeps the compositor out of the way"
    },
    bedMode: {
        name: "Bed mode",
        glyph: "bed",
        detail: "Much more sensitive fan curve for restricted airflow, e.g. on a bed. Fans only — your power profile is untouched"
    }
};

export function describe(id, detail = "") {
    return Object.hasOwn(features, id) ? features[id] : { name: id, glyph: "tune", detail };
}
