//! Zero-overhead bilingual UI translation helper (`zh-CN` / `en-US`).

use coolview_app::AppLanguage;

/// Selects the localized static string for a resolved [`AppLanguage`].
#[inline]
pub const fn t(lang: AppLanguage, zh: &'static str, en: &'static str) -> &'static str {
    if lang.is_zh() { zh } else { en }
}
