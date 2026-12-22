//! Which picture comes next. Pure, apart from its file: the whole state is
//! kept in `data/wallpapers/playback.json`, so that a slideshow goes on where
//! it was after a restart.

use super::library::{ALL, key};
use crate::files::write;
use engine::log;
use engine::native::screens::Before;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What all screens show at a time: one picture for all of them, or one for
/// each, the primary screen's first.
pub type Step = Vec<PathBuf>;

const REMEMBERED: usize = 60;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playback {
    /// The collection chosen. Until there is one, the desktop is left alone.
    pub active: Option<String>,
    pub playing: bool,
    pub shuffle: bool,
    /// What is shown now.
    pub now: Step,
    /// Shown before, the latest last.
    past: Vec<Step>,
    /// Gone back from, to be shown again in turn.
    ahead: Vec<Step>,
    /// The rest of this round, shuffled.
    queue: Vec<PathBuf>,
    /// When the next one is due, in seconds since 1970.
    pub due: Option<u64>,
    /// A season's collection the user chose another one over.
    pub skipped: Option<String>,
    /// What Windows showed before TinkerCanvas did.
    pub before: Option<Before>,
}

impl Playback {
    pub fn open(file: &Path) -> Self {
        let Ok(bytes) = std::fs::read(file) else { return Self::default() };
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log!("wallpapers: {} not readable, starting over: {e}", file.display());
            Self::default()
        })
    }

    pub fn save(&self, file: &Path) {
        if let Err(e) = write(file, &serde_json::to_vec_pretty(self).unwrap_or_default()) {
            log!("wallpapers: playback not saved: {e}");
        }
    }

    pub fn active(&self) -> &str {
        self.active.as_deref().unwrap_or(ALL)
    }

    /// Another collection plays from now on.
    pub fn start_over(&mut self) {
        self.ahead.clear();
        self.queue.clear();
    }

    /// Shows something chosen by hand. The round goes on after it.
    pub fn show(&mut self, step: Step) {
        if step == self.now {
            return;
        }
        self.ahead.clear();
        let shown: HashSet<_> = step.iter().map(|p| key(p)).collect();
        self.queue.retain(|p| !shown.contains(&key(p)));
        self.change(step);
    }

    fn change(&mut self, step: Step) {
        let last = std::mem::replace(&mut self.now, step);
        if !last.is_empty() {
            self.past.push(last);
        }
        let over = self.past.len().saturating_sub(REMEMBERED);
        self.past.drain(..over);
    }

    /// Makes sure that the next step for `screens` is decided, so that it can
    /// be prepared. `random(n)` gives a number below `n`.
    pub fn settle(&mut self, members: &[PathBuf], screens: usize, random: impl FnMut(u32) -> u32) {
        let there: HashSet<_> = members.iter().map(|p| key(p)).collect();
        self.queue.retain(|p| there.contains(&key(p)));
        self.ahead.retain(|s| s.iter().all(|p| there.contains(&key(p))));
        if self.shuffle && self.queue.len() < screens.min(members.len()) {
            self.refill(members, random);
        }
    }

    /// Another round: everything once, in a new order, beginning with what
    /// was not seen lately.
    fn refill(&mut self, members: &[PathBuf], mut random: impl FnMut(u32) -> u32) {
        let mut fresh: Vec<PathBuf> = members.to_vec();
        for i in (1..fresh.len()).rev() {
            fresh.swap(i, random(i as u32 + 1) as usize);
        }
        let waiting: HashSet<_> = self.queue.iter().map(|p| key(p)).collect();
        fresh.retain(|p| !waiting.contains(&key(p)));
        let mut lately = HashSet::new();
        for p in self.now.iter().chain(self.past.iter().rev().flatten()) {
            if lately.len() >= (members.len() / 2).max(1) {
                break;
            }
            lately.insert(key(p));
        }
        let (seen, unseen): (Vec<_>, Vec<_>) = fresh.into_iter().partition(|p| lately.contains(&key(p)));
        self.queue.extend(unseen);
        self.queue.extend(seen);
    }

    /// What comes next, once it is settled.
    pub fn upcoming(&self, members: &[PathBuf], screens: usize) -> Step {
        if let Some(step) = self.ahead.last() {
            return step.clone();
        }
        let screens = screens.clamp(1, members.len().max(1));
        if self.shuffle {
            return self.queue.iter().take(screens).cloned().collect();
        }
        let last = self.now.last().and_then(|p| members.iter().position(|m| key(m) == key(p)));
        let from = last.map_or(0, |i| i + 1);
        (0..screens.min(members.len())).map(|i| members[(from + i) % members.len()].clone()).collect()
    }

    /// Goes on to the next step. `None` if there is nothing to show.
    pub fn next(&mut self, members: &[PathBuf], screens: usize, mut random: impl FnMut(u32) -> u32) -> Option<Step> {
        self.settle(members, screens, &mut random);
        let step = self.upcoming(members, screens);
        if step.is_empty() {
            return None;
        }
        if self.ahead.pop().is_none() && self.shuffle {
            self.queue.drain(..step.len());
        }
        self.change(step.clone());
        Some(step)
    }

    pub fn previous(&mut self) -> Option<Step> {
        let step = self.past.pop()?;
        let now = std::mem::replace(&mut self.now, step.clone());
        if !now.is_empty() {
            self.ahead.push(now);
        }
        Some(step)
    }

    /// Takes back the last step: one of its pictures could not be shown.
    pub fn undo(&mut self, path: &Path) {
        self.now = self.past.pop().unwrap_or_default();
        self.forget(path);
    }

    pub fn has_previous(&self) -> bool {
        !self.past.is_empty()
    }

    /// A picture that could not be shown does not count as seen.
    pub fn forget(&mut self, path: &Path) {
        let is = |p: &PathBuf| key(p) == key(path);
        self.queue.retain(|p| !is(p));
        self.past.retain(|s| !s.iter().any(is));
        self.ahead.retain(|s| !s.iter().any(is));
    }

    /// New pictures join the round at any place, so they are not last of all.
    pub fn welcome(&mut self, new: &[PathBuf], mut random: impl FnMut(u32) -> u32) {
        if self.shuffle && !self.queue.is_empty() {
            for p in new {
                let at = random(self.queue.len() as u32 + 1) as usize;
                self.queue.insert(at, p.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| format!("C:/p/{i}.jpg").into()).collect()
    }

    /// Repeatable, and good enough to shuffle with.
    fn dice() -> impl FnMut(u32) -> u32 {
        let mut s = 7u32;
        move |n| {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (s >> 16) % n
        }
    }

    #[test]
    fn in_order_it_goes_round_and_back() {
        let (m, mut r) = (members(3), dice());
        let mut p = Playback::default();
        let seen: Vec<_> = (0..4).map(|_| p.next(&m, 1, &mut r).unwrap()[0].clone()).collect();
        assert_eq!(seen, [m[0].clone(), m[1].clone(), m[2].clone(), m[0].clone()]);
        assert_eq!(p.previous().unwrap(), [m[2].clone()]);
        assert_eq!(p.previous().unwrap(), [m[1].clone()]);
        assert_eq!(p.next(&m, 1, &mut r).unwrap(), [m[2].clone()]);
        assert_eq!(p.next(&m, 1, &mut r).unwrap(), [m[0].clone()]);
        assert_eq!(p.next(&m, 1, &mut r).unwrap(), [m[1].clone()]);
        assert!(p.next(&[], 1, &mut r).is_none());
        assert!(Playback::default().previous().is_none());
    }

    #[test]
    fn shuffled_everything_is_seen_before_anything_returns() {
        let (m, mut r) = (members(10), dice());
        let mut p = Playback { shuffle: true, ..Default::default() };
        let mut seen = Vec::new();
        for _ in 0..200 {
            p.settle(&m, 1, &mut r);
            let expected = p.upcoming(&m, 1);
            assert_eq!(p.next(&m, 1, &mut r).unwrap(), expected, "what was prepared is what is shown");
            seen.push(expected[0].clone());
        }
        for round in seen.chunks(10) {
            assert_eq!(round.iter().collect::<HashSet<_>>().len(), 10);
        }
        for (i, p) in seen.iter().enumerate() {
            assert!(!seen[i + 1..].iter().take(5).any(|q| q == p), "{i} returned within five");
        }
        assert_ne!(seen[..10], seen[10..20]);
    }

    #[test]
    fn one_picture_is_enough() {
        let (m, mut r) = (members(1), dice());
        let mut p = Playback { shuffle: true, ..Default::default() };
        assert_eq!(p.next(&m, 2, &mut r).unwrap(), m);
        assert_eq!(p.next(&m, 2, &mut r).unwrap(), m);
    }

    #[test]
    fn each_screen_has_its_own() {
        let (m, mut r) = (members(5), dice());
        for shuffle in [false, true] {
            let mut p = Playback { shuffle, ..Default::default() };
            let a = p.next(&m, 2, &mut r).unwrap();
            let b = p.next(&m, 2, &mut r).unwrap();
            assert_eq!(a.iter().chain(&b).collect::<HashSet<_>>().len(), 4);
            assert_eq!(p.previous().unwrap(), a);
        }
    }

    #[test]
    fn what_leaves_is_not_shown_and_what_comes_is() {
        let (m, mut r) = (members(6), dice());
        let mut p = Playback { shuffle: true, ..Default::default() };
        p.next(&m, 1, &mut r);
        let fewer = &m[..3];
        for _ in 0..6 {
            assert!(fewer.contains(&p.next(fewer, 1, &mut r).unwrap()[0]));
        }
        p.next(fewer, 1, &mut r);
        let more = members(7);
        p.welcome(&more[3..], &mut r);
        let seen: HashSet<_> = (0..7).map(|_| p.next(&more, 1, &mut r).unwrap()[0].clone()).collect();
        assert!(more[3..].iter().all(|p| seen.contains(p)));
        p.forget(&more[6]);
        assert!(!p.queue.contains(&more[6]));
    }

    #[test]
    fn it_goes_on_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("tinkercanvas-playback-test-{}", std::process::id()));
        let file = dir.join("playback.json");
        let (m, mut r) = (members(8), dice());
        let mut p = Playback { shuffle: true, playing: true, due: Some(12), ..Default::default() };
        (0..3).for_each(|_| drop(p.next(&m, 1, &mut r)));
        p.save(&file);
        let mut q = Playback::open(&file);
        assert_eq!(p, q);
        assert_eq!(p.next(&m, 1, &mut r), q.next(&m, 1, &mut r));
        std::fs::write(&file, "nonsense").unwrap();
        assert_eq!(Playback::open(&file), Playback::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
