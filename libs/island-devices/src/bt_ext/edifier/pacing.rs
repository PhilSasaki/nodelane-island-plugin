//! 只在已订阅的通道上处理入仓线索。静止时没有查询期限和轮询任务。
use super::protocol::Status;
use std::time::{Duration, Instant};

const GAP: Duration = Duration::from_millis(220);
const WINDOW: Duration = Duration::from_millis(1500);
const COOLDOWN: Duration = Duration::from_secs(8);
const MAX_READS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    Notification,
    DuringQuery,
}

struct Burst {
    next: Instant,
    expires: Instant,
    left: u8,
    case_edge: bool,
}

#[derive(Default)]
pub(super) struct Pacing {
    peer: u8,
    flag: Option<u8>,
    last_trigger: Option<Instant>,
    burst: Option<Burst>,
}

impl Pacing {
    pub(super) fn observe(&mut self, now: Instant, state: Status, origin: Origin) {
        // 三份实机回复中，缺仓时标志为 3，有仓时为 2。1/2 仅作可能上线的提示。
        // peer 来自原始状态字段，单侧百分比为 0 或坏值不能冒充耳机离线。
        let online = self.flag == Some(3) && matches!(state.flag, Some(1 | 2));
        let single = self.peer == 3 && matches!(state.peer, 1 | 2);
        self.peer = state.peer;
        if state.flag.is_some() {
            self.flag = state.flag;
        }
        if state.parts.case.is_some() {
            self.burst = None;
            self.last_trigger = Some(now);
            return;
        }
        if let Some(burst) = &self.burst {
            let reversed = if burst.case_edge {
                state.flag == Some(3)
            } else {
                state.peer == 3
            };
            if reversed || now >= burst.expires {
                self.burst = None;
            }
        }
        // 查询回包也走通知回调。只更新观察基线，绝不让回复启动下一轮。
        if origin == Origin::Notification
            && (online || single)
            && self
                .last_trigger
                .is_none_or(|last| now.saturating_duration_since(last) >= COOLDOWN)
        {
            self.last_trigger = Some(now);
            self.burst = Some(Burst {
                next: now,
                expires: now + WINDOW,
                left: MAX_READS,
                case_edge: online,
            });
        }
    }

    pub(super) fn next(&self) -> Option<Instant> {
        self.burst.as_ref().map(|b| b.next)
    }

    pub(super) fn take_due(&mut self, now: Instant) -> bool {
        let Some(burst) = self.burst.as_mut() else {
            return false;
        };
        if now < burst.next {
            return false;
        }
        if now >= burst.expires {
            self.burst = None;
            return false;
        }
        burst.left -= 1;
        if burst.left == 0 {
            self.burst = None;
        }
        true
    }

    pub(super) fn answered(&mut self, now: Instant) {
        if let Some(burst) = &mut self.burst {
            burst.next = now + GAP;
            if burst.next >= burst.expires {
                self.burst = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Origin::*, *};
    use crate::model::{DeviceParts, PartBattery};

    fn sample(peer: u8, flag: u8) -> Status {
        let ear = Some(PartBattery {
            battery: 68,
            charging: None,
        });
        Status {
            peer,
            flag: Some(flag),
            parts: DeviceParts {
                left: ear,
                right: if peer == 3 { ear } else { None },
                case: None,
            },
        }
    }

    #[test]
    fn wearing_or_starting_with_one_bud_never_schedules_case_reads() {
        let now = Instant::now();
        for peer in [1, 2, 3] {
            let mut p = Pacing::default();
            p.observe(now, sample(peer, 3), DuringQuery);
            for n in 0..3600 {
                let mut report = sample(peer, 3);
                report.parts.right = None;
                p.observe(now + Duration::from_secs(n), report, Notification);
                assert_eq!(p.next(), None);
            }
        }
    }

    #[test]
    fn case_hint_reads_immediately_and_stops_after_three_attempts() {
        let mut p = Pacing::default();
        let start = Instant::now();
        p.observe(start, sample(3, 3), DuringQuery);
        p.observe(start, sample(3, 2), Notification);
        assert_eq!(p.next(), Some(start));
        let mut now = start;
        for i in 0..3 {
            assert!(p.take_due(now));
            now += Duration::from_millis(178);
            p.observe(now, sample(3, 2), DuringQuery);
            p.answered(now);
            p.observe(now, sample(3, 2), Notification);
            if i < 2 {
                assert!(!p.take_due(now));
            }
            now += GAP;
        }
        assert_eq!(p.next(), None);
        p.observe(now, sample(3, 1), Notification);
        assert_eq!(p.next(), None);
    }

    #[test]
    fn a_reply_never_triggers_and_reversals_expiry_and_cooldown_cancel_pending_reads() {
        let now = Instant::now();
        let mut p = Pacing::default();
        p.observe(now, sample(3, 3), DuringQuery);
        p.observe(now, sample(1, 2), DuringQuery);
        assert_eq!(p.next(), None);
        p.observe(now, sample(3, 3), Notification);
        p.observe(now, sample(1, 3), Notification);
        assert_eq!(p.next(), Some(now));
        p.observe(now, sample(3, 3), Notification);
        assert_eq!(p.next(), None);
        p.observe(now, sample(3, 1), Notification);
        assert_eq!(p.next(), None);
        let later = now + COOLDOWN;
        p.observe(later, sample(3, 3), Notification);
        p.observe(later, sample(3, 1), Notification);
        assert_eq!(p.next(), Some(later));
        assert!(!p.take_due(later + WINDOW));
        assert_eq!(p.next(), None);
    }
}
