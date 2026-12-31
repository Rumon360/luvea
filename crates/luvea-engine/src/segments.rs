//! Which bytes are done, which are being fetched, and by whom.
//!
//! Pure logic with no I/O, so it can be tested exhaustively.

use serde::{Deserialize, Serialize};

/// A segment with less than this left is never split.
pub const MIN_SPLIT: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub start: u64,
    /// Next byte to receive. Bytes before this may still be in memory.
    pub pos: u64,
    /// Everything before this has been handed to the file.
    pub flushed: u64,
    /// One past the last byte.
    pub end: u64,
    /// A connection is working on it.
    pub active: bool,
}

impl Segment {
    fn left(&self) -> u64 {
        self.end - self.pos
    }
}

/// A segment as stored on disk: everything in `start..done` is in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSegment {
    pub start: u64,
    pub done: u64,
    pub end: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claim {
    pub id: usize,
    pub start: u64,
    pub pos: u64,
    pub end: u64,
}

#[derive(Debug, Clone)]
pub struct SegmentMap {
    /// Indexes are stable: segments are added but never removed.
    segments: Vec<Segment>,
}

impl SegmentMap {
    pub fn new(total: u64) -> Self {
        Self {
            segments: vec![Segment {
                start: 0,
                pos: 0,
                flushed: 0,
                end: total,
                active: false,
            }],
        }
    }

    /// Rebuilds a map from saved positions. Returns `None` unless they cover
    /// `0..total` exactly, because anything else would leave a hole.
    pub fn restore(total: u64, saved: &[SavedSegment]) -> Option<Self> {
        let mut sorted = saved.to_vec();
        sorted.sort_by_key(|s| (s.start, s.end));
        let mut next = 0;
        for s in &sorted {
            if s.start != next || s.done < s.start || s.done > s.end {
                return None;
            }
            next = s.end;
        }
        if next != total || sorted.is_empty() {
            return None;
        }
        // Joining finished neighbours keeps the list short over many resumes.
        let mut segments: Vec<Segment> = Vec::new();
        for s in sorted {
            match segments.last_mut() {
                Some(last) if last.flushed == last.end => {
                    last.pos = s.done;
                    last.flushed = s.done;
                    last.end = s.end;
                }
                _ => segments.push(Segment {
                    start: s.start,
                    pos: s.done,
                    flushed: s.done,
                    end: s.end,
                    active: false,
                }),
            }
        }
        Some(Self { segments })
    }

    /// Finds work for a free connection: an unowned remainder if there is one,
    /// otherwise the second half of the largest segment in progress.
    pub fn claim(&mut self) -> Option<Claim> {
        if let Some(id) = self.largest(|s| !s.active && s.left() > 0) {
            self.segments[id].active = true;
            return Some(self.describe(id));
        }
        let id = self.largest(|s| s.active && s.left() >= MIN_SPLIT)?;
        let victim = &mut self.segments[id];
        let middle = victim.pos + victim.left() / 2;
        let end = std::mem::replace(&mut victim.end, middle);
        self.segments.push(Segment {
            start: middle,
            pos: middle,
            flushed: middle,
            end,
            active: true,
        });
        Some(self.describe(self.segments.len() - 1))
    }

    /// Whether `claim` would return something.
    pub fn has_work(&self) -> bool {
        self.segments
            .iter()
            .any(|s| (!s.active && s.left() > 0) || (s.active && s.left() >= MIN_SPLIT))
    }

    /// Records `len` received bytes and returns how many belong to this
    /// segment. The rest now belongs to whoever split it.
    pub fn advance(&mut self, id: usize, len: u64) -> u64 {
        let s = &mut self.segments[id];
        let accepted = len.min(s.left());
        s.pos += accepted;
        accepted
    }

    pub fn mark_flushed(&mut self, id: usize, upto: u64) {
        let s = &mut self.segments[id];
        debug_assert!(upto >= s.flushed && upto <= s.pos);
        s.flushed = upto;
    }

    /// Gives a segment back. Received but unwritten bytes are fetched again.
    pub fn release(&mut self, id: usize) {
        let s = &mut self.segments[id];
        s.pos = s.flushed;
        s.active = false;
    }

    /// The server ended a file of unknown size here.
    pub fn end_here(&mut self, id: usize) {
        let s = &mut self.segments[id];
        s.end = s.pos;
    }

    pub fn is_full(&self, id: usize) -> bool {
        let s = &self.segments[id];
        s.pos == s.end
    }

    pub fn end_of(&self, id: usize) -> u64 {
        self.segments[id].end
    }

    pub fn is_complete(&self) -> bool {
        self.segments.iter().all(|s| s.flushed == s.end)
    }

    pub fn received(&self) -> u64 {
        self.segments.iter().map(|s| s.pos - s.start).sum()
    }

    pub fn saved(&self) -> Vec<SavedSegment> {
        self.segments
            .iter()
            .map(|s| SavedSegment {
                start: s.start,
                done: s.flushed,
                end: s.end,
            })
            .collect()
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    fn largest(&self, want: impl Fn(&Segment) -> bool) -> Option<usize> {
        self.segments
            .iter()
            .enumerate()
            .filter(|(_, s)| want(s))
            // On a tie the earlier segment wins, which keeps output ordered.
            .max_by_key(|(i, s)| (s.left(), std::cmp::Reverse(*i)))
            .map(|(i, _)| i)
    }

    fn describe(&self, id: usize) -> Claim {
        let s = &self.segments[id];
        Claim {
            id,
            start: s.start,
            pos: s.pos,
            end: s.end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn first_claim_is_whole_file_then_halves() {
        let mut m = SegmentMap::new(100 * MB);
        let a = m.claim().unwrap();
        assert_eq!((a.pos, a.end), (0, 100 * MB));
        m.advance(a.id, 20 * MB);
        let b = m.claim().unwrap();
        assert_eq!((b.pos, b.end), (60 * MB, 100 * MB));
        assert_eq!(m.end_of(a.id), 60 * MB);
    }

    #[test]
    fn does_not_split_small_remainders() {
        let mut m = SegmentMap::new(MIN_SPLIT);
        let a = m.claim().unwrap();
        assert!(m.has_work());
        m.advance(a.id, 1);
        assert!(!m.has_work());
        assert_eq!(m.claim(), None);
    }

    #[test]
    fn advance_stops_at_a_moved_boundary() {
        let mut m = SegmentMap::new(4 * MB);
        let a = m.claim().unwrap();
        m.claim().unwrap();
        assert_eq!(m.advance(a.id, 3 * MB), 2 * MB);
        assert_eq!(m.advance(a.id, 1), 0);
    }

    #[test]
    fn release_rewinds_to_what_was_written() {
        let mut m = SegmentMap::new(MB);
        let a = m.claim().unwrap();
        m.advance(a.id, 1000);
        m.mark_flushed(a.id, 400);
        m.release(a.id);
        assert_eq!(m.claim().unwrap().pos, 400);
    }

    #[test]
    fn restore_rejects_gaps_overlaps_and_wrong_totals() {
        let s = |start, done, end| SavedSegment { start, done, end };
        assert!(SegmentMap::restore(10, &[s(0, 2, 5), s(5, 5, 10)]).is_some());
        assert!(SegmentMap::restore(10, &[s(0, 2, 4), s(5, 5, 10)]).is_none());
        assert!(SegmentMap::restore(10, &[s(0, 2, 6), s(5, 5, 10)]).is_none());
        assert!(SegmentMap::restore(11, &[s(0, 2, 10)]).is_none());
        assert!(SegmentMap::restore(10, &[s(0, 11, 10)]).is_none());
        assert!(SegmentMap::restore(10, &[]).is_none());
    }

    #[test]
    fn an_empty_file_is_complete() {
        let mut m = SegmentMap::new(0);
        assert!(m.is_complete());
        assert_eq!(m.claim(), None);
        assert!(SegmentMap::restore(0, &m.saved()).is_some());
    }

    proptest! {
        /// Runs random connections, failures and restarts against a fake file
        /// and checks that the result is always complete and correct.
        #[test]
        fn always_produces_a_complete_file(
            total in 0u64..(12 * MB),
            steps in prop::collection::vec((0u8..6, any::<u16>(), 1u64..(2 * MB)), 0..200),
        ) {
            let mut map = SegmentMap::new(total);
            let mut written = vec![false; total as usize];
            let mut open: Vec<usize> = Vec::new();

            let write = |map: &mut SegmentMap, written: &mut Vec<bool>, id: usize| {
                let s = map.segments()[id].clone();
                written[s.flushed as usize..s.pos as usize].fill(true);
                map.mark_flushed(id, s.pos);
            };

            for (op, pick, len) in steps {
                let chosen = (!open.is_empty()).then(|| pick as usize % open.len().max(1));
                match (op, chosen) {
                    (0, _) => if let Some(c) = map.claim() { open.push(c.id) },
                    (1 | 2, Some(i)) => { map.advance(open[i], len); }
                    (3, Some(i)) => write(&mut map, &mut written, open[i]),
                    (4, Some(i)) => map.release(open.swap_remove(i)),
                    (5, _) => {
                        // Crash: only flushed positions survive.
                        map = SegmentMap::restore(total, &map.saved()).expect("gapless");
                        open.clear();
                    }
                    _ => {}
                }
                prop_assert!(SegmentMap::restore(total, &map.saved()).is_some());
            }
            for id in open { map.release(id) }
            while let Some(c) = map.claim() {
                map.advance(c.id, u64::MAX);
                write(&mut map, &mut written, c.id);
            }
            prop_assert!(map.is_complete());
            prop_assert!(written.iter().all(|w| *w));
        }
    }
}
