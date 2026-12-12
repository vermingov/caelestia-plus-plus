use super::{CLOCK_POSITION, GPU_MONITOR, Item, Page, Pick, Section, choice, on_or_off, prefs, scaled, shell, stepper, switch, text};

pub(super) const PANELS: &[Section] = &[Section {
    title: "",
    items: &[
        Item::Leads { glyph: "dock_to_bottom", to: || Page::Bar, says: |_| "Layout, workspaces and status icons".to_string() },
        Item::Leads { glyph: "apps", to: || Page::Launcher, says: |_| "Search results, shortcuts and commands".to_string() },
        Item::Leads {
            glyph: "dashboard",
            to: || Page::Dashboard,
            says: |store| on_or_off(store, shell("dashboard.enabled"), true),
        },
        Item::Leads {
            glyph: "dock_to_right",
            to: || Page::Sidebar,
            says: |store| on_or_off(store, shell("sidebar.enabled"), true),
        },
    ],
}];

pub(super) const DASHBOARD: &[Section] = &[
    Section {
        title: "",
        items: &[
            switch("Enabled", shell("dashboard.enabled"), true),
            switch("Show on hover", shell("dashboard.showOnHover"), true)
                .noted("Move the pointer to the bottom left of the screen to open the dashboard")
                .needs(shell("dashboard.enabled"), true),
        ],
    },
    Section {
        title: "Tabs",
        items: &[
            switch("Dashboard", shell("dashboard.showDashboard"), true),
            switch("Media", shell("dashboard.showMedia"), true),
            switch("Performance", shell("dashboard.showPerformance"), true),
            switch("Weather", shell("dashboard.showWeather"), true),
        ],
    },
    Section {
        title: "Performance metrics",
        items: &[
            switch("Battery", shell("dashboard.performance.showBattery"), true),
            switch("GPU", shell("dashboard.performance.showGpu"), true),
            GPU_MONITOR,
            switch("CPU", shell("dashboard.performance.showCpu"), true),
            switch("Memory", shell("dashboard.performance.showMemory"), true),
            switch("Storage", shell("dashboard.performance.showStorage"), true),
            switch("Network", shell("dashboard.performance.showNetwork"), true),
        ],
    },
];

/// The nine places the desktop clock can sit, row by row from the top left.
/// The last is where it is by default.
const CLOCK_SPOTS: &[(&str, Pick)] = &[
    ("Top left", Pick::Word("top-left")),
    ("Top centre", Pick::Word("top-center")),
    ("Top right", Pick::Word("top-right")),
    ("Middle left", Pick::Word("middle-left")),
    ("Middle", Pick::Word("middle-center")),
    ("Middle right", Pick::Word("middle-right")),
    ("Bottom left", Pick::Word("bottom-left")),
    ("Bottom centre", Pick::Word("bottom-center")),
    ("Bottom right", Pick::Word("bottom-right")),
];

/// What the page about how the desktop looks lists under the wallpaper.
pub const LOOK: &[Section] = &[
    Section {
        title: "",
        items: &[
            switch("Show wallpaper", shell("background.wallpaperEnabled"), true),
            switch("Transparency", shell("appearance.transparency.enabled"), true).noted("Show the desktop through shell panels"),
            choice("Glass tint", shell("appearance.transparency.tint"), 1, &[
                ("Clear", Pick::Word("clear")),
                ("Balanced", Pick::Word("balanced")),
                ("Dense", Pick::Word("dense")),
            ]).needs(shell("appearance.transparency.enabled"), true),
            switch("Reduce motion", shell("appearance.reduceMotion"), false).noted("Limit movement in panels and controls"),
        ],
    },
    Section {
        title: "Desktop clock",
        items: &[
            switch("Show desktop clock", shell("background.desktopClock.enabled"), false).noted("Display the time behind your windows"),
            choice("Position", CLOCK_POSITION, 8, CLOCK_SPOTS).needs(shell("background.desktopClock.enabled"), false),
            scaled("Clock size", shell("background.desktopClock.scale"), 1., (40., 400., 10.), 100., "%")
                .needs(shell("background.desktopClock.enabled"), false),
            switch("Clock background", shell("background.desktopClock.background.enabled"), true)
                .noted("Improve contrast on bright wallpapers")
                .needs(shell("background.desktopClock.enabled"), false),
            scaled("Background opacity", shell("background.desktopClock.background.opacity"), 0.7, (10., 100., 5.), 100., "%")
                .needs(shell("background.desktopClock.background.enabled"), true),
            switch("Background shadow", shell("background.desktopClock.shadow.enabled"), true)
                .needs(shell("background.desktopClock.background.enabled"), true),
        ],
    },
    Section {
        title: "When wallpaper is off",
        items: &[
            switch("Animated DNA helix", prefs("dnaEnabled"), true).noted("Play a background animation on the desktop"),
            switch("Use theme colour", prefs("dnaUseThemeColor"), true).needs(prefs("dnaEnabled"), true),
            text("Custom colour", prefs("dnaCustomColor"), "#ff5449")
                .noted("Enter a hex colour to use when the theme colour is off")
                .needs(prefs("dnaEnabled"), true),
        ],
    },
];

/// What the bar page lists under what the bar carries.
pub const BAR: &[Section] = &[
    Section {
        title: "",
        items: &[
            switch("Logo", prefs("barLogoShow"), true),
            switch("Window title", prefs("barShowActiveWindow"), false).noted("Show the active window title in the centre of the bar"),
        ],
    },
    Section {
        title: "System monitor",
        items: &[
            switch("CPU", prefs("barShowCpu"), true),
            switch("Memory", prefs("barShowRam"), true),
            switch("GPU", prefs("barShowGpu"), true),
            GPU_MONITOR,
        ],
    },
    Section {
        title: "",
        items: &[
            Item::Leads { glyph: "workspaces", to: || Page::BarWorkspaces, says: |_| "Workspace count, indicator and labels".to_string() },
            Item::Leads { glyph: "signal_cellular_alt", to: || Page::BarStatus, says: |_| "Choose which system icons to display".to_string() },
        ],
    },
];

pub(super) const BAR_WORKSPACES: &[Section] = &[
    Section {
        title: "",
        items: &[
            stepper("Workspaces shown", shell("bar.workspaces.shown"), 5., (1., cae_core::logo::BarConfig::MAX_SHOWN as f64, 1.), ""),
            switch("Track behind occupied workspaces", shell("bar.workspaces.occupiedBg"), true),
            switch("Trail behind the marker", shell("bar.workspaces.activeTrail"), true)
                .noted("The marker stretches as it travels instead of jumping"),
            switch("Window icons", shell("bar.workspaces.showWindows"), false)
                .noted("An icon for each window open on a workspace"),
            switch("Per-monitor workspaces", shell("bar.workspaces.perMonitorWorkspaces"), false)
                .noted("Each screen's bar shows only the workspaces on that screen"),
        ],
    },
    Section {
        title: "Labels",
        items: &[
            text("Every workspace", shell("bar.workspaces.label"), "The number").noted("Text drawn in place of the number"),
            text("Occupied", shell("bar.workspaces.occupiedLabel"), "The number"),
            text("Focused", shell("bar.workspaces.activeLabel"), "The number"),
        ],
    },
];

pub(super) const BAR_STATUS: &[Section] = &[Section {
    title: "",
    items: &[
        switch("Network", shell("bar.status.showNetwork"), true),
        switch("Bluetooth", shell("bar.status.showBluetooth"), true),
        switch("Battery", shell("bar.status.showBattery"), true),
        switch("Speakers", shell("bar.status.showAudio"), false),
        switch("Microphone", shell("bar.status.showMicrophone"), false),
        switch("Keyboard layout", shell("bar.status.showKbLayout"), false),
        switch("Caps lock", shell("bar.status.showLockStatus"), false),
    ],
}];

pub(super) const LAUNCHER: &[Section] = &[
    Section {
        title: "",
        items: &[
            stepper("Results shown", shell("launcher.maxShown"), 8., (1., 20., 1.), "").noted("Scroll to see additional results"),
            stepper("Wallpapers shown", shell("launcher.maxWallpapers"), 9., (1., 30., 1.), ""),
        ],
    },
    Section {
        title: "Keys and commands",
        items: &[
            switch("Vim keys", shell("launcher.vimKeybinds"), true).noted("Use Ctrl+J and Ctrl+K to move through results"),
            text("Command prefix", shell("launcher.actionPrefix"), ">").noted("Start a search with this text to run a command"),
            switch("Dangerous commands", shell("launcher.enableDangerousActions"), false)
                .noted("Lets the launcher shut down, reboot and log out"),
        ],
    },
];

pub(super) const SIDEBAR: &[Section] = &[Section {
    title: "",
    items: &[
        switch("Enabled", shell("sidebar.enabled"), true),
        stepper("Drag threshold", shell("sidebar.dragThreshold"), 80., (0., 200., 5.), "px")
            .noted("How far a drag has to go before it opens")
            .needs(shell("sidebar.enabled"), true),
    ],
}];

pub const VISUALISER: &[Section] = &[Section {
    title: "",
    items: &[
        choice("Placement", shell("bar.visualiser.placement"), 0, &[
            ("Free space", Pick::Word("free")), ("Full bar", Pick::Word("full")),
        ]),
        choice("Colour", shell("bar.visualiser.colour"), 0, &[
            ("Accent", Pick::Word("accent")), ("Blend", Pick::Word("blend")), ("White", Pick::Word("white")),
        ]),
        stepper("Visualiser bars", shell("services.visualiserBars"), 60., (10., 120., 2.), "")
            .noted("Detail on each side of the centre"),
        stepper("Height", shell("bar.visualiser.height"), 65., (20., 90., 5.), "%"),
        stepper("Opacity", shell("bar.visualiser.opacity"), 60., (10., 100., 5.), "%"),
        choice("Refresh rate", shell("bar.visualiser.refresh"), 1, &[
            ("Eco", Pick::Word("eco")), ("Balanced", Pick::Word("balanced")), ("Smooth", Pick::Word("smooth")),
        ]).noted("8, 15 or 30 frames per second during playback"),
    ],
}];
