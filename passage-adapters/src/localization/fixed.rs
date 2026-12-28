use crate::error::Result;
use crate::localization::LocalizationAdapter;
use crate::metrics;
use std::collections::HashMap;
use tokio::time::Instant;
use tracing::{debug, trace, warn};

/// The name of the adapter. It is primarily used for logging and metrics.
const ADAPTER_TYPE: &str = "fixed_localization_adapter";

/// Localization adapter backed by an in-memory message map.
///
/// When a locale does not have a message, the adapter falls back to progressively shorter locale prefixes
/// (e.g. `"en_us"` → `"en"`) and ultimately to `default_locale`. Case does not matter, and `-` is the
/// same as `_`. If the key is still not found, the
/// key itself is returned as the message.
///
/// Params are substituted into the template by their name wrapped in curly braces, so the param
/// `("preferred", "1.21.5")` replaces every occurrence of `{preferred}`. Placeholders without a
/// matching param are left in the message as-is.
#[derive(Debug)]
pub struct FixedLocalizationAdapter {
    default_locale: String,
    messages: HashMap<String, HashMap<String, String>>,
    warn_unknown_keys: bool,
}

impl FixedLocalizationAdapter {
    /// Creates a new `FixedLocalizationAdapter`.
    ///
    /// `ignore_not_found` controls whether a warning is logged when a key has no translation.
    pub fn new(
        default_locale: String,
        messages: HashMap<String, HashMap<String, String>>,
        ignore_not_found: bool,
    ) -> Self {
        // Several spellings of a locale are merged. The one that clients report comes last, so that
        // its messages win, and the others have a fixed order.
        let mut spellings: Vec<_> = messages.into_iter().collect();
        spellings.sort_by_cached_key(|(locale, _)| {
            (*locale == normalize_locale(locale), locale.clone())
        });
        let mut messages: HashMap<String, HashMap<String, String>> = HashMap::new();
        for (locale, texts) in spellings {
            messages
                .entry(normalize_locale(&locale))
                .or_default()
                .extend(texts);
        }
        Self {
            default_locale: normalize_locale(&default_locale),
            messages,
            warn_unknown_keys: ignore_not_found,
        }
    }

    /// Splits a locale string into its language and country parts (splitting by `_`) with decreasing
    /// precision and adds them to the given vector.
    ///
    /// For example, the locale `en_US` is converted into the vector elements `["en_US", "en"]`.
    fn append_locale<'a>(&self, locale: &'a str, locales: &mut Vec<&'a str>) {
        // get all occurrences of '_' in the locale string
        let indices = locale
            .match_indices('_')
            .map(|x| x.0)
            .collect::<Vec<usize>>();

        // build decreasing slices
        locales.push(locale);
        for i in indices.iter().rev() {
            locales.push(&locale[..*i]);
        }
    }
}

/// Brings a locale into the form that clients report, such as `zh_cn` for `zh-CN`.
fn normalize_locale(locale: &str) -> String {
    locale.to_lowercase().replace('-', "_")
}

impl Default for FixedLocalizationAdapter {
    fn default() -> Self {
        Self {
            default_locale: "en_us".to_string(),
            messages: HashMap::new(),
            warn_unknown_keys: false,
        }
    }
}

impl LocalizationAdapter for FixedLocalizationAdapter {
    #[tracing::instrument(level = "info", skip_all, fields(adapter = ADAPTER_TYPE))]
    async fn localize(
        &self,
        locale: Option<&str>,
        key: &str,
        params: &[(&'static str, String)],
    ) -> Result<String> {
        trace!("localizing fixed");
        let start = Instant::now();

        // get locales to check in order (e.g., 'de_DE' -> 'de', -> 'en_US' -> 'en')
        let locale = locale.map_or_else(|| self.default_locale.clone(), normalize_locale);
        let mut locales = vec![];
        self.append_locale(&locale, &mut locales);
        self.append_locale(&self.default_locale, &mut locales);
        debug!(locales = ?locales, "build locales");

        // A locale may lack some messages, such as a regional one that only changes a few.
        let template = locales
            .iter()
            .filter_map(|locale| self.messages.get(*locale))
            .find_map(|messages| messages.get(key));

        let Some(template) = template else {
            if self.warn_unknown_keys {
                warn!(key = key, locales = ?locales, "cannot find key");
            }
            metrics::adapter_duration::record(ADAPTER_TYPE, start);
            return Ok(key.to_string());
        };

        let mut message = template.clone();
        for (param_key, param_val) in params {
            message = message.replace(&format!("{{{param_key}}}"), param_val);
        }
        metrics::adapter_duration::record(ADAPTER_TYPE, start);
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An adapter with one message, `key`, which is the name its locale was configured under.
    fn adapter(default_locale: &str, locales: &[&str]) -> FixedLocalizationAdapter {
        let messages = locales
            .iter()
            .map(|locale| {
                let messages = HashMap::from([("key".to_owned(), (*locale).to_owned())]);
                ((*locale).to_owned(), messages)
            })
            .collect();
        FixedLocalizationAdapter::new(default_locale.to_owned(), messages, true)
    }

    async fn localize(adapter: &FixedLocalizationAdapter, locale: Option<&str>) -> String {
        adapter
            .localize(locale, "key", &[])
            .await
            .expect("the adapter does not fail")
    }

    #[tokio::test]
    async fn a_locale_is_found_however_it_is_written() {
        let adapter = adapter("en_US", &["en", "zh-CN", "de_AT"]);
        assert_eq!(localize(&adapter, Some("zh_cn")).await, "zh-CN");
        assert_eq!(localize(&adapter, Some("de_at")).await, "de_AT");
        assert_eq!(localize(&adapter, Some("en_gb")).await, "en");
        assert_eq!(localize(&adapter, Some("fr_fr")).await, "en");
        assert_eq!(localize(&adapter, None).await, "en");
    }

    #[tokio::test]
    async fn the_default_locale_is_found_however_it_is_written() {
        let adapter = adapter("zh-CN", &["zh_cn"]);
        assert_eq!(localize(&adapter, None).await, "zh_cn");
    }

    #[tokio::test]
    async fn a_locale_without_the_message_is_passed_over() {
        let messages = [("en", "key"), ("de", "key"), ("de-DE", "other")].map(|(locale, key)| {
            (
                locale.to_owned(),
                [(key.to_owned(), locale.to_owned())].into(),
            )
        });
        let adapter = FixedLocalizationAdapter::new("en".to_owned(), messages.into(), true);
        assert_eq!(localize(&adapter, Some("de_de")).await, "de");
    }

    #[tokio::test]
    async fn the_spelling_of_the_client_wins_over_others() {
        let adapter = adapter("en", &["DE-DE", "de_de", "de-DE"]);
        assert_eq!(localize(&adapter, Some("de_de")).await, "de_de");
    }

    #[test]
    fn messages_of_several_spellings_are_merged() {
        let messages = [("de-DE", "a"), ("DE-DE", "b")]
            .map(|(locale, key)| (locale.to_owned(), [(key.to_owned(), key.to_owned())].into()));
        let adapter = FixedLocalizationAdapter::new("en".to_owned(), messages.into(), true);
        for key in ["a", "b"] {
            assert_eq!(adapter.messages["de_de"][key], key);
        }
    }
}
