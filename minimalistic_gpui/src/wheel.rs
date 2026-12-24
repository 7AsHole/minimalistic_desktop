use crate::service::Command;
use gpui::{px, ScrollEvent};
use std::{
    sync::mpsc::Sender,
    time::{Duration, Instant},
};

// Keep fractional trackpad motion across redraws, but never transfer it to another control.
#[derive(Default)]
pub struct Wheel {
    target: String,
    last: Option<Instant>,
    remainder: f32,
}

impl Wheel {
    fn accumulate(&mut self, target: &str, amount: f32, now: Instant) -> i32 {
        if self.target != target
            || self
                .last
                .is_none_or(|t| now.duration_since(t) > Duration::from_millis(350))
        {
            self.target.clear();
            self.target.push_str(target);
            self.remainder = 0.;
        }
        self.last = Some(now);
        self.remainder += amount;
        let steps = self.remainder.trunc();
        self.remainder -= steps;
        steps as i32
    }
    pub fn steps(&mut self, target: &str, e: &ScrollEvent) -> i32 {
        let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
        if dy == 0. {
            return 0;
        }
        let amount = if e.delta.precise() {
            dy / 36.
        } else {
            dy.signum()
        };
        self.accumulate(target, amount, Instant::now()).clamp(-8, 8)
    }
    pub fn volume(&mut self, key: &str, e: &ScrollEvent, tx: &Sender<Command>) {
        let delta = self.steps(key, e) * 2;
        if delta != 0 {
            let _ = tx.send(Command::Adjust(key.to_owned(), delta));
        }
    }
}
pub fn shifted(value: u32, delta: i32) -> u32 {
    value.saturating_add_signed(delta).min(100)
}
pub fn seek_position(position: u64, length: u64, steps: i32) -> u64 {
    position
        .saturating_add_signed(i64::from(steps) * 5)
        .min(length)
}
#[test]
fn wheel_ranges_and_fractional_scroll() {
    let mut wheel = Wheel::default();
    let now = Instant::now();
    assert_eq!(wheel.accumulate("app", 0.7, now), 0);
    assert_eq!(wheel.accumulate("app", 0.7, now), 1);
    assert_eq!(wheel.accumulate("light", 0.7, now), 0);
    assert_eq!(
        wheel.accumulate("light", 0.7, now + Duration::from_secs(1)),
        0
    );
    assert_eq!(shifted(99, 2), 100);
    assert_eq!(shifted(2, -5), 0);
    assert_eq!(seek_position(2, 180, -1), 0);
    assert_eq!(seek_position(179, 180, 1), 180);
    assert_eq!(seek_position(50, 180, -2), 40);
}

#[test]
fn wheel_events_choose_one_volume_channel() {
    use gpui::{point, ScrollDelta};
    let event = |y| ScrollEvent {
        delta: ScrollDelta::Lines(point(0., y)),
        ..Default::default()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut w = Wheel::default();
    w.volume("player.exe", &event(3.), &tx);
    w.volume("", &event(-3.), &tx);
    w.volume("ignored.exe", &event(0.), &tx);
    assert!(matches!(rx.try_recv(),Ok(Command::Adjust(key,2)) if key=="player.exe"));
    assert!(matches!(rx.try_recv(),Ok(Command::Adjust(key,-2)) if key.is_empty()));
    assert!(rx.try_recv().is_err());
}
