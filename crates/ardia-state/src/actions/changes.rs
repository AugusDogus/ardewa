use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Topics(u32);

impl Topics {
    pub const NONE: Topics = Topics(0);
    pub const PROFILES: Topics = Topics(1);
    pub const WINDOWS: Topics = Topics(1 << 1);
    pub const TABS: Topics = Topics(1 << 2);
    pub const GROUPS: Topics = Topics(1 << 3);
    pub const SPLITS: Topics = Topics(1 << 4);
    pub const CLOSED: Topics = Topics(1 << 5);
    pub const SETTINGS: Topics = Topics(1 << 6);
    pub const FOCUS: Topics = Topics(1 << 7);
    pub const PINS: Topics = Topics(1 << 8);
    pub const DOWNLOADS: Topics = Topics(1 << 9);
    pub const HISTORY: Topics = Topics(1 << 10);
    pub const BOOKMARKS: Topics = Topics(1 << 11);
    pub const AIR_TRAFFIC: Topics = Topics(1 << 12);
    pub const LIVE: Topics = Topics(1 << 13);
    pub const CHROME: Topics = Topics(1 << 14);
    pub const BOOKKEEPING: Topics = Topics(1 << 15);
    pub const TYPED_REDIRECTS: Topics = Topics(1 << 16);
    pub const SESSION: Topics = Topics(0x1FF | (1 << 15));
    pub const ALL: Topics = Topics(0x1FFFF);

    pub const fn contains(self, other: Topics) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(self, other: Topics) -> bool {
        self.0 & other.0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for Topics {
    type Output = Topics;

    fn bitor(self, rhs: Topics) -> Topics {
        Topics(self.0 | rhs.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChangeSet {
    pub topics: Topics,
    pub tabs: Vec<TabId>,
    pub windows: Vec<WindowId>,
    pub profiles: Vec<ProfileId>,
    pub groups: Vec<GroupId>,
    pub closed_cast_dialogs: Vec<i32>,
    pub splits: Vec<SplitId>,
    pub cosmetic_only: bool,
    pub in_memory: bool,
    pub page_details_only: bool,
    pub progress_only: bool,
}

impl Default for ChangeSet {
    fn default() -> Self {
        ChangeSet {
            topics: Topics::NONE,
            tabs: Vec::new(),
            windows: Vec::new(),
            profiles: Vec::new(),
            groups: Vec::new(),
            closed_cast_dialogs: Vec::new(),
            splits: Vec::new(),
            cosmetic_only: true,
            in_memory: false,
            page_details_only: false,
            progress_only: false,
        }
    }
}

pub(crate) fn settle_cast_popovers<'a>(
    before: &BrowserState,
    after: &mut BrowserState,
    windows: impl IntoIterator<Item = &'a WindowId>,
    dismissed: &mut Vec<i32>,
) -> bool {
    let mut changed = false;
    for window in windows {
        let cast = after
            .windows
            .get(window)
            .and_then(|w| match &w.chrome.popover {
                Some(Popover::Cast(tab, id)) => Some((tab, *id)),
                _ => None,
            });
        let shown = cast
            .filter(|(tab, _)| after.tab_is_active_or_peek(window.as_str(), tab))
            .map(|(_, id)| id);
        if let Some(Popover::Cast(_, previous)) = before
            .windows
            .get(window)
            .and_then(|w| w.chrome.popover.as_ref())
            && shown != Some(*previous)
        {
            push_unique(dismissed, previous);
        }
        if let Some((_, id)) = cast
            && shown.is_none()
            && let Some(w) = Arc::make_mut(&mut after.windows).get_mut(window)
        {
            Arc::make_mut(w).chrome.popover = None;
            push_unique(dismissed, &id);
            changed = true;
        }
    }
    changed
}

pub(super) fn push_unique<T: PartialEq + Clone>(list: &mut Vec<T>, id: &T) {
    if !list.contains(id) {
        list.push(id.clone());
    }
}

impl ChangeSet {
    pub(super) fn note(&mut self, topics: Topics, cosmetic: bool) {
        self.topics = self.topics | topics;
        if topics.intersects(Topics::SESSION) && !cosmetic {
            self.cosmetic_only = false;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.topics.is_empty() && !self.in_memory
    }

    pub(crate) fn note_settled(
        &mut self,
        before: &crate::state::BrowserState,
        after: &crate::state::BrowserState,
    ) {
        for (id, tab) in after.tabs.iter() {
            if before
                .tabs
                .get(id)
                .is_none_or(|was| !std::sync::Arc::ptr_eq(was, tab))
            {
                self.note(Topics::TABS, false);
                push_unique(&mut self.tabs, id);
            }
        }
        for (id, window) in after.windows.iter() {
            if before
                .windows
                .get(id)
                .is_none_or(|was| !std::sync::Arc::ptr_eq(was, window))
            {
                self.note(Topics::WINDOWS, false);
                push_unique(&mut self.windows, id);
            }
        }
        if !std::sync::Arc::ptr_eq(&before.groups, &after.groups) {
            self.note(Topics::GROUPS, false);
        }
    }

    pub fn touches_tab(&self, id: &str) -> bool {
        self.tabs.iter().any(|t| t == id)
    }

    pub fn touches_window(&self, id: &str) -> bool {
        self.windows.iter().any(|w| w == id)
    }

    pub fn persists_session(&self) -> bool {
        self.topics.intersects(Topics::SESSION)
    }

    pub fn merge(&mut self, other: &ChangeSet) {
        let first = self.is_empty();
        self.page_details_only = other.page_details_only && (first || self.page_details_only);
        self.progress_only = other.progress_only && (first || self.progress_only);
        self.topics = self.topics | other.topics;
        self.cosmetic_only &= other.cosmetic_only;
        self.in_memory |= other.in_memory;
        for t in &other.tabs {
            push_unique(&mut self.tabs, t);
        }
        for w in &other.windows {
            push_unique(&mut self.windows, w);
        }
        for p in &other.profiles {
            push_unique(&mut self.profiles, p);
        }
        for g in &other.groups {
            push_unique(&mut self.groups, g);
        }
        for s in &other.splits {
            push_unique(&mut self.splits, s);
        }
    }
}
