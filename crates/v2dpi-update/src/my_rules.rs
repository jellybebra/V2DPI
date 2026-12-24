//! Rebuild personal rules on top of a signed profile. Never patch a user's JSON.
use crate::catalog::Catalog;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use v2dpi_profile::strategies::{presets, strategy_id};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub domain: String,
    pub outbound: Exit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Exit {
    Direct,
    Warp,
    Vless,
    Zapret,
}

pub fn valid_domain(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        && host
            .rsplit('.')
            .next()
            .is_some_and(|s| s.bytes().any(|c| c.is_ascii_lowercase()))
        && ![
            "local",
            "localhost",
            "internal",
            "home.arpa",
            "lan",
            "onion",
        ]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}
fn list(v: &mut Value) -> Result<&mut Vec<Value>> {
    v.as_array_mut().context("Повреждён список правил профиля")
}

impl Catalog {
    pub(crate) fn apply_overrides(&self, doc: &mut Value, rules: &[Rule]) -> Result<()> {
        ensure!(rules.len() <= 256, "Допускается до 256 личных правил");
        let mut ordered: Vec<_> = rules.iter().collect();
        ordered.sort_by_key(|r| {
            std::cmp::Reverse((r.domain.len(), r.port.is_some(), r.network.is_some()))
        });
        let mut seen = HashSet::new();
        let mut routes = vec![];
        let mut dns = vec![];
        let mut sections = vec![];
        let mut trial_domains = HashSet::new();
        // The probe varies only the hostname. Extract the flag sets once, even
        // when importing many domains, without retaining whole profile copies.
        let mut strategies = std::collections::HashMap::new();
        if rules.iter().any(|r| r.outbound == Exit::Zapret) {
            for preset in presets("example.org", 443)? {
                let args = preset["dpiArguments"]
                    .as_array()
                    .context("Нет аргументов zapret")?;
                strategies.insert(strategy_id(args), args[2..].to_vec());
            }
        }
        for r in ordered {
            ensure!(
                valid_domain(&r.domain),
                "Укажите публичный домен без пути и порта"
            );
            ensure!(
                matches!(r.network.as_deref(), None | Some("tcp" | "udp")) && r.port != Some(0),
                "Проверьте протокол и порт"
            );
            ensure!(
                seen.insert((&r.domain, &r.network, r.port)),
                "Дублирующееся правило для {}",
                r.domain
            );
            let mut rule = json!({"domain_suffix":r.domain,"outbound":r.outbound});
            if let Some(port) = r.port {
                rule["port"] = port.into();
            }
            if let Some(network) = &r.network {
                rule["network"] = json!(network);
            }
            let server = match r.outbound {
                Exit::Direct => "direct-doh",
                Exit::Vless => "vless-dns",
                Exit::Warp => "warp-doh",
                Exit::Zapret => {
                    ensure!(
                        r.network.is_none() && r.port.is_none(),
                        "Подбор доступен для HTTPS"
                    );
                    let key = r.strategy.as_deref().context("Выберите стратегию zapret")?;
                    let flags = strategies
                        .get(key)
                        .context("Стратегия недоступна. Повторите подбор")?;
                    trial_domains.insert(&r.domain);
                    sections.push(json!("--filter-tcp=443"));
                    sections.push(json!(format!("--hostlist-domains=^{}", r.domain)));
                    sections.extend_from_slice(flags);
                    sections.push(json!("--new"));
                    // Only the exact tested hostname and TCP/443 have been probed.
                    routes.push(json!({"domain":r.domain,"network":"udp","port":443,"action":"reject","no_drop":true}));
                    rule = json!({"domain":r.domain,"network":"tcp","port":443,"outbound":"dpi"});
                    "direct-doh"
                }
            };
            ensure!(
                r.outbound == Exit::Zapret || r.strategy.is_none(),
                "Стратегия требует zapret"
            );
            routes.push(rule);
            // DNS has no port or transport. Narrow rules must not redirect all queries.
            if r.port.is_some() || r.network.is_some() {
                continue;
            }
            let servers = list(&mut doc["dns"]["servers"])?;
            if !servers.iter().any(|s| s["tag"] == server) {
                let source = self
                    .profiles
                    .iter()
                    .find_map(|p| {
                        p.document["dns"]["servers"]
                            .as_array()?
                            .iter()
                            .find(|s| s["tag"] == server)
                    })
                    .context("Нет DNS для выбранного маршрута")?;
                servers.push(source.clone());
            }
            let mut query = json!({"action":"route","query_type":"A","server":server});
            query[if r.outbound == Exit::Zapret {
                "domain"
            } else {
                "domain_suffix"
            }] = json!(r.domain);
            dns.push(query);
        }
        ensure!(
            !rules
                .iter()
                .any(|r| trial_domains.contains(&r.domain)
                    && (r.network.is_some() || r.port.is_some())),
            "Для домена с подобранным обходом уже есть правило порта или протокола"
        );
        if !sections.is_empty() {
            let local = self
                .profiles
                .iter()
                .find(|p| p.id == "direct-zapret")
                .context("Нет шаблона zapret")?;
            for (key, value) in local.document["lists"].as_object().context("Нет списков")?
            {
                doc["lists"]
                    .as_object_mut()
                    .context("Нет списков")?
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
            let args = list(&mut doc["dpiArguments"])?;
            let pos = args
                .iter()
                .take_while(|v| v.as_str().is_some_and(|s| s.starts_with("--ipcache-")))
                .count();
            args.splice(pos..pos, sections);
        }
        let base = list(&mut doc["routing"]["rules"])?;
        let sniff = base
            .iter()
            .position(|v| v["action"] == "sniff")
            .context("Нет распознавания доменов")?;
        // Like the built-in site exceptions, handle both names known from
        // reverse DNS and names first discovered by sniffing. Preserve the
        // original positions of all LAN, process and site exceptions.
        let early = base[..sniff].iter().position(|v| {
            ["domain", "domain_suffix", "domain_regex"]
                .iter()
                .any(|k| v.get(k).is_some())
        });
        if let Some(index) = early {
            base.splice(index..index, routes.iter().cloned());
        }
        let after = sniff + 1 + if early.is_some() { routes.len() } else { 0 };
        base.splice(after..after, routes);
        list(&mut doc["dns"]["rules"])?.splice(..0, dns);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog, routes::Routes};

    fn configured(rows: Value) -> Routes {
        Routes {
            my_rules: serde_json::from_value(rows).unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn overrides_survive_new_catalog_but_do_not_mutate_the_templates() {
        let mut catalog = catalog::bundled();
        let original = catalog
            .built_in("", Some(Routes::default()))
            .unwrap()
            .entry
            .document;
        let choice = configured(json!([
            {"domain":"example.org","outbound":"warp"},
            {"domain":"api.example.org","outbound":"direct"},
            {"domain":"api.example.org","network":"tcp","port":443,"outbound":"vless"},
            {"domain":"chatgpt.com","outbound":"direct"},
            {"domain":"githubassets.com","outbound":"vless"}
        ]));
        let built = catalog.built_in("", Some(choice.clone())).unwrap();
        let stored = serde_json::to_string(&built.routes).unwrap();
        assert_eq!(choice, built.routes);
        let doc = &built.entry.document;
        assert!(doc.get("myRules").is_none());
        v2dpi_profile::validation::parse(&doc.to_string()).unwrap();
        let rules = doc["routing"]["rules"].as_array().unwrap();
        let index = |k: &str, v: &str| rules.iter().position(|r| r[k] == v).unwrap();
        let start = index("action", "sniff") + 1;
        assert!(rules[..start].iter().any(|r| r["ip_is_private"] == true));
        assert_eq!(rules[start]["domain_suffix"], "githubassets.com");
        let before = index("domain_suffix", "githubassets.com");
        assert!(before < start - 1);
        assert!(rules[..before].iter().any(|r| r["ip_is_private"] == true));
        assert_eq!(&rules[before..before + 5], &rules[start..start + 5]);
        let mut restored = rules.clone();
        restored.drain(start..start + 5);
        restored.drain(before..before + 5);
        assert_eq!(restored, *original["routing"]["rules"].as_array().unwrap());
        let api = index("domain_suffix", "api.example.org");
        assert_eq!(rules[api]["outbound"], "vless");
        assert_eq!(rules[api + 1]["outbound"], "direct");
        assert!(api + 1 < index("domain_suffix", "example.org"));
        let dns = doc["dns"]["rules"].as_array().unwrap();
        assert_eq!(
            dns.iter()
                .find(|r| r["domain_suffix"] == "api.example.org")
                .unwrap()["server"],
            "direct-doh"
        );
        for name in ["warp-doh", "vless-dns", "direct-doh"] {
            assert_eq!(
                doc["dns"]["servers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|v| v["tag"] == name)
                    .count(),
                1
            );
        }
        let removed = catalog.built_in("", Some(Routes::default())).unwrap();
        assert_eq!(removed.entry.document, original);
        catalog.revision += 1;
        for entry in &mut catalog.profiles {
            entry.document["routing"]["rules"]
                .as_array_mut()
                .unwrap()
                .push(json!({"domain":"new.example.net","outbound":"direct"}));
        }
        let updated = catalog
            .built_in("", Some(serde_json::from_str(&stored).unwrap()))
            .unwrap();
        assert_eq!(updated.routes, choice);
        let new_rules = updated.entry.document["routing"]["rules"]
            .as_array()
            .unwrap();
        assert!(new_rules.iter().any(|r| r["domain"] == "new.example.net"));
        assert_eq!(&rules[start..start + 5], &new_rules[start..start + 5]);
    }

    #[test]
    fn picked_strategy_is_scoped_and_reversible_even_on_a_tunnel_template() {
        let catalog = catalog::bundled();
        let domain = "example.org";
        let preset = presets(domain, 443).unwrap().remove(0);
        let flags = preset["dpiArguments"].as_array().unwrap();
        let rows = json!([{"domain":domain,"outbound":"zapret","strategy":strategy_id(flags)}]);
        for key in [
            "all-vless",
            "all-except-ru-vless",
            "direct-zapret",
            "warp-zapret",
            "blocked",
        ] {
            let mut routes = catalog
                .built_in(&format!("recommended:{key}"), None)
                .unwrap()
                .routes;
            let original = catalog
                .built_in("", Some(routes.clone()))
                .unwrap()
                .entry
                .document;
            routes.my_rules = configured(rows.clone()).my_rules;
            let doc = catalog.built_in("", Some(routes)).unwrap().entry.document;
            assert_eq!(doc["routing"]["final"], original["routing"]["final"]);
            let args = doc["dpiArguments"].as_array().unwrap();
            assert!(args.windows(flags.len()).any(|w| w == flags));
            assert_eq!(doc["dns"]["rules"][0]["domain"], domain);
            let one = doc["routing"]["rules"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["domain"] == domain)
                .collect::<Vec<_>>();
            assert!(matches!(one.len(), 2 | 4));
            assert_eq!(one[0]["action"], "reject");
            assert_eq!(one[1]["outbound"], "dpi");
            v2dpi_profile::validation::parse(&doc.to_string()).unwrap();
        }
    }

    #[test]
    fn reject_invalid_overrides_before_activation() {
        for value in [
            "127.0.0.1",
            "localhost",
            "lan.local",
            "home.arpa",
            "a..b",
            "ab-c.",
            "--bad.example",
            "a.example/",
            "*.example.org",
            "a.example\n--new",
            "a.b:443",
            "a.b,evil.org",
        ] {
            assert!(!valid_domain(value), "{value}");
        }
        for rows in [
            json!([{"domain":"example.org","outbound":"zapret","strategy":"bad"}]),
            json!([{"domain":"example.org","outbound":"direct","port":0}]),
            json!([{"domain":"example.org","outbound":"warp","network":"other"}]),
            json!([{"domain":"example.org","outbound":"direct"},{"domain":"example.org","outbound":"vless"}]),
        ] {
            assert!(catalog::bundled()
                .built_in("", Some(configured(rows)))
                .is_err());
        }
    }
}
