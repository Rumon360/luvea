//! Queues and when they run. No clocks or downloads here, only the rules.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QueueId(pub i64);

/// The queue that is always there.
pub const MAIN: QueueId = QueueId(1);

/// Without a stop time, a start that was missed by this long is skipped.
const LATE: u32 = 60;
const DAY: u32 = 24 * 60;

/// What to do once a queue has nothing left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Then {
    #[default]
    Nothing,
    Sleep,
    ShutDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// Minutes after midnight.
    pub start: u32,
    /// At or before `start` means the next day.
    pub stop: Option<u32>,
    /// Monday first.
    pub days: [bool; 7],
}

/// What the user decides about a queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub name: String,
    /// Downloads at once.
    pub parallel: u8,
    pub schedule: Option<Schedule>,
    pub then: Then,
}

impl Plan {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            parallel: 3,
            schedule: None,
            then: Then::Nothing,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    #[serde(skip, default = "unsaved")]
    pub id: QueueId,
    pub plan: Plan,
    pub running: bool,
    /// Something was downloaded since it was started.
    pub(crate) worked: bool,
    /// The day whose start time has been dealt with.
    pub(crate) handled: Option<i64>,
    pub(crate) stop_at: Option<Local>,
}

fn unsaved() -> QueueId {
    QueueId(0)
}

/// Local date and time, to the minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Local {
    /// Days since 1 January 1970.
    pub day: i64,
    pub minute: u32,
}

impl Local {
    /// Monday is 0.
    fn weekday(day: i64) -> usize {
        // 1970 began on a Thursday.
        (day + 3).rem_euclid(7) as usize
    }
}

impl Schedule {
    /// The day whose run includes this moment.
    fn current(&self, now: Local) -> Option<i64> {
        let length = match self.stop {
            Some(stop) if stop > self.start => stop - self.start,
            Some(stop) => DAY - self.start + stop,
            None => LATE,
        };
        // A run that began yesterday can go on past midnight.
        [now.day, now.day - 1].into_iter().find(|day| {
            let since =
                (now.day - day) * i64::from(DAY) + i64::from(now.minute) - i64::from(self.start);
            self.days[Local::weekday(*day)] && (0..i64::from(length)).contains(&since)
        })
    }

    /// The first stop time after this moment.
    fn next_stop(&self, now: Local) -> Option<Local> {
        self.stop.map(|minute| Local {
            day: now.day + i64::from(minute <= now.minute),
            minute,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Due {
    Start,
    Stop,
}

impl Queue {
    pub(crate) fn new(plan: Plan) -> Self {
        Self {
            id: unsaved(),
            plan,
            running: false,
            worked: false,
            handled: None,
            stop_at: None,
        }
    }

    /// Whether the clock matters to it at all.
    pub(crate) fn watches_clock(&self) -> bool {
        self.plan.schedule.is_some() || self.stop_at.is_some()
    }

    pub(crate) fn started(&mut self, now: Local) {
        self.running = true;
        self.worked = false;
        self.stop_at = self.plan.schedule.and_then(|s| s.next_stop(now));
        // Started by hand during its own hours: that was today's run.
        self.handled = self
            .plan
            .schedule
            .and_then(|s| s.current(now))
            .or(self.handled);
    }

    pub(crate) fn stopped(&mut self) {
        self.running = false;
        self.stop_at = None;
    }

    pub(crate) fn change_plan(&mut self, plan: Plan, now: Local) {
        if plan.schedule != self.plan.schedule {
            // A stop time says how long it is worth starting late. Without
            // one, a start time just passed means the next day.
            self.handled = (plan.schedule)
                .filter(|s| s.stop.is_none())
                .and_then(|s| s.current(now));
            self.stop_at = (plan.schedule)
                .filter(|_| self.running)
                .and_then(|s| s.next_stop(now));
        }
        self.plan = plan;
    }

    pub(crate) fn due(&self, now: Local) -> Option<Due> {
        if self.running {
            return self.stop_at.is_some_and(|t| now >= t).then_some(Due::Stop);
        }
        let day = self.plan.schedule?.current(now)?;
        (self.handled != Some(day)).then_some(Due::Start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday 5 January 1970, plus some days.
    fn at(day: i64, hour: u32, minute: u32) -> Local {
        Local {
            day: 4 + day,
            minute: hour * 60 + minute,
        }
    }

    fn queue(start: u32, stop: Option<u32>, days: [bool; 7]) -> Queue {
        let mut plan = Plan::new("Night");
        plan.schedule = Some(Schedule { start, stop, days });
        Queue::new(plan)
    }

    #[test]
    fn runs_once_in_its_hours() {
        let mut q = queue(60, Some(7 * 60), [true; 7]);
        assert_eq!(q.due(at(0, 0, 59)), None);
        // The PC slept through the start.
        assert_eq!(q.due(at(0, 3, 0)), Some(Due::Start));
        q.started(at(0, 3, 0));
        assert_eq!(q.due(at(0, 6, 59)), None);
        assert_eq!(q.due(at(0, 7, 0)), Some(Due::Stop));
        q.stopped();
        assert_eq!(q.due(at(0, 7, 0)), None);
        assert_eq!(q.due(at(1, 1, 0)), Some(Due::Start));
    }

    #[test]
    fn stopping_by_hand_lasts_until_the_next_run() {
        let mut q = queue(60, Some(7 * 60), [true; 7]);
        q.started(at(0, 1, 0));
        q.stopped();
        assert_eq!(q.due(at(0, 2, 0)), None);
        assert_eq!(q.due(at(1, 1, 5)), Some(Due::Start));
    }

    #[test]
    fn a_run_past_midnight_belongs_to_the_day_it_began() {
        let mut only_monday = [false; 7];
        only_monday[0] = true;
        let mut q = queue(23 * 60, Some(6 * 60), only_monday);
        assert_eq!(q.due(at(0, 1, 0)), None);
        assert_eq!(q.due(at(1, 2, 0)), Some(Due::Start));
        q.started(at(0, 23, 0));
        assert_eq!(q.stop_at, Some(at(1, 6, 0)));
        assert_eq!(q.due(at(1, 23, 30)), Some(Due::Stop));
        q.stopped();
        assert_eq!(q.due(at(1, 23, 30)), None);
        assert_eq!(q.due(at(7, 23, 30)), Some(Due::Start));
    }

    #[test]
    fn without_a_stop_time_a_late_start_is_skipped() {
        let q = queue(60, None, [true; 7]);
        assert_eq!(q.due(at(0, 1, 59)), Some(Due::Start));
        assert_eq!(q.due(at(0, 2, 0)), None);
    }

    #[test]
    fn a_start_time_just_passed_means_tomorrow() {
        let mut q = Queue::new(Plan::new("Main"));
        let plan = queue(9 * 60, None, [true; 7]).plan;
        q.change_plan(plan.clone(), at(0, 9, 30));
        assert_eq!(q.due(at(0, 9, 31)), None);
        assert_eq!(q.due(at(1, 9, 0)), Some(Due::Start));
        // Renaming changes nothing about the time.
        q.change_plan(
            Plan {
                name: "Work".into(),
                ..plan
            },
            at(1, 9, 0),
        );
        assert_eq!(q.due(at(1, 9, 0)), Some(Due::Start));
    }

    #[test]
    fn started_by_hand_it_still_stops_on_time() {
        let mut q = queue(60, Some(7 * 60), [true; 7]);
        q.started(at(0, 12, 0));
        assert_eq!(q.due(at(0, 23, 0)), None);
        assert_eq!(q.due(at(1, 7, 1)), Some(Due::Stop));
    }
}
