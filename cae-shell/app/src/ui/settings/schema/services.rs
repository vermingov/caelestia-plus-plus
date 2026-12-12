use super::{GPU_MONITOR, Item, Page, Pick, Section, choice, scaled, shell, stepper, switch};

const UNITS: &[(&str, Pick)] = &[("°C", Pick::Flag(false)), ("°F", Pick::Flag(true))];

pub(super) const SERVICES: &[Section] = &[
    Section {
        title: "",
        items: &[Item::Leads {
            glyph: "notifications",
            to: || Page::Notifications,
            says: |_| "Timeouts, fullscreen, toasts".to_string(),
        }],
    },
    Section {
        title: "Refresh intervals",
        items: &[
            stepper("Media position", shell("dashboard.mediaUpdateInterval"), 500., (100., 2000., 50.), "ms"),
            scaled("System monitor", shell("dashboard.resourceUpdateInterval"), 1000., (0.5, 10., 0.5), 0.001, "s")
                .noted("CPU, memory and GPU on the dashboard"),
        ],
    },
    Section {
        title: "Media",
        items: &[choice(
            "Lyrics source",
            shell("services.lyricsBackend"),
            0,
            &[("Auto", Pick::Word("Auto")), ("Local", Pick::Word("Local")), ("LRCLIB", Pick::Word("LRCLIB")), ("NetEase", Pick::Word("NetEase"))],
        )],
    },
    Section {
        title: "Steps",
        items: &[
            scaled("Volume step", shell("services.audioIncrement"), 0.1, (1., 50., 1.), 100., "%").noted("Volume change per scroll step"),
            scaled("Brightness step", shell("services.brightnessIncrement"), 0.1, (1., 50., 1.), 100., "%"),
            scaled("Maximum volume", shell("services.maxVolume"), 1., (50., 200., 5.), 100., "%"),
        ],
    },
    Section {
        title: "Tuning",
        items: &[
            Item::Leads { glyph: "graphic_eq", to: || Page::Visualiser, says: |_| "Style, colour and refresh rate".to_string() },
            switch("Scheme from the wallpaper", shell("services.smartScheme"), true)
                .noted("Match light or dark mode and palette style to the wallpaper"),
            GPU_MONITOR,
        ],
    },
];

const FULLSCREEN_TOASTS: &[(&str, Pick)] =
    &[("Never", Pick::Word("off")), ("Important", Pick::Word("important")), ("Always", Pick::Word("all"))];

pub(super) const NOTIFICATIONS: &[Section] = &[
    Section {
        title: "",
        items: &[
            choice("Over fullscreen windows", shell("notifs.fullscreen"), 1, &[("Hidden", Pick::Word("off")), ("Shown", Pick::Word("on"))]),
            switch("Auto-dismiss notifications", shell("notifs.expire"), true)
                .noted("Turn off to keep notifications visible until dismissed"),
            stepper("Default timeout", shell("notifs.defaultExpireTimeout"), 5000., (1000., 60000., 500.), "ms")
                .noted("Applies when the sender sets no timeout")
                .needs(shell("notifs.expire"), true),
            switch("Expand notifications by default", shell("notifs.openExpanded"), false),
            stepper("Previews per group", shell("notifs.groupPreviewNum"), 3., (1., 10., 1.), "").noted("Expand a group to see all its notifications"),
            switch("Run single actions on click", shell("notifs.actionOnClick"), false),
        ],
    },
    Section {
        title: "Shell messages",
        items: &[
            choice("Over fullscreen windows", shell("utilities.toasts.fullscreen"), 0, FULLSCREEN_TOASTS),
            stepper("Maximum visible messages", shell("utilities.maxToasts"), 4., (1., 10., 1.), ""),
        ],
    },
    Section {
        title: "Show a message when",
        items: &[
            switch("Charging starts or stops", shell("utilities.toasts.chargingChanged"), true),
            switch("Game mode changes", shell("utilities.toasts.gameModeChanged"), true),
            switch("Do not disturb changes", shell("utilities.toasts.dndChanged"), true),
            switch("The audio output changes", shell("utilities.toasts.audioOutputChanged"), true),
            switch("The audio input changes", shell("utilities.toasts.audioInputChanged"), true),
            switch("Caps lock changes", shell("utilities.toasts.capsLockChanged"), true),
            switch("Num lock changes", shell("utilities.toasts.numLockChanged"), true),
            switch("The keyboard layout changes", shell("utilities.toasts.kbLayoutChanged"), true),
            switch("The VPN connects or disconnects", shell("utilities.toasts.vpnChanged"), true),
            switch("A new track starts", shell("utilities.toasts.nowPlaying"), false),
        ],
    },
];

pub(super) const REGION: &[Section] = &[
    Section {
        title: "Units",
        items: &[
            choice("Weather", shell("services.useFahrenheit"), 0, UNITS),
            choice("CPU and GPU temperatures", shell("services.useFahrenheitPerformance"), 0, UNITS),
        ],
    },
    Section {
        title: "Time",
        items: &[choice(
            "Clock",
            shell("services.useTwelveHourClock"),
            0,
            &[("24-hour", Pick::Flag(false)), ("12-hour", Pick::Flag(true))],
        )],
    },
];
