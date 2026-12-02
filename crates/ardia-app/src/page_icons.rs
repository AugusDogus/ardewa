use std::collections::HashMap;
use std::sync::Arc;

use ardia_engine::Services;
use ardia_state::ProfileId;
use base64::Engine as _;
use gpui::Image;
use serde_json::{Value, json};

use crate::coordinator::{AppCoordinator, Bridge};
use crate::favicons;

pub const PAGE_ICON_BATCH: usize = 100;
pub const PAGE_ICON_SIZE: u32 = 32;
pub const MAX_PAGE_ICONS: usize = 4096;

pub(crate) struct PageIcon {
    image: Arc<Image>,
    dark_contrast: Option<Arc<Image>>,
}

pub fn page_key(url: &str) -> &str {
    url.split_once('#').map_or(url, |(page, _)| page)
}

pub fn page_icons_from(answer: &Value) -> HashMap<String, Vec<u8>> {
    let Some(pages) = answer.get("pages").and_then(Value::as_object) else {
        return HashMap::new();
    };
    pages
        .iter()
        .filter_map(|(page, found)| {
            let png = found.get("png").and_then(Value::as_str)?;
            if png.len() > favicons::MAX_ICON_BYTES * 4 / 3 + 4 {
                return None;
            }
            let bytes = base64::engine::general_purpose::STANDARD.decode(png).ok()?;
            Some((page.clone(), bytes))
        })
        .collect()
}

pub fn page_icon_key(profile: &ProfileId, url: &str) -> String {
    format!("{profile}|{}", page_key(url))
}

pub fn inked_page_icon_key(key: &str) -> String {
    format!("page|{key}")
}

fn forget_unanswered(
    asked: &mut HashMap<String, Option<PageIcon>>,
    profile: &ProfileId,
    pages: &[String],
) {
    for page in pages {
        let key = page_icon_key(profile, page);
        if matches!(asked.get(&key), Some(None)) {
            asked.remove(&key);
        }
    }
}

impl Bridge {
    fn remember_page_icon(&mut self, key: String, entry: Option<favicons::IconEntry>) {
        let page_icon = entry.as_ref().map(|entry| PageIcon {
            image: Arc::clone(&entry.image),
            dark_contrast: entry.dark_contrast.clone(),
        });
        let inked = inked_page_icon_key(&key);
        if let Some(entry) = entry.filter(|entry| entry.template.is_some()) {
            self.icons
                .settle(&inked, Some(entry), std::time::Instant::now());
        } else if self.icons.remove_ready(&inked) {
            ardia_telemetry::counts::count("page_favicon_stale_variants_dropped");
        }
        self.page_icons.insert(key, page_icon);
    }
}

impl AppCoordinator {
    pub fn page_favicon(&self, profile: &ProfileId, url: &str) -> Option<Arc<Image>> {
        if profile.is_incognito() || url.is_empty() {
            return None;
        }
        let page = page_key(url).to_owned();
        let key = page_icon_key(profile, url);
        {
            let mut bridge = self.bridge.lock();
            if let Some(found) = bridge.page_icons.get(&key) {
                return found.as_ref().map(|icon| Arc::clone(&icon.image));
            }
            if bridge.page_icons.len() >= MAX_PAGE_ICONS {
                bridge.page_icons.clear();
            }
            bridge.page_icons.insert(key, None);
            let first = bridge.page_icon_queue.is_empty();
            bridge
                .page_icon_queue
                .entry(profile.clone())
                .or_default()
                .push(page);
            if !first {
                return None;
            }
        }
        self.post(|coordinator| coordinator.look_up_page_icons());
        None
    }

    pub fn page_favicon_inker(
        &self,
        profile: &ProfileId,
        url: &str,
    ) -> Option<ardia_ui::primitives::favicon::FaviconInker> {
        let key = page_icon_key(profile, url);
        let bridge = self.bridge.lock();
        let page_icon = bridge.page_icons.get(&key)?.as_ref()?;
        if let Some(image) = &page_icon.dark_contrast {
            return Some(ardia_ui::primitives::favicon::FaviconInker::DarkClassic(
                Arc::clone(image),
            ));
        }
        let inked = inked_page_icon_key(&key);
        bridge.icons.get(&inked)?.template.as_ref()?;
        drop(bridge);
        let me = self.weak();
        Some(ardia_ui::primitives::favicon::FaviconInker::new(
            move |color| me.upgrade()?.bridge.lock().icons.inked(&inked, color),
        ))
    }

    fn forget_unanswered_page_icons(&self, profile: &ProfileId, pages: &[String]) {
        forget_unanswered(&mut self.bridge.lock().page_icons, profile, pages);
    }

    pub(crate) fn page_icons_profile_opened(&self) {
        for window in self.store.snapshot().window_order.iter() {
            self.touch(window.clone());
        }
        self.wake();
    }

    fn look_up_page_icons(&self) {
        let queued: Vec<(ProfileId, Vec<String>)> =
            self.bridge.lock().page_icon_queue.drain().collect();
        let Some(engine) = self.engine() else {
            return;
        };
        for (profile, pages) in queued {
            let Some(profile_dir) = self.service_profile_dir(&profile) else {
                self.forget_unanswered_page_icons(&profile, &pages);
                continue;
            };
            for batch in pages.chunks(PAGE_ICON_BATCH) {
                let reply = Services::new(engine.as_ref(), &profile_dir).call(
                    "ac_favicons_get",
                    json!({ "pages": batch, "icons": [], "size": PAGE_ICON_SIZE }),
                );
                let me = self.weak();
                let profile = profile.clone();
                let asked = batch.to_vec();
                self.spawn(async move {
                    let answer = match reply.await {
                        Ok(answer) => answer,
                        Err(problem) => {
                            log::debug!("page icons weren't read: {problem}");
                            if let Some(me) = me.upgrade() {
                                me.forget_unanswered_page_icons(&profile, &asked);
                            }
                            return;
                        }
                    };
                    let Some(me) = me.upgrade() else {
                        return;
                    };
                    let found = page_icons_from(&answer);
                    if found.is_empty() {
                        return;
                    }
                    {
                        let mut bridge = me.bridge.lock();
                        for (page, bytes) in found {
                            let key = page_icon_key(&profile, &page);
                            bridge.remember_page_icon(key, favicons::prepare(&bytes));
                        }
                    }
                    for window in me.store.snapshot().window_order.iter() {
                        me.touch(window.clone());
                    }
                    me.wake();
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dark_page_icon_keeps_its_contrast_after_icon_cache_eviction() {
        use ardia_ui::primitives::favicon::{Favicon, FaviconInker, page_favicon_of};

        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_ui::mock::fresh_state(),
            ardia_state::ids::IdGen::with_launch("page-icons"),
        ));
        let coordinator = AppCoordinator::new(
            store,
            Arc::new(ardia_engine::MockBrowserEngine::started()),
            crate::coordinator::CoordinatorConfig::default(),
        );
        let profile = ProfileId::default_profile();
        let page = "https://a.example/";
        let key = page_icon_key(&profile, page);
        let dark = page_icon_fixture([8, 8, 8, 255], [0, 0, 0, 0]);
        let contrast = Arc::clone(dark.dark_contrast.as_ref().unwrap());
        let template = page_icon_fixture([250, 250, 250, 255], [0, 0, 0, 0]);
        {
            let mut bridge = coordinator.bridge.lock();
            bridge.remember_page_icon(key.clone(), Some(dark));
            for n in 0..favicons::MAX_CACHED_ICONS {
                bridge.remember_page_icon(format!("page-{n}"), Some(template.clone()));
            }
            assert_eq!(bridge.icons.len(), favicons::MAX_CACHED_ICONS);
            assert!(bridge.icons.get(&inked_page_icon_key(&key)).is_none());
        }
        assert!(matches!(
            page_favicon_of(coordinator.as_ref(), &profile, page),
            Some(Favicon::Template {
                inker: FaviconInker::DarkClassic(shown),
                ..
            }) if Arc::ptr_eq(&shown, &contrast)
        ));
    }

    #[test]
    fn a_colorful_page_icon_replaces_the_dark_shape_after_cache_rollover() {
        use ardia_ui::primitives::favicon::{Favicon, FaviconInker, page_favicon_of};

        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_ui::mock::fresh_state(),
            ardia_state::ids::IdGen::with_launch("page-icons"),
        ));
        let coordinator = AppCoordinator::new(
            store,
            Arc::new(ardia_engine::MockBrowserEngine::started()),
            crate::coordinator::CoordinatorConfig::default(),
        );
        let profile = ProfileId::default_profile();
        let page = "https://a.example/";
        let key = page_icon_key(&profile, page);
        let dark = page_icon_fixture([8, 8, 8, 255], [0, 0, 0, 0]);
        coordinator
            .bridge
            .lock()
            .remember_page_icon(key.clone(), Some(dark));
        assert!(matches!(
            page_favicon_of(coordinator.as_ref(), &profile, page),
            Some(Favicon::Template {
                inker: FaviconInker::DarkClassic(_),
                ..
            })
        ));
        {
            let mut bridge = coordinator.bridge.lock();
            for n in 1..MAX_PAGE_ICONS {
                bridge.page_icons.insert(format!("page-{n}"), None);
            }
        }
        assert!(
            coordinator
                .page_favicon(&profile, "https://b.example/")
                .is_none()
        );
        assert!(coordinator.page_favicon(&profile, page).is_none());

        let replacement = page_icon_fixture([255, 0, 0, 255], [0, 0, 255, 255]);
        let image = Arc::clone(&replacement.image);
        let inked = inked_page_icon_key(&key);
        coordinator
            .bridge
            .lock()
            .remember_page_icon(key, Some(replacement));
        assert!(matches!(
            page_favicon_of(coordinator.as_ref(), &profile, page),
            Some(Favicon::Image(shown)) if Arc::ptr_eq(&shown, &image)
        ));
        assert!(coordinator.bridge.lock().icons.get(&inked).is_none());
    }

    fn page_icon_fixture(left: [u8; 4], right: [u8; 4]) -> favicons::IconEntry {
        let image =
            image::RgbaImage::from_fn(8, 8, |x, _| image::Rgba(if x < 4 { left } else { right }));
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        favicons::prepare(png.get_ref()).unwrap()
    }

    #[test]
    fn page_icon_replies_decode_and_skip_garbage() {
        let png = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3]);
        let answer = json!({ "pages": {
            "https://a.example/": { "png": png, "icon": "https://a.example/i.png" },
            "https://b.example/": { "png": "@@@" },
            "https://c.example/": {}
        }});
        let found = page_icons_from(&answer);
        assert_eq!(found.len(), 1);
        assert_eq!(found["https://a.example/"], vec![1, 2, 3]);
        assert!(page_icons_from(&json!({})).is_empty());
        assert_eq!(page_key("https://a.example/x#top"), "https://a.example/x");
    }

    #[test]
    fn page_icon_keys_drop_the_fragment_and_name_the_profile() {
        let profile = ProfileId::new("p1");
        assert_eq!(
            page_icon_key(&profile, "https://a.example/x#top"),
            "p1|https://a.example/x"
        );
        assert_eq!(
            inked_page_icon_key("p1|https://a.example/x"),
            "page|p1|https://a.example/x"
        );
    }

    #[test]
    fn pages_asked_before_the_profile_opened_are_asked_again() {
        let profile = ProfileId::default_profile();
        let image = Arc::new(Image::from_bytes(gpui::ImageFormat::Png, vec![1]));
        let mut asked = HashMap::new();
        asked.insert(page_icon_key(&profile, "https://a.example/"), None);
        asked.insert(
            page_icon_key(&profile, "https://b.example/"),
            Some(PageIcon {
                image,
                dark_contrast: None,
            }),
        );
        forget_unanswered(
            &mut asked,
            &profile,
            &["https://a.example/".into(), "https://b.example/".into()],
        );
        assert!(!asked.contains_key(&page_icon_key(&profile, "https://a.example/")));
        assert!(asked.contains_key(&page_icon_key(&profile, "https://b.example/")));
    }
}
