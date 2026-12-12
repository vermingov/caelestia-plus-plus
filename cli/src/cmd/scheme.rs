//! Scheme picker commands. Listing reads files from disk. Setting a scheme
//! can also regenerate its palette and apply it to other applications.

use redcommon::json::Json;

use crate::scheme;

pub struct GetArgs {
    pub name: bool,
    pub flavour: bool,
    pub mode: bool,
    pub variant: bool,
}

pub struct ListArgs {
    pub names: bool,
    pub flavours: bool,
    pub modes: bool,
    pub variants: bool,
}

impl GetArgs {
    pub fn any(&self) -> bool {
        self.name || self.flavour || self.mode || self.variant
    }
}

impl ListArgs {
    pub fn any(&self) -> bool {
        self.names || self.flavours || self.modes || self.variants
    }

    fn count(&self) -> usize {
        [self.names, self.flavours, self.modes, self.variants]
            .iter()
            .filter(|on| **on)
            .count()
    }
}

pub fn get(args: &GetArgs) -> i32 {
    let Some(current) = scheme::current() else {
        eprintln!("caelestia: no scheme has been set yet");
        return 1;
    };
    // Printed in the order the fields are declared, not the order the flags
    // were given — the same as the Python CLI, whose callers split on lines.
    for (wanted, value) in [
        (args.name, &current.name),
        (args.flavour, &current.flavour),
        (args.mode, &current.mode),
        (args.variant, &current.variant),
    ] {
        if wanted {
            println!("{value}");
        }
    }
    0
}

pub fn list(args: &ListArgs) -> i32 {
    if !args.any() {
        return list_everything();
    }

    // With more than one list asked for, each gets a label so the output is
    // still readable; with one, it is a plain list callers can split.
    let labelled = args.count() > 1;
    let print = |label: &str, values: Vec<String>| {
        if labelled {
            println!("{label} {}", values.join(" "));
        } else {
            for value in values {
                println!("{value}");
            }
        }
    };
    if args.names {
        print("Names:", scheme::names());
    }
    if args.flavours || args.modes {
        let current = scheme::current();
        if args.flavours {
            print("Flavours:", current.as_ref().map(|c| scheme::flavours(&c.name)).unwrap_or_default());
        }
        if args.modes {
            print("Modes:", current.map(|c| scheme::modes(&c.name, &c.flavour)).unwrap_or_default());
        }
    }
    if args.variants {
        print("Variants:", scheme::VARIANTS.map(String::from).into());
    }
    0
}

/// Every scheme, flavour and colour as one JSON object. Falls back to the
/// Python CLI when a generated palette is not in the cache, because working
/// it out is that CLI's job.
fn list_everything() -> i32 {
    match scheme::all_colours() {
        Some(Json::Obj(map)) => {
            println!("{}", Json::Obj(map).dump());
            0
        }
        _ => crate::hand_over(&["scheme".to_string(), "list".to_string()]),
    }
}

pub struct SetArgs {
    pub name: Option<String>,
    pub flavour: Option<String>,
    pub mode: Option<String>,
    pub variant: Option<String>,
    pub random: bool,
    pub notify: bool,
}

impl SetArgs {
    pub fn any(&self) -> bool {
        self.random
            || self.name.is_some()
            || self.flavour.is_some()
            || self.mode.is_some()
            || self.variant.is_some()
    }
}

/// Changes the scheme and pushes the new colours out to everything themed.
pub fn set(args: &SetArgs) -> i32 {
    if !args.any() {
        println!("No args given. Use --name, --flavour, --mode, --variant or --random to set a scheme");
        return 0;
    }

    match crate::theme::change(|| selected(args)) {
        Ok(_) => 0,
        Err(e) => fail(&e, args.notify, "Unable to set scheme"),
    }
}

/// Publish only the final selection. The shell watches scheme.json.
fn selected(args: &SetArgs) -> Result<scheme::Scheme, String> {
    let (mut scheme, fresh) = scheme::Scheme::read_or_default()?;
    let changed = if args.random {
        scheme.set_random()?;
        true
    } else {
        scheme.select(
            args.name.as_deref(),
            args.flavour.as_deref(),
            args.mode.as_deref(),
            args.variant.as_deref(),
        )?
    };
    if changed {
        scheme.update_colours()?;
    } else if fresh {
        scheme.save()?;
    }
    Ok(scheme)
}

fn fail(message: &str, notify: bool, title: &str) -> i32 {
    eprintln!("caelestia: {message}");
    if notify {
        crate::proc::notify(&["-u", "critical", title, message]);
    }
    1
}
