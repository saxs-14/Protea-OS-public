//! Notification centre: decides, per mode, which notifications are shown
//! now, which are held until the mode changes, and which are dropped.
//!
//! The rules follow each mode's [`NotifyLevel`]:
//! - `All` (Desktop): everything is shown.
//! - `Focused` (Office, Dev): low-urgency notices and app/update/sync
//!   chatter are held; messages, calls, alarms and warnings are shown.
//! - `Critical` (Gaming): only alarms, calls, battery warnings and anything
//!   marked critical are shown; the rest is held.
//!
//! Held notifications are released, in arrival order, as soon as the level
//! allows them, so nothing is lost by being in a quiet mode.

use crate::modes::NotifyLevel;
use std::collections::{BTreeSet, VecDeque};

/// How many shown notifications the centre keeps; older ones fall off.
pub const HISTORY_LIMIT: usize = 100;
/// How many held notifications are kept; beyond this the oldest is dropped.
pub const HELD_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Alarm,
    Call,
    Battery,
    Message,
    Update,
    Sync,
    App,
}

impl Category {
    /// Categories that always get through, whatever the mode.
    fn always_shown(self) -> bool {
        matches!(self, Category::Alarm | Category::Call | Category::Battery)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: u64,
    pub app: String,
    pub title: String,
    pub body: String,
    pub urgency: Urgency,
    pub category: Category,
    /// Seconds since the Unix epoch.
    pub created: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Shown,
    Held,
    /// The app is muted and the notification was not critical.
    Dropped,
}

/// Whether `level` lets a notification of this urgency and category through
/// right now.
pub fn allowed(level: NotifyLevel, urgency: Urgency, category: Category) -> bool {
    if urgency == Urgency::Critical || category.always_shown() {
        return true;
    }
    match level {
        NotifyLevel::All => true,
        NotifyLevel::Focused => urgency >= Urgency::Normal && category == Category::Message,
        NotifyLevel::Critical => false,
    }
}

#[derive(Debug)]
pub struct NotificationCentre {
    level: NotifyLevel,
    next_id: u64,
    shown: VecDeque<Notification>,
    held: VecDeque<Notification>,
    muted_apps: BTreeSet<String>,
}

impl NotificationCentre {
    pub fn new(level: NotifyLevel) -> Self {
        Self {
            level,
            next_id: 1,
            shown: VecDeque::new(),
            held: VecDeque::new(),
            muted_apps: BTreeSet::new(),
        }
    }

    pub fn level(&self) -> NotifyLevel {
        self.level
    }

    /// Accepts a notification and says what happened to it. The id is
    /// assigned by the centre.
    pub fn post(
        &mut self,
        app: &str,
        title: &str,
        body: &str,
        urgency: Urgency,
        category: Category,
        created: u64,
    ) -> (u64, Delivery) {
        let id = self.next_id;
        self.next_id += 1;
        let notification = Notification {
            id,
            app: app.to_string(),
            title: title.to_string(),
            body: body.to_string(),
            urgency,
            category,
            created,
        };
        let critical = urgency == Urgency::Critical || category.always_shown();
        if self.muted_apps.contains(app) && !critical {
            return (id, Delivery::Dropped);
        }
        if allowed(self.level, urgency, category) {
            self.show(notification);
            (id, Delivery::Shown)
        } else {
            if self.held.len() == HELD_LIMIT {
                self.held.pop_front();
            }
            self.held.push_back(notification);
            (id, Delivery::Held)
        }
    }

    fn show(&mut self, notification: Notification) {
        if self.shown.len() == HISTORY_LIMIT {
            self.shown.pop_front();
        }
        self.shown.push_back(notification);
    }

    /// Changes the level (on a mode switch) and returns the held
    /// notifications the new level releases, oldest first.
    pub fn set_level(&mut self, level: NotifyLevel) -> Vec<Notification> {
        self.level = level;
        let mut released = Vec::new();
        let mut still_held = VecDeque::new();
        for notification in self.held.drain(..) {
            if allowed(level, notification.urgency, notification.category) {
                released.push(notification);
            } else {
                still_held.push_back(notification);
            }
        }
        self.held = still_held;
        for notification in &released {
            self.show(notification.clone());
        }
        released
    }

    pub fn mute_app(&mut self, app: &str) {
        self.muted_apps.insert(app.to_string());
        self.held.retain(|n| n.app != app);
    }

    pub fn unmute_app(&mut self, app: &str) {
        self.muted_apps.remove(app);
    }

    pub fn is_muted(&self, app: &str) -> bool {
        self.muted_apps.contains(app)
    }

    /// Shown notifications, newest first.
    pub fn shown(&self) -> impl Iterator<Item = &Notification> {
        self.shown.iter().rev()
    }

    pub fn held_count(&self) -> usize {
        self.held.len()
    }

    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.shown.len();
        self.shown.retain(|n| n.id != id);
        before != self.shown.len()
    }

    pub fn clear(&mut self) {
        self.shown.clear();
    }

    /// Text for the "while you were busy" line, e.g. "3 notifications held".
    pub fn held_summary(&self) -> Option<String> {
        match self.held.len() {
            0 => None,
            1 => Some("1 notification held".to_string()),
            n => Some(format!("{n} notifications held")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(c: &mut NotificationCentre, app: &str, u: Urgency, cat: Category) -> Delivery {
        c.post(app, "t", "b", u, cat, 0).1
    }

    #[test]
    fn desktop_shows_everything() {
        let mut c = NotificationCentre::new(NotifyLevel::All);
        assert_eq!(
            post(&mut c, "a", Urgency::Low, Category::Update),
            Delivery::Shown
        );
        assert_eq!(
            post(&mut c, "a", Urgency::Normal, Category::App),
            Delivery::Shown
        );
        assert_eq!(c.held_count(), 0);
    }

    #[test]
    fn focused_holds_chatter_but_shows_messages() {
        let mut c = NotificationCentre::new(NotifyLevel::Focused);
        assert_eq!(
            post(&mut c, "mail", Urgency::Normal, Category::Message),
            Delivery::Shown
        );
        assert_eq!(
            post(&mut c, "mail", Urgency::Low, Category::Message),
            Delivery::Held
        );
        assert_eq!(
            post(&mut c, "store", Urgency::Normal, Category::Update),
            Delivery::Held
        );
        assert_eq!(
            post(&mut c, "clock", Urgency::Low, Category::Alarm),
            Delivery::Shown
        );
    }

    #[test]
    fn gaming_lets_only_critical_through_then_releases_on_switch() {
        let mut c = NotificationCentre::new(NotifyLevel::Critical);
        assert_eq!(
            post(&mut c, "chat", Urgency::Normal, Category::Message),
            Delivery::Held
        );
        assert_eq!(
            post(&mut c, "power", Urgency::Normal, Category::Battery),
            Delivery::Shown
        );
        assert_eq!(
            post(&mut c, "phone", Urgency::Normal, Category::Call),
            Delivery::Shown
        );
        assert_eq!(
            post(&mut c, "app", Urgency::Critical, Category::App),
            Delivery::Shown
        );
        assert_eq!(
            post(&mut c, "store", Urgency::Low, Category::Update),
            Delivery::Held
        );
        assert_eq!(c.held_summary().as_deref(), Some("2 notifications held"));

        // Gaming -> Office releases the message but keeps holding the update.
        let released = c.set_level(NotifyLevel::Focused);
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].app, "chat");
        assert_eq!(c.held_count(), 1);

        // Office -> Desktop releases the rest.
        let released = c.set_level(NotifyLevel::All);
        assert_eq!(released.len(), 1);
        assert_eq!(c.held_count(), 0);
        assert_eq!(c.shown().count(), 5);
    }

    #[test]
    fn muted_apps_are_dropped_unless_critical() {
        let mut c = NotificationCentre::new(NotifyLevel::All);
        c.mute_app("spam");
        assert_eq!(
            post(&mut c, "spam", Urgency::Normal, Category::App),
            Delivery::Dropped
        );
        assert_eq!(
            post(&mut c, "spam", Urgency::Critical, Category::App),
            Delivery::Shown
        );
        c.unmute_app("spam");
        assert_eq!(
            post(&mut c, "spam", Urgency::Normal, Category::App),
            Delivery::Shown
        );
    }

    #[test]
    fn muting_discards_already_held_notifications() {
        let mut c = NotificationCentre::new(NotifyLevel::Critical);
        post(&mut c, "spam", Urgency::Normal, Category::App);
        c.mute_app("spam");
        assert_eq!(c.held_count(), 0);
    }

    #[test]
    fn history_and_held_queues_are_bounded() {
        let mut c = NotificationCentre::new(NotifyLevel::All);
        for _ in 0..HISTORY_LIMIT + 5 {
            post(&mut c, "a", Urgency::Normal, Category::App);
        }
        assert_eq!(c.shown().count(), HISTORY_LIMIT);
        assert_eq!(c.shown().next().unwrap().id, (HISTORY_LIMIT + 5) as u64);

        let mut c = NotificationCentre::new(NotifyLevel::Critical);
        for _ in 0..HELD_LIMIT + 3 {
            post(&mut c, "a", Urgency::Low, Category::App);
        }
        assert_eq!(c.held_count(), HELD_LIMIT);
    }

    #[test]
    fn dismiss_removes_one() {
        let mut c = NotificationCentre::new(NotifyLevel::All);
        let (id, _) = c.post("a", "t", "b", Urgency::Normal, Category::App, 0);
        post(&mut c, "a", Urgency::Normal, Category::App);
        assert!(c.dismiss(id));
        assert!(!c.dismiss(id));
        assert_eq!(c.shown().count(), 1);
    }
}
