//! A temporary, local-only view. Never serialize entries or append them to
//! history, model requests, suggested actions or long-term memory.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub(crate) const TOGGLE: usize = 426;
pub(crate) const OLDER: usize = 427;
pub(crate) const NEWER: usize = 428;
pub(crate) const CLEAR: usize = 429;
pub(crate) const ACTIONS: [usize; 4] = [TOGGLE, OLDER, NEWER, CLEAR];

const LIMIT: usize = 12;
const MAX_BYTES: usize = 16384;
const LIFETIME: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Nav {
    pub total: usize,
    pub unread: usize,
    pub position: Option<usize>,
    pub locked: bool,
}

impl Nav {
    pub fn label(self) -> String {
        if self.position.is_some() {
            "回对话".into()
        } else if self.unread > 0 {
            format!("新结果 {}", self.unread)
        } else {
            format!("结果 {}", self.total)
        }
    }
    pub fn enabled(self, command: usize) -> bool {
        if self.locked {
            return false;
        }
        match command {
            TOGGLE => self.total > 0,
            OLDER => self.position.is_some_and(|p| p > 1),
            NEWER => self.position.is_some_and(|p| p < self.total),
            CLEAR => self.position.is_some(),
            _ => false,
        }
    }
}

struct Entry {
    received: Instant,
    unread: bool,
    body: String,
}

#[derive(Default)]
pub(super) struct Tray {
    entries: VecDeque<Entry>,
    current: Option<usize>,
}

impl Tray {
    pub(super) fn nav(&self, locked: bool) -> Nav {
        Nav {
            total: self.entries.len(),
            unread: self.entries.iter().filter(|e| e.unread).count(),
            position: self.current.map(|i| i + 1),
            locked,
        }
    }
    pub(super) fn selected(&self) -> Option<&str> {
        Some(&self.entries.get(self.current?)?.body)
    }
    fn remove_first(&mut self) {
        self.entries.pop_front();
        self.current = self.current.and_then(|i| i.checked_sub(1));
    }
    pub(super) fn expire(&mut self, now: Instant) -> bool {
        let before = self.entries.len();
        while self
            .entries
            .front()
            .is_some_and(|e| now.saturating_duration_since(e.received) >= LIFETIME)
        {
            self.remove_first();
        }
        before != self.entries.len()
    }
    pub(super) fn leave(&mut self) {
        self.current = None;
    }
    pub(super) fn push(&mut self, source: &str, mut body: String, show: bool, now: Instant) {
        self.expire(now);
        if self.entries.len() == LIMIT {
            self.remove_first();
        }
        if body.len() > MAX_BYTES {
            body.truncate(body.floor_char_boundary(MAX_BYTES));
            body.push_str("\n…（长结果已截断）");
        }
        let body = body.replace("\r\n", "\n").replace('\r', "\n");
        // Preserve literal punctuation but neutralize control characters and bidi overrides.
        let body: String = body
            .chars()
            .map(|c| {
                if (c.is_control() && !matches!(c, '\n' | '\t'))
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                {
                    '�'
                } else {
                    c
                }
            })
            .collect();
        self.entries.push_back(Entry {
            received: now,
            unread: !show,
            body: format!("{source}\n{body}"),
        });
        if show {
            self.current = Some(self.entries.len() - 1);
        }
    }
    pub(super) fn navigate(&mut self, action: usize, locked: bool) -> bool {
        if !self.nav(locked).enabled(action) {
            return false;
        }
        self.current = match action {
            TOGGLE if self.current.is_some() => None,
            TOGGLE => self
                .entries
                .iter()
                .rposition(|entry| entry.unread)
                .or(Some(self.entries.len() - 1)),
            OLDER => self.current.map(|i| i - 1),
            NEWER => self.current.map(|i| i + 1),
            CLEAR => {
                self.entries.clear();
                None
            }
            _ => return false,
        };
        if let Some(i) = self.current {
            self.entries[i].unread = false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passive_results_do_not_move_selection_or_reveal_another_item_on_eviction() {
        let mut tray = Tray::default();
        let now = Instant::now();
        tray.push("工具", "a".into(), true, now);
        for i in 1..LIMIT {
            tray.push("消息", i.to_string(), false, now);
        }
        assert_eq!(tray.selected(), Some("工具\na"));
        assert_eq!(tray.nav(false).unread, LIMIT - 1);
        tray.push("消息", "last".into(), false, now);
        assert_eq!(tray.selected(), None);
        assert!(!tray.navigate(TOGGLE, true));
        assert!(tray.navigate(TOGGLE, false));
        assert_eq!(tray.selected(), Some("消息\nlast"));
        assert!(!tray.navigate(NEWER, false));
        assert!(tray.navigate(OLDER, false));
        assert!(tray.navigate(NEWER, false));
        assert_eq!(tray.nav(false).unread, LIMIT - 2);
        assert!(tray.navigate(CLEAR, false));
        assert_eq!(tray.nav(false), Nav::default());
    }
    #[test]
    fn expiry_is_per_message_and_does_not_retarget() {
        let mut tray = Tray::default();
        let now = Instant::now();
        tray.push("旧", "first".into(), true, now);
        tray.push("新", "second".into(), false, now + Duration::from_secs(3));
        assert!(tray.expire(now + LIFETIME));
        assert_eq!(tray.selected(), None);
        assert_eq!(tray.nav(false).unread, 1);
        assert!(tray.navigate(TOGGLE, false));
        assert_eq!(tray.selected(), Some("新\nsecond"));
        assert!(tray.expire(now + LIFETIME + Duration::from_secs(3)));
        assert_eq!(tray.nav(false), Nav::default());
    }
    #[test]
    fn bounds_and_controls() {
        let mut tray = Tray::default();
        tray.push(
            "来源",
            format!("a\0\r\nb\u{202e}{}", "鲸".repeat(9000)),
            true,
            Instant::now(),
        );
        let body = tray.selected().unwrap();
        assert!(body.starts_with("来源\na�\nb�鲸"));
        assert!(body.ends_with("截断）") && body.len() < MAX_BYTES + 96);
    }
}
