use super::{Item, Page, Section, knob, scaled, stepper, switch, text};

pub(super) const COMPOSITOR: &[Section] = &[Section {
    title: "",
    items: &[
        Item::Leads {
            glyph: "blur_on",
            to: || Page::WindowLooks,
            says: |store| format!("Blur {}", if store.flag(knob("blurEnabled"), false) { "on" } else { "off" }),
        },
        Item::Leads {
            glyph: "space_dashboard",
            to: || Page::Gaps,
            says: |store| {
                format!("{} px between windows, {} px at the edges", store.number(knob("windowGapsIn"), 5.), store.number(knob("windowGapsOut"), 10.))
            },
        },
        Item::Leads {
            glyph: "touchpad_mouse",
            to: || Page::Input,
            says: |_| "Touchpad, gestures, volume keys, cursor".to_string(),
        },
        Item::Leads { glyph: "apps", to: || Page::LaunchedApps, says: |store| store.text(knob("terminal"), "") },
        Item::Leads { glyph: "keyboard", to: || Page::Keys, says: |_| "Workspaces, windows, apps, the shell".to_string() },
        Item::Leads { glyph: "keyboard_command_key", to: || Page::CustomKeys, says: |_| "Run a custom command with a shortcut".to_string() },
        Item::Leads { glyph: "monitor", to: || Page::Monitors, says: |_| "Arrangement, resolution and scale".to_string() },
        Item::Leads { glyph: "manufacturing", to: || Page::AllOptions, says: |_| "Search all Hyprland settings".to_string() },
    ],
}];

pub(super) const WINDOW_LOOKS: &[Section] = &[
    Section {
        title: "Blur",
        items: &[
            switch("Enabled", knob("blurEnabled"), false).noted("Behind translucent windows. Turns itself off on battery"),
            switch("Popups", knob("blurPopups"), false).needs(knob("blurEnabled"), false),
            switch("Input methods", knob("blurInputMethods"), false).needs(knob("blurEnabled"), false),
            switch("Special workspace", knob("blurSpecialWs"), false).needs(knob("blurEnabled"), false),
            switch("X-ray", knob("blurXray"), false)
                .noted("Blurs only what is directly beneath. Cheaper, and less true")
                .needs(knob("blurEnabled"), false),
            stepper("Size", knob("blurSize"), 5., (1., 15., 1.), "").needs(knob("blurEnabled"), false),
            stepper("Passes", knob("blurPasses"), 2., (1., 6., 1.), "")
                .noted("More passes smooth the blur and use more GPU time")
                .needs(knob("blurEnabled"), false),
        ],
    },
    Section {
        title: "Shadows",
        items: &[
            switch("Enabled", knob("shadowEnabled"), false),
            stepper("Range", knob("shadowRange"), 15., (0., 40., 1.), "px").needs(knob("shadowEnabled"), false),
            stepper("Falloff", knob("shadowRenderPower"), 4., (1., 4., 1.), "").needs(knob("shadowEnabled"), false),
        ],
    },
    Section {
        title: "Windows",
        items: &[
            stepper("Corner rounding", knob("windowRounding"), 15., (0., 30., 1.), "px"),
            scaled("Opacity", knob("windowOpacity"), 1., (50., 100., 1.), 100., "%").noted("Applies when the compositor reloads"),
            stepper("Border", knob("windowBorderSize"), 2., (0., 10., 1.), "px"),
        ],
    },
];

pub(super) const GAPS: &[Section] = &[Section {
    title: "",
    items: &[
        stepper("Between windows", knob("windowGapsIn"), 5., (0., 50., 1.), "px"),
        stepper("At the screen's edges", knob("windowGapsOut"), 10., (0., 50., 1.), "px"),
        stepper("At the edges, with one window", knob("singleWindowGapsOut"), 20., (0., 60., 1.), "px")
            .noted("Applies when the compositor reloads"),
        stepper("Between workspaces", knob("workspaceGaps"), 20., (0., 100., 1.), "px").noted("Visible when switching workspaces"),
    ],
}];

pub(super) const INPUT: &[Section] = &[
    Section {
        title: "Touchpad",
        items: &[
            switch("Off while typing", knob("touchpadDisableTyping"), true),
            scaled("Scroll speed", knob("touchpadScrollFactor"), 0.3, (5., 100., 5.), 100., "%"),
        ],
    },
    Section {
        title: "Gestures",
        items: &[
            stepper("Fingers", knob("gestureFingers"), 3., (3., 5., 1.), "")
                .noted("For the special workspace and window gestures. Applies on reload"),
            stepper("Fingers to change workspace", knob("workspaceSwipeFingers"), 4., (3., 5., 1.), "").noted("Applies on reload"),
            stepper("Fingers to sleep", knob("gestureFingersMore"), 4., (3., 5., 1.), "").noted("A swipe down. Applies on reload"),
            text("Sleep gesture runs", knob("sleepGestureCmd"), "systemctl suspend"),
        ],
    },
    Section {
        title: "Volume keys",
        items: &[
            stepper("Step", knob("volumeStep"), 10., (1., 25., 1.), "%").noted("Applies on reload"),
            stepper("Limit", knob("volumeMax"), 100., (100., 150., 10.), "%"),
        ],
    },
    Section {
        title: "Cursor",
        items: &[text("Theme", knob("cursorTheme"), "Adwaita"), stepper("Size", knob("cursorSize"), 24., (16., 48., 4.), "px")],
    },
];

pub(super) const LAUNCHED_APPS: &[Section] = &[Section {
    title: "Apps opened by shortcuts and gestures after reload",
    items: &[
        text("Terminal", knob("terminal"), "kitty"),
        text("Browser", knob("browser"), "firefox"),
        text("Editor", knob("editor"), "code"),
        text("File manager", knob("fileExplorer"), "thunar"),
        text("Audio mixer", knob("audioSettings"), "pavucontrol"),
    ],
}];

const fn key(label: &'static str, name: &'static str) -> Item {
    text(label, knob(name), "SUPER + T")
}

pub(super) const KEYS: &[Section] = &[
    Section {
        title: "Workspaces",
        items: &[
            key("Go to workspace", "kbGoToWs"),
            key("Go to workspace group", "kbGoToWsGroup"),
            key("Move window to workspace", "kbMoveWinToWs"),
            key("Move window to workspace group", "kbMoveWinToWsGroup"),
            key("Next workspace", "kbNextWs"),
            key("Previous workspace", "kbPrevWs"),
        ],
    },
    Section {
        title: "Windows",
        items: &[
            key("Move", "kbMoveWindow"),
            key("Resize", "kbResizeWindow"),
            key("Close", "kbCloseWindow"),
            key("Fullscreen", "kbWindowFullscreen"),
            key("Fullscreen with borders", "kbWindowBorderedFullscreen"),
            key("Float", "kbToggleWindowFloating"),
            key("Pin", "kbPinWindow"),
            key("Picture in picture", "kbWindowPip"),
        ],
    },
    Section {
        title: "Window groups",
        items: &[
            key("Group", "kbToggleGroup"),
            key("Ungroup", "kbUngroup"),
            key("Next in group", "kbWindowGroupCycleNext"),
            key("Previous in group", "kbWindowGroupCyclePrev"),
        ],
    },
    Section {
        title: "Special workspaces",
        items: &[
            key("Special workspace", "kbSpecialWs"),
            key("System monitor", "kbSystemMonitorWs"),
            key("Music", "kbMusicWs"),
            key("Communication", "kbCommunicationWs"),
            key("To do", "kbTodoWs"),
        ],
    },
    Section {
        title: "Apps",
        items: &[
            key("Terminal", "kbTerminal"),
            key("Browser", "kbBrowser"),
            key("Editor", "kbEditor"),
            key("File manager", "kbFileExplorer"),
        ],
    },
    Section {
        title: "Shell",
        items: &[
            key("Session menu", "kbSession"),
            key("Sidebar", "kbShowSidebar"),
            key("Panels", "kbShowPanels"),
            key("Clear notifications", "kbClearNotifs"),
            key("Lock", "kbLock"),
            key("Restore the lock screen", "kbRestoreLock"),
        ],
    },
];
