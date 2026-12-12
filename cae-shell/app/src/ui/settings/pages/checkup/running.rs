//! Stream each fix into one transcript. The renderer needs a wakeup, not
//! one message per line, and only reads the last few lines until Copy log.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cae_core::checkup;
use futures::StreamExt;
use futures::channel::mpsc::{Sender, channel};
use gpui::{AppContext, Context, SharedString, Task};

use super::{Checkup, Staged};

const SHOWN_LINES: usize = 16;
const GIVE_UP_AFTER: Duration = Duration::from_secs(600);

pub(super) struct Running {
    pub what: SharedString,
    pub root: bool,
    pub ended: Option<i32>,
    process: Arc<Mutex<Process>>,
    timeout: Option<Task<()>>,
}

struct Process {
    pid: Option<u32>,
    stopped: bool,
    text: String,
    lines: usize,
    changed: Sender<()>,
}

impl Process {
    fn push(&mut self, line: &str) {
        if self.changed.is_closed() {
            return;
        }
        if self.lines > 0 {
            self.text.push('\n');
        }
        self.text.push_str(line);
        self.lines += 1;
        // A single sender has a reserved slot. A pending update covers
        // all further output until the page receives it.
        let _ = self.changed.try_send(());
    }

    fn tail(&self) -> Vec<String> {
        let mut lines: Vec<_> = self.text.rsplit('\n').take(self.lines.min(SHOWN_LINES)).map(str::to_owned).collect();
        lines.reverse();
        lines
    }
}

impl Running {
    pub fn start(staged: Staged, cx: &mut Context<Checkup>) -> Self {
        let (changed, mut heard) = channel(0);
        let process = Arc::new(Mutex::new(Process {
            pid: None, stopped: false, text: String::new(), lines: 0, changed,
        }));
        let worker = process.clone();
        let fix = staged.fix;
        let root = fix.root;
        let result = cx.background_spawn(async move {
            let code = checkup::run(&fix, |pid| {
                let mut state = worker.lock().unwrap();
                state.pid = Some(pid);
                if state.stopped {
                    drop(state);
                    checkup::stop(pid);
                }
            }, |line| worker.lock().unwrap().push(line));
            let mut state = worker.lock().unwrap();
            state.pid = None;
            state.changed.close_channel();
            code
        });
        cx.spawn(async move |page, cx| {
            while heard.next().await.is_some() {
                if page.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let code = result.await;
            let _ = page.update(cx, |page, cx| {
                if let Some(running) = &mut page.running {
                    running.timeout = None;
                    running.ended = Some(code);
                }
                page.scan(cx);
            });
        }).detach();

        // Dropping the task cancels this fix's deadline before another starts.
        let timeout = cx.spawn(async move |page, cx| {
            cx.background_executor().timer(GIVE_UP_AFTER).await;
            let _ = page.update(cx, |page, cx| page.stop(cx));
        });
        Self { what: staged.what, root, ended: None, process, timeout: Some(timeout) }
    }

    pub fn stop(&self, cx: &mut Context<Checkup>) {
        let mut state = self.process.lock().unwrap();
        if self.ended.is_some() || state.stopped {
            return;
        }
        state.stopped = true;
        if let Some(pid) = state.pid {
            cx.background_spawn(async move { checkup::stop(pid) }).detach();
        }
        cx.notify();
    }

    pub fn text(&self) -> String {
        self.process.lock().unwrap().text.clone()
    }

    pub fn tail(&self) -> (bool, usize, Vec<String>) {
        let state = self.process.lock().unwrap();
        (state.stopped, state.lines.saturating_sub(SHOWN_LINES), state.tail())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pending_wakeup_retains_the_full_log_and_shows_only_its_tail() {
        let (changed, mut heard) = channel(0);
        let mut process = Process { pid: None, stopped: false, text: String::new(), lines: 0, changed };
        assert!(process.tail().is_empty());
        let mut lines = vec![String::new()];
        lines.extend((0..100_000).map(|i| format!("line {i}")));
        lines.push(String::new());
        for line in &lines {
            process.push(line);
        }
        assert_eq!(process.text, lines.join("\n"));
        assert_eq!(process.tail(), lines[lines.len() - SHOWN_LINES..]);
        heard.try_recv().unwrap();
        assert!(heard.try_recv().is_err());
        process.push("last");
        heard.try_recv().unwrap();
        assert_eq!(process.tail().last().unwrap(), "last");
    }
}
