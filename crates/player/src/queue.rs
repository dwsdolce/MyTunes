//! The list that is being played, and Up Next. Up Next is a list of its own: it
//! holds only what the user puts there, and plays only when it is started.

use std::collections::{HashSet, VecDeque};

/// A place in a list. The same track can be there several times, so each place
/// has a number of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub track: String,
}

/// What to keep until the program starts again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    /// The track that was playing.
    pub current: Option<String>,
    /// It came from Up Next.
    pub from_up_next: bool,
    pub up_next: Vec<String>,
    /// What comes after it in the list that was playing.
    pub rest: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Queue {
    /// What was played from the same list, for going back.
    pub past: Vec<Item>,
    pub current: Option<Item>,
    /// A track to begin with again, because it wasn't played to its end.
    pub interrupted: Option<Item>,
    /// Up Next is playing. Tracks leave it as they start.
    pub from_up_next: bool,
    pub up_next: VecDeque<Item>,
    /// The rest of the list that is playing, if that isn't Up Next.
    rest: VecDeque<Item>,
    last: u64,
    /// Goes up with every change.
    pub version: u64,
}

impl Queue {
    fn items(&mut self, tracks: Vec<String>) -> Vec<Item> {
        tracks
            .into_iter()
            .map(|track| {
                self.last += 1;
                Item { number: self.last, track }
            })
            .collect()
    }

    /// What is left of the list that is playing.
    pub fn coming(&self) -> &VecDeque<Item> {
        if self.from_up_next { &self.up_next } else { &self.rest }
    }

    fn coming_mut(&mut self) -> &mut VecDeque<Item> {
        if self.from_up_next { &mut self.up_next } else { &mut self.rest }
    }

    /// Forgets the list that is playing, before another one starts.
    fn leave(&mut self, from_up_next: bool) {
        self.past.clear();
        self.rest.clear();
        self.current = None;
        self.interrupted = None;
        self.from_up_next = from_up_next;
        self.version += 1;
    }

    /// Plays a list from `index` on.
    pub fn play(&mut self, tracks: Vec<String>, index: usize) {
        self.leave(false);
        let mut past = self.items(tracks);
        self.rest = past.split_off((index + 1).min(past.len())).into();
        self.current = past.pop();
        self.past = past;
    }

    /// Plays Up Next from this place on. The tracks before it are dropped.
    pub fn play_up_next(&mut self, number: u64) -> bool {
        let Some(at) = self.position(number) else { return false };
        self.up_next.drain(..at);
        if !self.from_up_next {
            self.leave(true);
        }
        self.interrupted = None;
        self.advance();
        true
    }

    /// Goes to the next track of the list that is playing, or to none.
    pub fn advance(&mut self) {
        let item = self.interrupted.take().or_else(|| self.coming_mut().pop_front());
        self.go_to(item);
    }

    fn go_to(&mut self, item: Option<Item>) {
        self.past.extend(self.current.take());
        self.current = item;
        self.version += 1;
    }

    /// Goes to the track before the current one.
    pub fn back(&mut self) {
        if let Some(item) = self.current.take() {
            self.coming_mut().push_front(item);
        }
        self.current = self.past.pop();
        self.version += 1;
    }

    /// Keeps the current track for another try.
    pub fn interrupt(&mut self) {
        self.interrupted = self.current.take();
        self.version += 1;
    }

    /// Makes this the current track, if it still comes next in some place.
    pub fn pull(&mut self, number: u64) -> bool {
        let list = self.coming_mut();
        let Some(item) = list.iter().position(|i| i.number == number).and_then(|at| list.remove(at)) else { return false };
        self.go_to(Some(item));
        true
    }

    /// Adds tracks to the end of Up Next.
    pub fn add(&mut self, tracks: Vec<String>) {
        let items = self.items(tracks);
        self.up_next.extend(items);
        self.version += 1;
    }

    /// Removes tracks from Up Next.
    pub fn remove(&mut self, numbers: &HashSet<u64>) {
        self.up_next.retain(|i| !numbers.contains(&i.number));
        self.version += 1;
    }

    /// Moves tracks in Up Next to before another one, or to the end.
    pub fn shift(&mut self, numbers: &HashSet<u64>, before: Option<u64>) {
        // What they should go before may have started in the meantime.
        let to = before.map_or(self.up_next.len(), |b| self.position(b).unwrap_or(0));
        let at = self.up_next.iter().take(to).filter(|i| !numbers.contains(&i.number)).count();
        let items: Vec<Item> = self.up_next.iter().filter(|i| numbers.contains(&i.number)).cloned().collect();
        self.remove(numbers);
        let mut after = self.up_next.split_off(at);
        self.up_next.extend(items);
        self.up_next.append(&mut after);
    }

    /// Empties Up Next. Returns whether it was playing, which then has to stop.
    pub fn clear_up_next(&mut self) -> bool {
        self.up_next.clear();
        self.version += 1;
        let playing = self.from_up_next;
        if playing {
            self.leave(false);
        }
        playing
    }

    /// Keeps only the tracks for which `keep` is true, except the current one.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.up_next.retain(|i| keep(&i.track));
        self.rest.retain(|i| keep(&i.track));
        self.interrupted.take_if(|i| !keep(&i.track));
        self.version += 1;
    }

    pub fn saved(&self) -> Saved {
        let tracks = |list: &VecDeque<Item>| list.iter().map(|i| i.track.clone()).collect();
        let current = self.current.as_ref().or(self.interrupted.as_ref()).map(|i| i.track.clone());
        Saved {
            from_up_next: self.from_up_next && current.is_some(),
            rest: if current.is_some() { tracks(&self.rest) } else { Vec::new() },
            up_next: tracks(&self.up_next),
            current,
        }
    }

    pub fn restore(&mut self, saved: Saved) {
        self.leave(saved.from_up_next);
        self.interrupted = self.items(saved.current.into_iter().collect()).pop();
        self.up_next = self.items(saved.up_next).into();
        self.rest = self.items(saved.rest).into();
    }

    fn position(&self, number: u64) -> Option<usize> {
        self.up_next.iter().position(|i| i.number == number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(s: &str) -> Vec<String> {
        s.chars().map(String::from).collect()
    }

    /// Plays `list` from `index` on, with `up_next` waiting.
    fn queue(list: &str, index: usize, up_next: &str) -> Queue {
        let mut q = Queue::default();
        q.play(tracks(list), index);
        q.add(tracks(up_next));
        q
    }

    /// Such as "ab [c] de|XY": played, current, the rest of the list, and Up Next.
    fn shown(q: &Queue) -> String {
        let text = |i: &mut dyn Iterator<Item = &Item>| i.map(|i| i.track.as_str()).collect::<String>();
        format!("{} [{}] {}|{}", text(&mut q.past.iter()), text(&mut q.current.iter()), text(&mut q.rest.iter()), text(&mut q.up_next.iter()))
    }

    fn numbers(q: &Queue, s: &str) -> HashSet<u64> {
        q.up_next.iter().chain(&q.rest).filter(|i| s.contains(&i.track)).map(|i| i.number).collect()
    }

    fn number(q: &Queue, s: &str) -> u64 {
        *numbers(q, s).iter().next().unwrap()
    }

    #[test]
    fn a_list_plays_on_without_up_next() {
        let mut q = queue("abcd", 1, "XY");
        assert_eq!(shown(&q), "a [b] cd|XY");
        q.advance();
        assert_eq!(shown(&q), "ab [c] d|XY");
        q.back();
        q.back();
        assert_eq!(shown(&q), " [a] bcd|XY");
        q.play(tracks("ef"), 0);
        assert_eq!(shown(&q), " [e] f|XY", "another list leaves it alone too");
        q.advance();
        q.advance();
        assert_eq!(shown(&q), "ef [] |XY", "it isn't started at the end");
    }

    #[test]
    fn up_next_plays_when_it_is_started() {
        let mut q = queue("abcd", 1, "VWXYZ");
        assert!(q.play_up_next(number(&q, "W")));
        assert_eq!(shown(&q), " [W] |XYZ", "the list and what is skipped are dropped");
        q.advance();
        assert_eq!(shown(&q), "W [X] |YZ");
        q.back();
        assert_eq!(shown(&q), " [W] |XYZ");
        q.add(tracks("N"));
        assert!(q.play_up_next(number(&q, "Z")));
        assert_eq!(shown(&q), "W [Z] |N");
        q.play(tracks("ef"), 0);
        assert_eq!(shown(&q), " [e] f|N", "the interrupted track isn't put back");
        assert!(q.play_up_next(number(&q, "N")));
        q.advance();
        assert_eq!(shown(&q), "N [] |", "and then it ends");
        assert!(!q.play_up_next(0));
    }

    #[test]
    fn clearing_ends_only_what_plays_from_it() {
        let mut q = queue("abc", 0, "XY");
        assert!(!q.clear_up_next());
        assert_eq!(shown(&q), " [a] bc|");
        q.add(tracks("XY"));
        q.play_up_next(number(&q, "X"));
        assert!(q.clear_up_next());
        assert_eq!(shown(&q), " [] |");
    }

    #[test]
    fn takes_what_mpv_has_already_started() {
        let mut q = queue("abc", 0, "XYZ");
        assert!(q.pull(number(&q, "b")));
        assert_eq!(shown(&q), "a [b] c|XYZ");
        assert!(!q.pull(number(&q, "Y")), "that list isn't playing");
        q.play_up_next(number(&q, "X"));
        assert!(q.pull(number(&q, "Z")));
        assert_eq!(shown(&q), "X [Z] |Y");
    }

    #[test]
    fn removes_and_moves() {
        let mut q = queue("ab", 0, "UVWXYZ");
        q.remove(&numbers(&q, "Vb"));
        assert_eq!(shown(&q), " [a] b|UWXYZ", "only from Up Next");
        q.shift(&numbers(&q, "UY"), Some(number(&q, "Z")));
        assert_eq!(shown(&q), " [a] b|WXUYZ");
        q.shift(&numbers(&q, "WU"), None);
        assert_eq!(shown(&q), " [a] b|XYZWU");
        q.shift(&numbers(&q, "XZ"), Some(number(&q, "Z")));
        assert_eq!(shown(&q), " [a] b|YXZWU", "onto one of themselves");
        q.shift(&numbers(&q, "U"), Some(0));
        assert_eq!(shown(&q), " [a] b|UYXZW", "before one that has just started");
        q.retain(|t| !"Yb".contains(t));
        assert_eq!(shown(&q), " [a] |UXZW");
    }

    #[test]
    fn goes_on_after_a_restart() {
        for from_up_next in [false, true] {
            let mut q = queue("abc", 1, "XYZ");
            if from_up_next {
                q.play_up_next(number(&q, "Y"));
            }
            let saved = q.saved();
            let mut q = Queue::default();
            q.restore(saved.clone());
            assert_eq!(q.saved(), saved);
            assert_eq!(shown(&q), if from_up_next { " [] |Z" } else { " [] c|XYZ" });
            q.advance();
            q.advance();
            assert_eq!(shown(&q), if from_up_next { "Y [Z] |" } else { "b [c] |XYZ" });
            q.restore(saved);
            q.play_up_next(number(&q, "Z"));
            assert_eq!(shown(&q), " [Z] |", "not the interrupted track");
        }
    }
}
