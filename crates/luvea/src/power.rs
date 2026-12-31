//! Sleeping or shutting down after a queue, with time to say no.

use crate::platform;
use gpui_kit::{App, AppContext as _, Context, Task};
use luvea_engine::Then;
use std::time::Duration;

pub const SECONDS: u8 = 60;

#[derive(Default)]
pub struct Power {
    /// Asked for by a finished queue, once nothing else downloads.
    wanted: Option<Then>,
    counting: Option<(Then, u8)>,
    _timer: Option<Task<()>>,
}

impl Power {
    pub fn want(&mut self, then: Then) {
        if then != Then::Nothing {
            self.wanted = Some(then);
        }
    }

    /// What will happen, and in how many seconds.
    pub fn counting(&self) -> Option<(Then, u8)> {
        self.counting
    }

    /// Starts or holds the countdown. True when it has just started.
    pub fn downloads_changed(&mut self, any_active: bool, cx: &mut Context<Self>) -> bool {
        if any_active {
            if let Some((then, _)) = self.counting.take() {
                self.wanted = Some(then);
                self._timer = None;
                cx.notify();
            }
            return false;
        }
        let Some(then) = self.wanted.take() else {
            return false;
        };
        self.counting = Some((then, SECONDS));
        self._timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let more = this.update(cx, |this, cx| this.tick(cx));
                if !more.unwrap_or(false) {
                    break;
                }
            }
        }));
        cx.notify();
        true
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((_, left)) = &mut self.counting else {
            return false;
        };
        *left -= 1;
        let more = *left > 0;
        cx.notify();
        if !more {
            self.now(cx);
        }
        more
    }

    pub fn now(&mut self, cx: &mut Context<Self>) {
        let Some((then, _)) = self.counting.take() else {
            return;
        };
        cx.notify();
        cx.background_spawn(async move {
            let done = match then {
                Then::Nothing => Ok(()),
                Then::Sleep => platform::sleep(),
                Then::ShutDown => platform::shut_down(),
            };
            if let Err(e) = done {
                tracing::error!("{then:?} failed: {e:#}");
            }
        })
        .detach();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.wanted = None;
        self._timer = None;
        if self.counting.take().is_some() {
            cx.notify();
        }
    }
}

pub fn cancel(cx: &mut App) {
    let power = cx.global::<crate::app::Luvea>().power.clone();
    power.update(cx, Power::cancel);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn waits_for_other_downloads(cx: &mut TestAppContext) {
        let power = cx.new(|_| Power::default());
        let step = |active, cx: &mut TestAppContext| {
            power.update(cx, |p, cx| p.downloads_changed(active, cx))
        };
        assert!(!step(false, cx), "nobody asked");
        power.update(cx, |p, _| p.want(Then::Nothing));
        assert!(!step(false, cx));
        power.update(cx, |p, _| p.want(Then::Sleep));
        assert!(!step(true, cx));
        assert!(step(false, cx));
        power.read_with(cx, |p, _| {
            assert_eq!(p.counting(), Some((Then::Sleep, SECONDS)));
        });
        // A new download holds it until that one is done too.
        assert!(!step(true, cx));
        power.read_with(cx, |p, _| assert_eq!(p.counting(), None));
        assert!(step(false, cx));
        power.update(cx, Power::cancel);
        assert!(!step(false, cx), "cancelled for good");
    }
}
