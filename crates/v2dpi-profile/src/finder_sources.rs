use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use url::Url;

const DEFAULT_FEEDS: &[&str] = &[
    "https://raw.githubusercontent.com/0xRadikal/Free-v2ray-Configs/main/verified/configs.txt",
    "https://raw.githubusercontent.com/VovaplusEXP/p-configs/main/Splitted-By-Protocol-Secure/vless.txt",
    "https://raw.githubusercontent.com/luxxuria/harvester/main/speed_tested.txt",
    "https://raw.githubusercontent.com/luxxuria/harvester/main/ping_tested.txt",
    "https://raw.githubusercontent.com/Danialsamadi/v2go/main/AllConfigsSub.txt",
    "https://raw.githubusercontent.com/MatinGhanbari/v2ray-configs/main/subscriptions/filtered/subs/vless.txt",
];

/// The editor and the worker share the same text, including blank lines and disabled URLs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "StoredSources", rename_all = "camelCase")]
pub struct FinderSources {
    pub source_text: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct StoredSources {
    source_text: Option<String>,
    source_list: Option<Vec<StoredRow>>,
    public_sources: Option<bool>,
    sources: String,
}

#[derive(Deserialize)]
struct StoredRow {
    url: String,
    enabled: bool,
}

impl From<StoredSources> for FinderSources {
    fn from(stored: StoredSources) -> Self {
        if let Some(source_text) = stored.source_text {
            return Self { source_text };
        }
        let rows = stored.source_list.unwrap_or_else(|| {
            let custom = stored.sources.lines().map(|line| (line.trim(), true));
            let presets = DEFAULT_FEEDS
                .iter()
                .map(|&url| (url, stored.public_sources.unwrap_or(true)));
            let mut seen = HashSet::new();
            custom
                .chain(presets)
                .filter(|(url, _)| !url.is_empty() && seen.insert(*url))
                .map(|(url, enabled)| StoredRow {
                    url: url.into(),
                    enabled,
                })
                .collect()
        });
        let source_text = rows
            .into_iter()
            .map(|row| {
                if row.enabled {
                    row.url
                } else {
                    format!("# {}", row.url)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self { source_text }
    }
}

impl Default for FinderSources {
    fn default() -> Self {
        StoredSources::default().into()
    }
}

impl FinderSources {
    pub fn active(&self) -> impl Iterator<Item = &str> {
        let mut seen = HashSet::new();
        self.source_text
            .lines()
            .map(str::trim)
            .filter(move |url| !url.is_empty() && !url.starts_with('#') && seen.insert(*url))
    }

    pub fn validate(&self) -> Result<()> {
        // Allow the six original feeds and comment markers in addition to the old custom-list limits.
        ensure!(
            self.source_text.len() <= 256 * 1024 + 8192
                && self.source_text.lines().count() <= 2048 + DEFAULT_FEEDS.len(),
            "Слишком большой список источников"
        );
        for (index, line) in self.source_text.lines().enumerate() {
            let url = line.trim();
            if !url.is_empty() && !url.starts_with('#') {
                ensure!(
                    valid_address(url),
                    "Строка {}. Укажите HTTPS-подписку или ссылку vless://.",
                    index + 1
                );
            }
        }
        ensure!(
            self.active()
                .filter(|url| url.starts_with("https://"))
                .count()
                <= 24 + DEFAULT_FEEDS.len(),
            "Одновременно можно использовать до 30 HTTPS-подписок"
        );
        Ok(())
    }
}

fn valid_address(raw: &str) -> bool {
    if raw.chars().any(char::is_control)
        || raw
            .split('#')
            .next()
            .unwrap_or_default()
            .chars()
            .any(char::is_whitespace)
    {
        return false;
    }
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    url.has_host()
        && url.password().is_none()
        && ((raw.starts_with("https://") && url.username().is_empty())
            || (raw.starts_with("vless://")
                && !url.username().is_empty()
                && url.port().is_some_and(|p| p > 0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_state_preserves_custom_feeds_and_public_opt_out() {
        for enabled in [false, true] {
            let custom = "https://example.com/feed";
            let sources: FinderSources = serde_json::from_value(json!({"sources":format!("{custom}\n{}\n{custom}",DEFAULT_FEEDS[0]),"publicSources":enabled})).unwrap();
            assert_eq!(sources.source_text.lines().count(), 7);
            assert_eq!(sources.active().count(), if enabled { 7 } else { 2 });
            assert_eq!(sources.active().next(), Some(custom));
            assert_eq!(
                sources
                    .source_text
                    .lines()
                    .last()
                    .unwrap()
                    .starts_with("# "),
                !enabled
            );
        }
    }

    #[test]
    fn empty_text_wins_over_all_legacy_fields() {
        let list: FinderSources = serde_json::from_value(json!({
            "sourceText":"", "sourceList":[{"url":"https://example.com/old","enabled":true}],
            "publicSources":true, "sources":"https://example.com/other"
        }))
        .unwrap();
        assert!(list.source_text.is_empty());
        assert!(list.active().next().is_none());
        assert!(list.validate().is_ok());
    }

    #[test]
    fn old_rows_keep_their_order_and_enabled_state() {
        let list: FinderSources = serde_json::from_value(json!({"sourceList":[
            {"url":"https://example.com/a","enabled":false},{"url":"https://example.com/b","enabled":true}
        ]})).unwrap();
        assert_eq!(
            list.source_text,
            "# https://example.com/a\nhttps://example.com/b"
        );
        assert_eq!(list.active().collect::<Vec<_>>(), ["https://example.com/b"]);
    }

    #[test]
    fn comments_and_duplicates_are_preserved_but_fetched_only_once() {
        let url = "vless://id@example.com:443#My server";
        let text = format!("  # https://example.com/off\n\n{url}\n{url}\n# note\n");
        let list = FinderSources {
            source_text: text.clone(),
        };
        assert_eq!(list.active().collect::<Vec<_>>(), [url]);
        assert!(list.validate().is_ok());
        assert_eq!(serde_json::to_value(&list).unwrap()["sourceText"], text);
        let invalid = FinderSources {
            source_text: "# note\n \nhttp://example.com/test".into(),
        };
        assert!(invalid
            .validate()
            .unwrap_err()
            .to_string()
            .contains("Строка 3."));
    }
}
