//! Volume and the microphone: a level to drag, and which device it is the
//! level of. The two panels are the same panel about different ends of the
//! same wire.

use std::time::Duration;

use cae_core::{services, system, volume};
use gpui::{AppContext, Context, IntoElement, Render, Window, prelude::*};

use super::pieces::{caption, column, detail, entry, headline, list, wide};
use crate::feeds::Feeds;
use crate::ui::rsx;
use crate::ui::slider::{Slide, slider};

#[derive(Clone, Copy, PartialEq)]
pub enum End {
    Output,
    Input,
}

impl End {
    fn level(self, system: &system::Snapshot) -> Option<volume::Volume> {
        match self {
            End::Output => system.volume.clone(),
            End::Input => system.microphone.clone(),
        }
    }
}

pub struct Audio {
    end: End,
    level: Option<volume::Volume>,
    /// The devices at this end. Asked for when the panel opens rather than
    /// kept: it costs a process, and is only worth having while looked at.
    nodes: Vec<services::AudioNode>,
    slide: Slide,
    reading: Option<gpui::Task<()>>,
}

impl Audio {
    pub fn new(end: End, feeds: &Feeds, cx: &mut Context<Self>) -> Audio {
        let level = crate::ui::watch_value(cx, &feeds.system, move |feed| end.level(&feed.value), |audio| &mut audio.level);
        let mut audio = Audio { end, level, nodes: Vec::new(), slide: Slide::default(), reading: None };
        audio.look(Duration::ZERO, cx);
        audio
    }

    fn look(&mut self, after: Duration, cx: &mut Context<Self>) {
        let end = self.end;
        let nodes = move || if end == End::Output { services::sinks() } else { services::sources() };
        self.reading = Some(super::read_after(cx, after, nodes, |audio, nodes| {
            if audio.nodes == nodes {
                return false;
            }
            audio.nodes = nodes;
            true
        }));
    }

    fn choose(&mut self, name: String, cx: &mut Context<Self>) {
        let kind = if self.end == End::Output { "sink" } else { "source" };
        cx.background_spawn(async move { services::set_default_node(kind, &name) }).detach();
        self.look(Duration::from_millis(400), cx);
    }
}

impl Render for Audio {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let output = self.end == End::Output;
        let Some(level) = &self.level else {
            return rsx! { <div base={column()}>{headline(if output { "No output" } else { "No microphone" })}</div> };
        };

        let saying = self.slide.showing(level.level);
        let title = match (output, level.muted) {
            (true, true) => "Muted".to_string(),
            (true, false) => format!("Volume {saying}%"),
            (false, true) => "Microphone muted".to_string(),
            (false, false) => format!("Microphone {saying}%"),
        };
        let set = move |value| {
            if output { volume::set(value, 100) } else { volume::set_microphone(value) }
        };

        rsx! {
            <div base={column()}>
                {headline(title)}
                {slider(&self.slide, level.level, (0, 100), set)}
                {caption(if output { "Output device" } else { "Input device" })}
                <div base={list()} id="nodes" class="overflow-y-scroll">
                    {for (index, node) in self.nodes.iter().enumerate() {
                        <div
                            base={entry(if output { "speaker" } else { "mic" }, node.description.clone(), node.default)}
                            id={("node", index)}
                            onClick={cx.listener({
                                let name = node.name.clone();
                                move |audio, _, _, cx| audio.choose(name.clone(), cx)
                            })}
                        />
                    }}
                </div>
                {detail(format!("Click the icon to {}", if level.muted { "unmute" } else { "mute" }))}
                {...output.then(|| rsx! {
                    <div base={wide("settings", "Open settings")} id="settings" onClick={|_, _, cx| super::open_settings("audio", cx)} />
                })}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::replace_if_changed;

    #[test]
    fn only_the_shown_end_follows_mute_and_device_changes() {
        let mut sample = system::Snapshot {
            volume: Some(volume::Volume { level: 78, muted: false }),
            ..Default::default()
        };
        let mut output = End::Output.level(&sample);
        let mut input = End::Input.level(&sample);
        sample.microphone = Some(volume::Volume { level: 35, muted: true });
        assert!(!replace_if_changed(&mut output, End::Output.level(&sample)));
        assert!(replace_if_changed(&mut input, End::Input.level(&sample)));
        sample.volume.as_mut().unwrap().muted = true;
        assert!(replace_if_changed(&mut output, End::Output.level(&sample)));
        assert!(output.unwrap().muted);
        sample.microphone = None;
        assert!(replace_if_changed(&mut input, End::Input.level(&sample)));
        assert!(input.is_none());
    }
}
