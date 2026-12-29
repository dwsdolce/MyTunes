//! What was played, what is playing and what comes next.

use std::collections::{HashSet, VecDeque};

/// A place in the queue. The same track can be in it several times, so each
/// place has a number of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub track: String,
}

#[derive(Default)]
pub(crate) struct Queue {
    pub past: Vec<Item>,
    pub current: Option<Item>,
    pub next: VecDeque<Item>,
    /// How many tracks at the start of `next` were put there by the user. The
    /// others are the rest of the list that is being played.
    added: usize,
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

    /// Replaces everything. The tracks before `index` count as played.
    pub fn replace(&mut self, tracks: Vec<String>, index: usize) {
        let mut past = self.items(tracks);
        self.next = past.split_off((index + 1).min(past.len())).into();
        self.current = past.pop();
        self.past = past;
        self.added = 0;
        self.version += 1;
    }

    /// Goes to the next track, or to none.
    pub fn advance(&mut self) {
        self.past.extend(self.current.take());
        self.current = self.next.pop_front();
        self.added = self.added.saturating_sub(1);
        self.version += 1;
    }

    /// Goes to the track before the current one.
    pub fn back(&mut self) {
        self.put_back();
        self.current = self.past.pop();
    }

    /// Makes the current track the next one.
    pub fn put_back(&mut self) {
        if let Some(item) = self.current.take() {
            self.next.push_front(item);
            // Otherwise it would come between those that were added and the rest.
            self.added += usize::from(self.added > 0);
            self.version += 1;
        }
    }

    /// Goes to a track further on. Those in between are dropped.
    pub fn jump(&mut self, number: u64) -> bool {
        let Some(at) = self.position(number) else { return false };
        self.next.drain(..at);
        self.added = self.added.saturating_sub(at);
        self.advance();
        true
    }

    /// Makes this the current track, without dropping others. False if it is
    /// no longer in the queue.
    pub fn pull(&mut self, number: u64) -> bool {
        let Some(item) = self.position(number).and_then(|at| {
            self.added -= usize::from(at < self.added);
            self.next.remove(at)
        }) else {
            return false;
        };
        self.past.extend(self.current.replace(item));
        self.version += 1;
        true
    }

    /// Adds tracks to play next, or after those that were added earlier.
    pub fn add(&mut self, tracks: Vec<String>, first: bool) {
        let items = self.items(tracks);
        let at = if first { 0 } else { self.added };
        self.added += items.len();
        self.insert(at, items);
    }

    fn insert(&mut self, at: usize, items: Vec<Item>) {
        let mut rest = self.next.split_off(at);
        self.next.extend(items);
        self.next.append(&mut rest);
        self.version += 1;
    }

    pub fn remove(&mut self, numbers: &HashSet<u64>) {
        self.added -= self.next.iter().take(self.added).filter(|i| numbers.contains(&i.number)).count();
        self.next.retain(|i| !numbers.contains(&i.number));
        self.version += 1;
    }

    /// Moves tracks to before another one, or to the end.
    pub fn shift(&mut self, numbers: &HashSet<u64>, before: Option<u64>) {
        let to = before.map_or(Some(self.next.len()), |b| self.position(b));
        // What they should go before may have started in the meantime.
        let to = to.unwrap_or(0);
        let at = self.next.iter().take(to).filter(|i| !numbers.contains(&i.number)).count();
        let items: Vec<Item> = self.next.iter().filter(|i| numbers.contains(&i.number)).cloned().collect();
        self.remove(numbers);
        if at <= self.added {
            self.added += items.len();
        }
        self.insert(at, items);
    }

    /// Forgets what comes next.
    pub fn clear_next(&mut self) {
        self.next.clear();
        self.added = 0;
        self.version += 1;
    }

    /// What to play when the program is started again, and how many of these
    /// tracks were added. An unfinished track comes first.
    pub fn saved(&self) -> (Vec<String>, usize) {
        let tracks = self.current.iter().chain(&self.next).map(|i| i.track.clone()).collect();
        (tracks, self.added + usize::from(self.current.is_some()))
    }

    pub fn restore(&mut self, tracks: Vec<String>, added: usize) {
        self.next = self.items(tracks).into();
        self.added = added.min(self.next.len());
        self.version += 1;
    }

    fn position(&self, number: u64) -> Option<usize> {
        self.next.iter().position(|i| i.number == number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(s: &str) -> Vec<String> {
        s.chars().map(String::from).collect()
    }

    fn queue(s: &str, index: usize) -> Queue {
        let mut q = Queue::default();
        q.replace(tracks(s), index);
        q
    }

    /// Such as "ab [c] XY|de": played, current, added, and the rest.
    fn shown(q: &Queue) -> String {
        let text = |i: &mut dyn Iterator<Item = &Item>| i.map(|i| i.track.as_str()).collect::<String>();
        let (added, rest) = (text(&mut q.next.iter().take(q.added)), text(&mut q.next.iter().skip(q.added)));
        format!("{} [{}] {added}|{rest}", text(&mut q.past.iter()), text(&mut q.current.iter()))
    }

    fn numbers(q: &Queue, s: &str) -> HashSet<u64> {
        q.next.iter().filter(|i| s.contains(&i.track)).map(|i| i.number).collect()
    }

    fn number(q: &Queue, s: &str) -> u64 {
        *numbers(q, s).iter().next().unwrap()
    }

    #[test]
    fn plays_added_tracks_before_the_rest() {
        let mut q = queue("abcd", 1);
        assert_eq!(shown(&q), "a [b] |cd");
        q.add(tracks("XY"), false);
        q.add(tracks("Z"), false);
        q.add(tracks("N"), true);
        assert_eq!(shown(&q), "a [b] NXYZ|cd");
        q.advance();
        assert_eq!(shown(&q), "ab [N] XYZ|cd");
        q.back();
        assert_eq!(shown(&q), "a [b] NXYZ|cd");
        q.replace(tracks("ef"), 0);
        assert_eq!(shown(&q), " [e] |f", "playing something else clears it");
        q.advance();
        q.advance();
        assert_eq!(shown(&q), "ef [] |");
    }

    #[test]
    fn jumps_and_pulls() {
        let mut q = queue("abcd", 0);
        q.add(tracks("XYZ"), false);
        assert!(q.jump(number(&q, "Y")));
        assert_eq!(shown(&q), "a [Y] Z|bcd", "what is skipped is dropped");
        assert!(q.pull(number(&q, "c")));
        assert_eq!(shown(&q), "aY [c] Z|bd");
        assert!(q.pull(number(&q, "Z")));
        assert_eq!(shown(&q), "aYc [Z] |bd");
        assert!(!q.jump(0) && !q.pull(0));
        assert_eq!(shown(&q), "aYc [Z] |bd");
    }

    #[test]
    fn removes_and_moves() {
        let mut q = queue("abcdef", 0);
        q.add(tracks("XYZ"), false);
        q.remove(&numbers(&q, "Yc"));
        assert_eq!(shown(&q), " [a] XZ|bdef");
        q.shift(&numbers(&q, "Xe"), Some(number(&q, "d")));
        assert_eq!(shown(&q), " [a] Z|bXedf");
        q.shift(&numbers(&q, "Zd"), None);
        assert_eq!(shown(&q), " [a] |bXefZd");
        q.shift(&numbers(&q, "ef"), Some(number(&q, "b")));
        assert_eq!(shown(&q), " [a] ef|bXZd", "tracks moved to the top count as added");
        q.shift(&numbers(&q, "fb"), Some(number(&q, "f")));
        assert_eq!(shown(&q), " [a] efb|XZd", "onto one of themselves");
        q.shift(&numbers(&q, "Z"), Some(0));
        assert_eq!(shown(&q), " [a] Zefb|Xd", "before one that has just started");
        q.clear_next();
        assert_eq!(shown(&q), " [a] |");
    }

    #[test]
    fn goes_on_after_a_restart() {
        let mut q = queue("abc", 1);
        q.add(tracks("X"), false);
        let (saved, added) = q.saved();
        let mut q = Queue::default();
        q.restore(saved, added);
        assert_eq!(shown(&q), " [] bX|c");
        q.advance();
        assert_eq!(shown(&q), " [b] X|c");
    }
}
