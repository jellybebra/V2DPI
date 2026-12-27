//! Compose one editable document from the installed signed catalog. The choices
//! belong to app settings, never to the portable profile format.
use crate::catalog::{Catalog, Entry, MANAGED_PREFIX};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LegacyScope {
    #[default]
    Services,
    ExceptRu,
    All,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Other {
    #[default]
    Zapret,
    #[serde(rename = "mixedWarp")]
    MixedWarp,
    #[serde(rename = "mixedProton")]
    MixedProton,
    Mixed,
    Warp,
    Vless,
    Proton,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    #[default]
    Zapret,
    Warp,
    Vless,
    Proton,
}

impl Service {
    fn tag(self) -> &'static str {
        match self {
            Self::Zapret => "dpi",
            Self::Warp => "warp",
            Self::Vless => "vless",
            Self::Proton => "proton",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WireGuardHop {
    // Older settings used this field both as a selector and a Proton-enabled flag.
    #[serde(alias = "vless")]
    Warp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrafficRoute {
    #[default]
    Direct,
    Warp,
    Vless,
    Proton,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Telegram {
    #[default]
    Ws,
    Vless,
    Warp,
    Proton,
}

// Only exits supported by the Telegram bridge. A missing choice follows the
// catalog, including profiles saved before the separate selector existed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TelegramFallback {
    Direct,
    Warp,
    Vless,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ForeignExit {
    #[default]
    Vless,
    Proton,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Routes {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub my_rules: Vec<crate::my_rules::Rule>,
    // Only present in settings saved by builds with the mode selector.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<LegacyScope>,
    #[serde(default)]
    pub ru: TrafficRoute,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wireguard_via: Option<WireGuardHop>,
    // Older builds stored ChatGPT's selection in wireguardVia alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chatgpt: Option<ForeignExit>,
    #[serde(default)]
    pub foreign: ForeignExit,
    pub youtube: Service,
    pub discord: Service,
    pub meta: Service,
    pub twitter: Service,
    // Read the retired AI selector from old settings, never send it to the UI.
    #[serde(skip_serializing)]
    pub ai: Option<TrafficRoute>,
    pub telegram: Telegram,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telegram_fallback: Option<TelegramFallback>,
    pub other: Other,
    pub remaining: TrafficRoute,
}

#[derive(Clone, Serialize)]
pub struct BuiltIn {
    pub revision: u64,
    pub entry: Entry,
    pub routes: Routes,
    // Read-only label for Auto, computed from the actual composed policy.
    #[serde(rename = "telegramAuto", skip_serializing_if = "Option::is_none")]
    pub telegram_auto: Option<String>,
}

impl Routes {
    pub fn uses_proton(&self) -> bool {
        self.chatgpt == Some(ForeignExit::Proton)
            || self.foreign == ForeignExit::Proton
            || [self.youtube, self.discord, self.meta, self.twitter].contains(&Service::Proton)
            || self.telegram == Telegram::Proton
            || matches!(self.other, Other::Proton | Other::MixedProton)
            || self.ru == TrafficRoute::Proton
            || self.remaining == TrafficRoute::Proton
    }

    fn full_vless(ru: TrafficRoute) -> Self {
        Self {
            scope: None,
            my_rules: Vec::new(),
            ru,
            wireguard_via: None,
            chatgpt: None,
            foreign: ForeignExit::Vless,
            youtube: Service::Vless,
            discord: Service::Vless,
            meta: Service::Vless,
            twitter: Service::Vless,
            ai: None,
            telegram: Telegram::Vless,
            telegram_fallback: None,
            other: Other::Vless,
            remaining: TrafficRoute::Vless,
        }
    }

    fn legacy(id: &str) -> Option<Self> {
        let mut routes = Self::default();
        match id {
            "direct-zapret" => (),
            "warp-zapret" => {
                routes.ru = TrafficRoute::Warp;
                routes.remaining = TrafficRoute::Warp;
                routes.telegram = Telegram::Warp;
            }
            "youtube-3ggl-direct" | "discord-vless" | "telegram-ws" => {
                routes.other = Other::Mixed;
                if id == "discord-vless" {
                    routes.discord = Service::Vless;
                }
                if id != "telegram-ws" {
                    routes.telegram = Telegram::Vless;
                }
            }
            "blocked" => {
                routes = Self::full_vless(TrafficRoute::Direct);
                routes.remaining = TrafficRoute::Direct;
            }
            "all-except-ru-vless" => routes = Self::full_vless(TrafficRoute::Direct),
            "all-vless" => routes = Self::full_vless(TrafficRoute::Vless),
            _ => return None,
        }
        Some(routes)
    }
}

impl Catalog {
    fn source(&self, id: &str) -> Result<&Entry> {
        self.profiles
            .iter()
            .find(|e| e.id == id)
            .with_context(|| format!("В каталоге нет правил {id}"))
    }

    pub fn built_in(&self, key: &str, mut routes: Option<Routes>) -> Result<BuiltIn> {
        // Compose the base first, so service overrides do not change the
        // full-tunnel template or its LAN exceptions.
        let overrides = routes
            .as_mut()
            .map(|r| std::mem::take(&mut r.my_rules))
            .unwrap_or_default();
        // A dormant preference must not defeat full-tunnel template matching.
        let fallback = routes.as_mut().and_then(|r| r.telegram_fallback.take());
        let (chatgpt, foreign) = if let Some(r) = &mut routes {
            let hop = r.wireguard_via.take();
            let legacy = if hop.is_some() && !r.uses_proton() {
                ForeignExit::Proton
            } else {
                ForeignExit::Vless
            };
            (
                r.chatgpt.take().unwrap_or(legacy),
                std::mem::take(&mut r.foreign),
            )
        } else {
            (ForeignExit::Vless, ForeignExit::Vless)
        };
        let (mut entry, mut routes) = if let Some(mut routes) = routes {
            if let Some(scope) = routes.scope.take() {
                match scope {
                    LegacyScope::Services => routes.ru = routes.remaining,
                    LegacyScope::ExceptRu => routes = Routes::full_vless(TrafficRoute::Direct),
                    LegacyScope::All => routes = Routes::full_vless(TrafficRoute::Vless),
                }
            }
            routes.ai = None;
            // Keep the full-tunnel templates' DNS and LAN exceptions.
            let mut document = if routes == Routes::full_vless(TrafficRoute::Vless) {
                self.source("all-vless")?.document.clone()
            } else if routes == Routes::full_vless(TrafficRoute::Direct) {
                self.source("all-except-ru-vless")?.document.clone()
            } else {
                self.services(routes.clone())?
            };
            document["name"] = json!("Встроенный профиль");
            (
                Entry {
                    id: "configured".into(),
                    document,
                },
                routes,
            )
        } else {
            let id = key.strip_prefix(MANAGED_PREFIX).unwrap_or("direct-zapret");
            let routes = Routes::legacy(id).context("Неизвестный встроенный профиль")?;
            (self.source(id)?.clone(), routes)
        };
        // Full VLESS and the original mixed/blocked templates already use
        // VLESS for these sites. Split tunnels need priority over Russian IPs.
        if chatgpt == ForeignExit::Proton
            || foreign == ForeignExit::Proton
            || (entry.id == "configured" && routes != Routes::full_vless(TrafficRoute::Vless))
            || matches!(
                entry.id.as_str(),
                "direct-zapret" | "warp-zapret" | "all-except-ru-vless"
            )
        {
            let mixed = &self.source("youtube-3ggl-direct")?.document;
            let rules = array(&mut entry.document["routing"]["rules"])?;
            let sniff = rules
                .iter()
                .position(|r| r["action"] == "sniff")
                .context("Нет правила распознавания доменов")?;
            let [mut sites, mut gemini] = foreign_rules(mixed)?;
            let mut overrides = Vec::new();
            if chatgpt != foreign {
                let mut openai = sites.clone();
                array(&mut openai["domain_suffix"])?.retain(is_openai);
                ensure!(
                    contains(&openai["domain_suffix"], "chatgpt.com")
                        && contains(&openai["domain_suffix"], "openai.com"),
                    "В каталоге нет доменов ChatGPT"
                );
                array(&mut sites["domain_suffix"])?.retain(|name| !is_openai(name));
                if chatgpt == ForeignExit::Proton {
                    openai["outbound"] = json!("proton");
                }
                overrides.push(openai);
            }
            if foreign == ForeignExit::Proton {
                sites["outbound"] = json!("proton");
                gemini["outbound"] = json!("proton");
            }
            overrides.extend([sites, gemini]);
            rules.splice(sniff + 1..sniff + 1, overrides);
        }
        routes.foreign = foreign;
        routes.chatgpt = Some(chatgpt);
        if routes.uses_proton() {
            routes.wireguard_via = Some(WireGuardHop::Warp);
            self.bind_proton(&mut entry.document)?;
        } else {
            routes.chatgpt = None;
        }
        if !overrides.is_empty() {
            self.apply_overrides(&mut entry.document, &overrides)?;
            routes.my_rules = overrides;
        }
        routes.telegram_fallback = fallback;
        let mut telegram_auto = None;
        if routes.telegram == Telegram::Ws {
            let doc = &mut entry.document;
            telegram_auto = v2dpi_profile::transport::telegram_fallback(
                &doc["routing"],
                doc["telegramWsFallback"].as_str(),
            )
            .map(str::to_owned);
            if let Some(exit) = fallback {
                doc["telegramWsFallback"] = json!(exit);
            }
        }
        Ok(BuiltIn {
            revision: self.revision,
            entry,
            routes,
            telegram_auto,
        })
    }

    // Resolve the shared exit once, after service and region precedence has
    // been decided. Only the resulting wireguard-* tags leave the composer.
    fn bind_proton(&self, doc: &mut Value) -> Result<()> {
        let tag = json!("wireguard-warp");
        let mut resolver = self.source("all-vless")?.document["dns"]["servers"]
            .as_array()
            .and_then(|servers| servers.iter().find(|s| s["tag"] == "vless-dns"))
            .context("Нет DNS для туннеля")?
            .clone();
        resolver["tag"] = json!("wireguard-dns");
        resolver["detour"] = tag.clone();
        let mut dns_rules = Vec::new();
        for rule in array(&mut doc["routing"]["rules"])? {
            if rule["outbound"] != "proton" {
                continue;
            }
            rule["outbound"] = tag.clone();
            // An IP, process, port or protocol predicate cannot be represented
            // by a DNS query. Do not broaden such rules to all host lookups.
            if !rule.as_object().unwrap().keys().all(|k| {
                matches!(
                    k.as_str(),
                    "domain" | "domain_suffix" | "domain_regex" | "outbound"
                )
            }) {
                continue;
            }
            let mut dns = rule.clone();
            dns.as_object_mut().unwrap().remove("outbound");
            dns["action"] = json!("route");
            dns["query_type"] = json!("A");
            dns["server"] = json!("wireguard-dns");
            dns_rules.push(dns);
        }
        if doc["routing"]["final"] == "proton" {
            doc["routing"]["final"] = tag;
        }
        array(&mut doc["dns"]["servers"])?.push(resolver);
        array(&mut doc["dns"]["rules"])?.splice(..0, dns_rules);
        Ok(())
    }

    fn services(&self, options: Routes) -> Result<Value> {
        let local = &self.source("direct-zapret")?.document;
        let mixed = &self.source("youtube-3ggl-direct")?.document;
        let warp = &self.source("warp-zapret")?.document;
        let mut doc = match options.other {
            Other::Zapret if options.remaining == TrafficRoute::Warp => warp.clone(),
            Other::Zapret => local.clone(),
            Other::Mixed | Other::MixedWarp | Other::MixedProton => mixed.clone(),
            // Changing one service in a full tunnel must not restore unrelated
            // direct exceptions (Steam, Twitch, GitHub assets, etc.).
            Other::Vless if options.remaining == TrafficRoute::Vless => {
                self.source("all-vless")?.document.clone()
            }
            Other::Warp if options.remaining == TrafficRoute::Warp => {
                let mut all = self.source("all-vless")?.document.clone();
                all["dns"] = warp["dns"].clone();
                all["routing"]["default_domain_resolver"] =
                    warp["routing"]["default_domain_resolver"].clone();
                all["routing"]["final"] = warp["routing"]["final"].clone();
                all
            }
            Other::Proton if options.remaining == TrafficRoute::Proton => {
                let mut all = self.source("all-vless")?.document.clone();
                all["dns"] = local["dns"].clone();
                all
            }
            Other::Vless | Other::Warp | Other::Proton => self.source("blocked")?.document.clone(),
        };
        let other_proton = matches!(options.other, Other::Proton | Other::MixedProton);
        if other_proton || matches!(options.other, Other::Warp | Other::MixedWarp) {
            for rule in array(&mut doc["routing"]["rules"])? {
                if rule["outbound"] == "vless" {
                    rule["outbound"] = json!(if other_proton { "proton" } else { "warp" });
                }
            }
        }
        match options.remaining {
            TrafficRoute::Warp
                if matches!(
                    options.other,
                    Other::Vless
                        | Other::Mixed
                        | Other::MixedWarp
                        | Other::Proton
                        | Other::MixedProton
                ) =>
            {
                set_default(&mut doc, warp)?
            }
            TrafficRoute::Proton => {
                doc["routing"]["final"] = json!("proton");
                doc["routing"]["default_domain_resolver"] = json!("wireguard-dns");
                doc["dns"]["final"] = json!("wireguard-dns");
                for rule in dns_rules(&self.source("all-vless")?.document)? {
                    if rule["server"] == "direct-doh" && !dns_rules(&doc)?.contains(rule) {
                        array(&mut doc["dns"]["rules"])?.push(rule.clone());
                    }
                }
            }
            TrafficRoute::Vless if options.other != Other::Vless => {
                set_default(&mut doc, &self.source("all-vless")?.document)?
            }
            _ => {}
        }

        // Match voice traffic by process even when Discord connects by IP.
        let discord = &self.source("discord-vless")?.document;
        let mut process = find_rule(
            if options.discord == Service::Zapret {
                local
            } else {
                discord
            },
            |r| contains(&r["process_name"], "Discord.exe"),
        )?;
        let mut discord_domains = find_rule(discord, |r| {
            r["outbound"] == "vless" && contains(&r["domain_suffix"], "discord.com")
        })?;
        process["outbound"] = json!(options.discord.tag());
        discord_domains["outbound"] = process["outbound"].clone();
        let discord_names = discord_domains["domain_suffix"].clone();
        let mut service_rules = vec![discord_domains];

        let ws = find_rule(local, |r| r["outbound"] == "telegram-ws")?;
        let telegram_ips = find_rule(mixed, |r| r["ip_cidr"] == ws["ip_cidr"])?;
        let mut telegram_domains =
            find_rule(mixed, |r| contains(&r["domain_suffix"], "telegram.org"))?;
        array(&mut telegram_domains["domain_suffix"])?.retain(is_telegram);
        match options.telegram {
            Telegram::Ws => match options.other {
                Other::Zapret | Other::Proton | Other::MixedProton => (),
                Other::Warp | Other::MixedWarp => doc["telegramWsFallback"] = json!("warp"),
                Other::Mixed | Other::Vless => {
                    doc["telegramWsFallback"] =
                        self.source("telegram-ws")?.document["telegramWsFallback"].clone()
                }
            },
            Telegram::Vless | Telegram::Warp | Telegram::Proton => {
                let mut ips = telegram_ips.clone();
                let tag = match options.telegram {
                    Telegram::Warp => "warp",
                    Telegram::Proton => "proton",
                    _ => "vless",
                };
                telegram_domains["outbound"] = json!(tag);
                ips["outbound"] = json!(tag);
                service_rules.extend([telegram_domains, ips]);
            }
        }

        add_youtube(&mut doc, local, options.youtube, &mut service_rules)?;
        // Keep zapret's SNI rewrites and QUIC exceptions only for services
        // using it. In particular these must run before the broad domain rule.
        for (service, matches, special) in [
            (
                options.meta,
                is_meta as fn(&Value) -> bool,
                meta_rule as fn(&Value) -> bool,
            ),
            (options.twitter, is_twitter, twitter_rule),
        ] {
            if service == Service::Zapret {
                for rule in rules(local)?.iter().filter(|r| special(r)) {
                    if !service_rules.contains(rule) {
                        service_rules.push(rule.clone());
                    }
                }
            }
            let mut domains = find_rule(local, |r| contains(&r["domain_suffix"], "youtube.com"))?;
            array(&mut domains["domain_suffix"])?.retain(matches);
            domains["outbound"] = json!(service.tag());
            service_rules.push(domains);
        }
        // The Instagram static edge is pinned to local DNS only when Meta uses
        // zapret. Do not retain it if the user routes Meta through a tunnel.
        if options.meta != Service::Zapret {
            array(&mut doc["dns"]["rules"])?.retain(|r| {
                !(r["server"] == "direct-doh" && contains(&r["domain"], "static.cdninstagram.com"))
            });
        }
        if options.meta != Service::Vless
            && !(options.meta == Service::Zapret && options.other == Other::Mixed)
        {
            array(&mut doc["dns"]["rules"])?.retain(|r| r["server"] != "meta-vless");
            array(&mut doc["dns"]["servers"])?.retain(|s| s["tag"] != "meta-vless");
        }
        if matches!(options.other, Other::Vless | Other::Warp | Other::Proton)
            && [
                options.youtube,
                options.discord,
                options.twitter,
                options.meta,
            ]
            .contains(&Service::Zapret)
        {
            doc["dpiArguments"] = local["dpiArguments"].clone();
            doc["lists"] = local["lists"].clone();
        }

        let mut result = Vec::new();
        for mut rule in rules(&doc)?.iter().cloned() {
            if youtube_rule(&rule)
                || meta_rule(&rule)
                || twitter_rule(&rule)
                || contains(&rule["process_name"], "Discord.exe")
                || rule["outbound"] == "telegram-ws"
                || (rule["ip_cidr"] == telegram_ips["ip_cidr"] && options.telegram != Telegram::Ws)
            {
                continue;
            }
            if let Some(domains) = rule.get_mut("domain_suffix").and_then(Value::as_array_mut) {
                domains.retain(|d| {
                    !is_youtube(d)
                        && !is_meta(d)
                        && !is_twitter(d)
                        && !contains(&discord_names, d.as_str().unwrap_or_default())
                        && !is_foreign_site(d)
                        && (options.telegram == Telegram::Ws || !is_telegram(d))
                });
                if domains.is_empty() {
                    continue;
                }
            }
            if contains(&rule["domain"], "gemini.google.com") {
                let domains = array(&mut rule["domain"])?;
                domains.retain(|d| !is_gemini(d));
                if domains.is_empty() {
                    continue;
                }
            }
            // The broad port ranges also match unrelated WebRTC calls. A
            // tunnel for Discord belongs only to its process and host rules.
            if rule["network"] == "udp"
                && contains(&rule["port_range"], "19294:19344")
                && options.discord == Service::Zapret
            {
                rule["outbound"] = json!("dpi");
            }
            result.push(rule);
        }
        let private = result
            .iter()
            .position(|r| r["ip_is_private"] == true && r["outbound"] == "direct")
            .context("Нет исключения для локальной сети")?;
        result.insert(private + 1, process);
        if options.telegram == Telegram::Ws {
            result.insert(private + 2, ws);
        }
        let sniff = result
            .iter()
            .position(|r| r["action"] == "sniff")
            .context("Нет правила распознавания доменов")?;
        ensure!(sniff > private, "Неверный порядок правил профиля");
        let after_services = sniff + 1 + service_rules.len();
        result.splice(sniff + 1..sniff + 1, service_rules);
        if options.ru != options.remaining {
            self.add_region(&mut doc, &mut result, after_services, options.ru)?;
        }
        doc["routing"]["rules"] = Value::Array(result);
        Ok(doc)
    }

    fn add_region(
        &self,
        doc: &mut Value,
        result: &mut Vec<Value>,
        after_services: usize,
        route: TrafficRoute,
    ) -> Result<()> {
        let split = &self.source("all-except-ru-vless")?.document;
        let full = &self.source("all-vless")?.document;
        let local = find_rule(full, |r| contains(&r["domain_suffix"], "localhost"))?;
        let mut domains = find_rule(split, |r| contains(&r["domain_suffix"], "ru"))?;
        // The signed split profile groups local names with Russian ones.
        // Never send localhost, .local or home.arpa through either tunnel.
        array(&mut domains["domain_suffix"])?
            .retain(|name| !contains(&local["domain_suffix"], name.as_str().unwrap_or_default()));
        let mut networks = find_rule(split, |r| r.get("ip_cidr").is_some())?;
        let source = match route {
            TrafficRoute::Direct => &self.source("direct-zapret")?.document,
            TrafficRoute::Warp => &self.source("warp-zapret")?.document,
            TrafficRoute::Vless | TrafficRoute::Proton => full,
        };
        domains["outbound"] = if route == TrafficRoute::Proton {
            json!("proton")
        } else {
            source["routing"]["final"].clone()
        };
        networks["outbound"] = domains["outbound"].clone();
        if route != TrafficRoute::Proton {
            add_resolver(doc, source)?;
        }
        let dns = array(&mut doc["dns"]["rules"])?;
        if !dns
            .iter()
            .any(|r| contains(&r["domain_suffix"], "localhost"))
        {
            dns.push(json!({"domain_suffix": local["domain_suffix"], "server": "direct-doh"}));
        }
        if route != TrafficRoute::Proton {
            dns.push(json!({"domain_suffix": domains["domain_suffix"], "server": source["dns"]["final"]}));
        }

        // A service wins even if its address is in a Russian network. Move
        // broad CDN/port rules behind the region, retaining catalog order.
        let mut fallback = Vec::new();
        for rule in result.split_off(after_services) {
            if rule.get("domain").is_some()
                || rule.get("domain_suffix").is_some()
                || rule.get("domain_regex").is_some()
            {
                result.push(rule);
            } else if rule["action"] != "resolve" && rule["ip_is_private"] != true {
                fallback.push(rule);
            }
        }
        if !result.contains(&local) {
            result.push(local);
        }
        result.push(domains);
        result.push(find_rule(split, |r| r["action"] == "resolve")?);
        result.push(find_rule(split, |r| r["ip_is_private"] == true)?);
        result.push(networks);
        result.extend(fallback);
        Ok(())
    }
}

fn add_resolver(doc: &mut Value, source: &Value) -> Result<()> {
    let tag = &source["dns"]["final"];
    let servers = array(&mut doc["dns"]["servers"])?;
    if !servers.iter().any(|entry| entry["tag"] == *tag) {
        let resolver = source["dns"]["servers"]
            .as_array()
            .and_then(|list| list.iter().find(|entry| entry["tag"] == *tag))
            .context("Нет сервера DNS для выбранного маршрута")?;
        servers.push(resolver.clone());
    }
    Ok(())
}

fn set_default(doc: &mut Value, source: &Value) -> Result<()> {
    doc["routing"]["final"] = source["routing"]["final"].clone();
    doc["routing"]["default_domain_resolver"] =
        source["routing"]["default_domain_resolver"].clone();
    doc["dns"]["final"] = source["dns"]["final"].clone();
    add_resolver(doc, source)?;
    for rule in dns_rules(source)? {
        if rule["server"] == "direct-doh" && !dns_rules(doc)?.contains(rule) {
            array(&mut doc["dns"]["rules"])?.push(rule.clone());
        }
    }
    Ok(())
}

fn add_youtube(
    doc: &mut Value,
    local: &Value,
    service: Service,
    service_rules: &mut Vec<Value>,
) -> Result<()> {
    // Cache exclusions, QUIC and address rewrites only belong to the local
    // YouTube route. Place them ahead of the generic domain/CDN matchers.
    let mut youtube = find_rule(local, |r| contains(&r["domain_suffix"], "youtube.com"))?;
    array(&mut youtube["domain_suffix"])?.retain(is_youtube);
    let dns = array(&mut doc["dns"]["rules"])?;
    dns.retain(|r| !youtube_rule(r));
    if service != Service::Zapret {
        youtube["outbound"] = json!(service.tag());
        array(&mut youtube["domain_suffix"])?.extend([
            json!("youtubekids.com"),
            json!("youtubeembeddedplayer.googleapis.com"),
        ]);
        doc.as_object_mut()
            .context("Некорректный профиль")?
            .remove("youtubeStartupRetry");
    } else {
        dns.splice(
            0..0,
            dns_rules(local)?
                .iter()
                .filter(|r| youtube_rule(r))
                .cloned(),
        );
        service_rules.extend(rules(local)?.iter().filter(|r| youtube_rule(r)).cloned());
        doc["youtubeStartupRetry"] = local["youtubeStartupRetry"].clone();
    }
    service_rules.push(youtube);
    Ok(())
}

fn rules(doc: &Value) -> Result<&Vec<Value>> {
    doc["routing"]["rules"]
        .as_array()
        .context("Нет правил маршрутизации")
}
fn dns_rules(doc: &Value) -> Result<&Vec<Value>> {
    doc["dns"]["rules"].as_array().context("Нет правил DNS")
}
fn array(v: &mut Value) -> Result<&mut Vec<Value>> {
    v.as_array_mut()
        .context("Ожидался список в правилах каталога")
}
fn find_rule(doc: &Value, matches: impl Fn(&Value) -> bool) -> Result<Value> {
    rules(doc)?
        .iter()
        .find(|r| matches(r))
        .cloned()
        .context("В каталоге нет правила сервиса")
}
fn contains(v: &Value, s: &str) -> bool {
    v == s || v.as_array().is_some_and(|a| a.iter().any(|d| d == s))
}
fn is_meta(d: &Value) -> bool {
    matches!(
        d.as_str(),
        Some(
            "instagram.com"
                | "cdninstagram.com"
                | "facebook.com"
                | "fbcdn.net"
                | "fbsbx.com"
                | "ig.me"
        )
    )
}
fn is_twitter(d: &Value) -> bool {
    matches!(
        d.as_str(),
        Some("x.com" | "twitter.com" | "t.co" | "twimg.com" | "pscp.tv" | "periscope.tv")
    )
}
fn meta_rule(rule: &Value) -> bool {
    contains(&rule["domain_suffix"], "instagram.com") && rule.get("domain_regex").is_some()
}
fn twitter_rule(rule: &Value) -> bool {
    matches!(
        rule["domain"].as_str(),
        Some("abs.twimg.com" | "pbs.twimg.com" | "video.twimg.com")
    )
}
// Extract only the services requiring a foreign exit. Shared sign-in hosts
// and Telegram stay on their own catalog routes. Without a server, the
// transport maps VLESS to a blocked outbound, never to the default route.
fn foreign_rules(mixed: &Value) -> Result<[Value; 2]> {
    let mut sites = find_rule(mixed, |r| contains(&r["domain_suffix"], "openai.com"))?;
    array(&mut sites["domain_suffix"])?.retain(is_foreign_site);
    let mut gemini = find_rule(mixed, |r| contains(&r["domain"], "gemini.google.com"))?;
    array(&mut gemini["domain"])?.retain(is_gemini);
    for rule in [&mut sites, &mut gemini] {
        rule["outbound"] = json!("vless");
    }
    Ok([sites, gemini])
}

fn is_openai(d: &Value) -> bool {
    matches!(
        d.as_str(),
        Some(
            "openai.com"
                | "chatgpt.com"
                | "chatgpt.site"
                | "oaistatic.com"
                | "oaiusercontent.com"
                | "cdn.openaimerge.com"
        )
    )
}
fn is_foreign_site(d: &Value) -> bool {
    is_openai(d)
        || matches!(
            d.as_str(),
            Some(
                "anthropic.com"
                    | "claude.ai"
                    | "grok.com"
                    | "grokusercontent.com"
                    | "x.ai"
                    | "notion.com"
                    | "notion.so"
                    | "notion.site"
                    | "notionusercontent.com"
                    | "notion-static.com"
                    | "patreon.com"
                    | "patreonusercontent.com"
                    | "medium.com"
                    | "mediumcdn.com"
            )
        )
}
fn is_gemini(d: &Value) -> bool {
    // Keep shared Google sign-in, Play and unrelated future rules independent.
    matches!(
        d.as_str(),
        Some(
            "daily-cloudcode-pa.googleapis.com"
                | "cloudcode-pa.googleapis.com"
                | "aicode.googleapis.com"
                | "generativelanguage.googleapis.com"
                | "gemini.google.com"
                | "geminiweb-pa.clients.google.com"
                | "geminiweb-pa.clients6.google.com"
                | "gemini.gstatic.com"
                | "ai.studio"
                | "aistudio.google.com"
                | "waa-pa.clients6.google.com"
                | "alkalimakersuite-pa.clients6.google.com"
                | "webchannel-alkalimakersuite-pa.clients6.google.com"
                | "alkalimakersuiteapplets.pa.clients6.google.com"
        )
    )
}
fn is_telegram(d: &Value) -> bool {
    matches!(
        d.as_str(),
        Some(
            "telegram.org"
                | "t.me"
                | "telegram.me"
                | "telegram.dog"
                | "tdesktop.com"
                | "telegra.ph"
                | "telesco.pe"
                | "telegram-cdn.org"
                | "telegramdownload.com"
        )
    )
}
fn is_youtube(d: &Value) -> bool {
    matches!(
        d.as_str(),
        Some(
            "youtube.com"
                | "youtu.be"
                | "youtube-nocookie.com"
                | "ggpht.com"
                | "googlevideo.com"
                | "ytimg.com"
                | "youtubei.googleapis.com"
                | "youtube.googleapis.com"
                | "yt3.googleusercontent.com"
        )
    )
}
fn youtube_rule(rule: &Value) -> bool {
    fn any(value: &Value, matches: fn(&str) -> bool) -> bool {
        value.as_str().is_some_and(matches)
            || value
                .as_array()
                .is_some_and(|values| values.iter().any(|v| v.as_str().is_some_and(matches)))
    }
    // A catch-all list containing YouTube alongside other sites is split separately.
    (contains(&rule["domain_suffix"], "googlevideo.com")
        && !contains(&rule["domain_suffix"], "youtube.com"))
        || any(&rule["domain"], |name| {
            name.ends_with(".googlevideo.com")
                || name.ends_with(".youtube.com")
                || name == "youtubeembeddedplayer.googleapis.com"
        })
        || any(&rule["domain_regex"], |pattern| {
            pattern.contains(r"googlevideo\.com")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::bundled;
    use v2dpi_profile::{transport, validation};

    #[test]
    fn wireguard_requires_a_tunnel_as_first_hop() {
        let mut routes = json!(Routes::default());
        routes["wireguardVia"] = json!("zapret");
        assert!(serde_json::from_value::<Routes>(routes).is_err());
    }

    #[test]
    fn wireguard_only_overrides_openai_and_its_dns_in_every_template() {
        let catalog = bundled();
        for entry in &catalog.profiles {
            let base = catalog.built_in(&entry.key(), None).unwrap().routes;
            let original = catalog
                .built_in("", Some(base.clone()))
                .unwrap()
                .entry
                .document;
            for legacy in ["vless", "warp"] {
                let mut saved = json!(base);
                saved["wireguardVia"] = json!(legacy);
                let choice: Routes = serde_json::from_value(saved).unwrap();
                let built = catalog.built_in("", Some(choice.clone())).unwrap();
                assert_eq!(built.routes.chatgpt, Some(ForeignExit::Proton));
                assert_eq!(built.routes.wireguard_via, Some(WireGuardHop::Warp));
                let mut doc = built.entry.document;
                validation::parse(&doc.to_string()).unwrap();
                let expected = "wireguard-warp";
                assert!(transport::uses(&doc["routing"], &doc["dns"], None, "warp"));
                let rules = array(&mut doc["routing"]["rules"]).unwrap();
                let index = rules.iter().position(|v| v["action"] == "sniff").unwrap() + 1;
                let rule = rules.remove(index);
                assert_eq!(rule["outbound"], expected);
                let names = &rule["domain_suffix"];
                assert_eq!(names.as_array().unwrap().len(), 6);
                assert!(names.as_array().unwrap().iter().all(is_openai));
                let dns = array(&mut doc["dns"]["rules"]).unwrap().remove(0);
                assert_eq!(dns["domain_suffix"], *names);
                let server = array(&mut doc["dns"]["servers"]).unwrap().pop().unwrap();
                assert_eq!(server["tag"], dns["server"]);
                assert_eq!(server["detour"], expected);
                // OpenAI is split from the foreign group, never shadowed by a second VLESS rule.
                let mut expected = original.clone();
                let original_rules = array(&mut expected["routing"]["rules"]).unwrap();
                if let Some(group) = original_rules
                    .iter_mut()
                    .find(|r| contains(&r["domain_suffix"], "openai.com"))
                {
                    array(&mut group["domain_suffix"])
                        .unwrap()
                        .retain(|d| !is_openai(d));
                } else {
                    array(&mut doc["routing"]["rules"])
                        .unwrap()
                        .drain(index..index + 2);
                }
                assert_eq!(doc, expected);
            }
        }
    }

    fn needs(doc: &Value, tag: &str) -> bool {
        transport::uses(
            &doc["routing"],
            &doc["dns"],
            doc["telegramWsFallback"].as_str(),
            tag,
        )
    }

    #[test]
    fn telegram_override_changes_only_the_bridge_and_auto_restores_legacy_policy() {
        let catalog = bundled();
        for (other, remaining, auto) in [
            (Other::Zapret, TrafficRoute::Direct, "direct"),
            (Other::Zapret, TrafficRoute::Warp, "warp"),
            (Other::Zapret, TrafficRoute::Vless, "vless"),
            (Other::Mixed, TrafficRoute::Direct, "vless"),
            (Other::MixedWarp, TrafficRoute::Direct, "warp"),
            (Other::Vless, TrafficRoute::Warp, "vless"),
            (Other::Warp, TrafficRoute::Vless, "warp"),
            (Other::MixedProton, TrafficRoute::Proton, "wireguard-warp"),
        ] {
            let old = Routes {
                other,
                remaining,
                ..Default::default()
            };
            let legacy = catalog.built_in("", Some(old.clone())).unwrap();
            assert_eq!(legacy.telegram_auto.as_deref(), Some(auto));
            assert!(json!(legacy.routes).get("telegramFallback").is_none());
            for (choice, tag) in [
                (TelegramFallback::Direct, "direct"),
                (TelegramFallback::Warp, "warp"),
                (TelegramFallback::Vless, "vless"),
            ] {
                let mut saved = json!(old);
                saved["telegramFallback"] = json!(tag);
                let mut configured = catalog
                    .built_in("", Some(serde_json::from_value(saved).unwrap()))
                    .unwrap();
                assert_eq!(configured.routes.telegram_fallback, Some(choice));
                assert_eq!(configured.telegram_auto, legacy.telegram_auto);
                let mut expected = legacy.entry.document.clone();
                expected["telegramWsFallback"] = json!(tag);
                assert_eq!(configured.entry.document, expected);
                validation::parse(&expected.to_string()).unwrap();
                assert!(needs(&expected, tag));
                configured.routes.telegram_fallback = None;
                let reset = catalog.built_in("", Some(configured.routes)).unwrap();
                assert_eq!(reset.entry.document, legacy.entry.document);
            }
        }
    }

    #[test]
    fn dormant_telegram_reserve_never_changes_full_tunnels_or_other_exits() {
        let catalog = bundled();
        for routes in [
            Routes::full_vless(TrafficRoute::Vless),
            Routes::full_vless(TrafficRoute::Direct),
            Routes {
                telegram: Telegram::Warp,
                ..Default::default()
            },
            Routes {
                telegram: Telegram::Proton,
                ..Default::default()
            },
        ] {
            let original = catalog.built_in("", Some(routes.clone())).unwrap();
            let mut selected = routes;
            selected.telegram_fallback = Some(TelegramFallback::Warp);
            let mut built = catalog.built_in("", Some(selected)).unwrap();
            assert!(built.telegram_auto.is_none());
            assert_eq!(built.entry.document, original.entry.document);
            assert_eq!(built.routes.telegram_fallback, Some(TelegramFallback::Warp));
            built.routes.telegram = Telegram::Ws;
            let restored = catalog.built_in("", Some(built.routes)).unwrap();
            assert_eq!(restored.entry.document["telegramWsFallback"], "warp");
        }
        for invalid in ["proton", "ws", "auto", "anything"] {
            let mut saved = json!(Routes::default());
            saved["telegramFallback"] = json!(invalid);
            assert!(serde_json::from_value::<Routes>(saved).is_err());
        }
    }

    #[test]
    fn proton_is_independent_for_every_service_and_dns() {
        let catalog = bundled();
        let base = Routes::default();
        for (mut choice, field, target) in [
            (
                Routes {
                    youtube: Service::Proton,
                    ..base.clone()
                },
                "domain_suffix",
                "youtube.com",
            ),
            (
                Routes {
                    discord: Service::Proton,
                    ..base.clone()
                },
                "domain_suffix",
                "discord.com",
            ),
            (
                Routes {
                    meta: Service::Proton,
                    ..base.clone()
                },
                "domain_suffix",
                "instagram.com",
            ),
            (
                Routes {
                    twitter: Service::Proton,
                    ..base.clone()
                },
                "domain_suffix",
                "x.com",
            ),
            (
                Routes {
                    telegram: Telegram::Proton,
                    ..base.clone()
                },
                "domain_suffix",
                "telegram.org",
            ),
            (
                Routes {
                    foreign: ForeignExit::Proton,
                    ..base.clone()
                },
                "domain",
                "gemini.google.com",
            ),
            (
                Routes {
                    other: Other::Proton,
                    ..base.clone()
                },
                "domain",
                "portwatch-vi.xyz",
            ),
            (
                Routes {
                    other: Other::MixedProton,
                    ..base.clone()
                },
                "domain",
                "portwatch-vi.xyz",
            ),
            (
                Routes {
                    ru: TrafficRoute::Proton,
                    ..base.clone()
                },
                "domain_suffix",
                "ru",
            ),
        ] {
            for via in [None, Some(WireGuardHop::Warp)] {
                choice.wireguard_via = via;
                let built = catalog.built_in("", Some(choice.clone())).unwrap();
                let doc = &built.entry.document;
                validation::parse(&doc.to_string()).unwrap();
                let tag = "wireguard-warp";
                let first =
                    |key: &str, value: &str| find_rule(doc, |r| contains(&r[key], value)).unwrap();
                assert_eq!(first(field, target)["outbound"], tag, "{choice:?}");
                assert!(
                    dns_rules(doc)
                        .unwrap()
                        .iter()
                        .any(|r| contains(&r[field], target) && r["server"] == "wireguard-dns"),
                    "{choice:?}"
                );
                assert_eq!(first("domain_suffix", "chatgpt.com")["outbound"], "vless");
                if choice.telegram == Telegram::Proton {
                    assert_eq!(first("ip_cidr", "149.154.160.0/20")["outbound"], tag);
                    assert!(!needs(doc, "telegram-ws"));
                }
                if choice.discord == Service::Proton {
                    assert_eq!(first("process_name", "Discord.exe")["outbound"], tag);
                }
                if choice.foreign == ForeignExit::Proton {
                    assert_eq!(first("domain_suffix", "claude.ai")["outbound"], tag);
                    assert_eq!(first("domain_suffix", "grok.com")["outbound"], tag);
                    assert_eq!(first("domain_suffix", "notion.so")["outbound"], tag);
                    assert_eq!(first("domain_suffix", "medium.com")["outbound"], tag);
                    assert_eq!(first("domain_suffix", "mediumcdn.com")["outbound"], tag);
                    assert_eq!(first("domain_suffix", "patreon.com")["outbound"], tag);
                    assert_eq!(
                        first("domain_suffix", "patreonusercontent.com")["outbound"],
                        tag
                    );
                }
                assert!(needs(doc, "wireguard") && needs(doc, "warp"));
                assert_eq!(built.routes.chatgpt, Some(ForeignExit::Vless));
                let restored =
                    serde_json::from_value(serde_json::to_value(&built.routes).unwrap()).unwrap();
                assert_eq!(
                    catalog.built_in("", Some(restored)).unwrap().entry.document,
                    *doc
                );
            }
        }
    }

    #[test]
    fn shared_proton_needs_warp_without_vless() {
        let catalog = bundled();
        for other in [
            Other::Zapret,
            Other::Warp,
            Other::MixedWarp,
            Other::Proton,
            Other::MixedProton,
        ] {
            for remaining in [
                TrafficRoute::Direct,
                TrafficRoute::Proton,
                TrafficRoute::Warp,
            ] {
                for via in [None, Some(WireGuardHop::Warp)] {
                    let choice = Routes {
                        other,
                        remaining,
                        wireguard_via: via,
                        chatgpt: Some(ForeignExit::Proton),
                        foreign: ForeignExit::Proton,
                        youtube: Service::Proton,
                        discord: Service::Proton,
                        meta: Service::Proton,
                        twitter: Service::Proton,
                        telegram: Telegram::Proton,
                        ..Default::default()
                    };
                    let built = catalog.built_in("", Some(choice.clone())).unwrap();
                    let doc = &built.entry.document;
                    validation::parse(&doc.to_string()).unwrap();
                    assert_eq!(built.routes.wireguard_via, Some(WireGuardHop::Warp));
                    assert!(!needs(doc, "vless"), "{choice:?}");
                    assert!(needs(doc, "wireguard") && needs(doc, "warp"));
                    assert_eq!(
                        doc["dns"]["servers"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|s| s["tag"] == "wireguard-dns")
                            .count(),
                        1
                    );
                    if remaining == TrafficRoute::Proton {
                        assert_eq!(doc["routing"]["final"], "wireguard-warp");
                        assert_eq!(doc["dns"]["final"], "wireguard-dns");
                    }
                    assert_eq!(
                        find_rule(doc, |r| r["ip_is_private"] == true).unwrap()["outbound"],
                        "direct"
                    );
                }
            }
        }
    }

    #[test]
    fn last_proton_route_removed_drops_all_dependencies() {
        let catalog = bundled();
        let choice = Routes {
            wireguard_via: Some(WireGuardHop::Warp),
            chatgpt: Some(ForeignExit::Vless),
            ..Default::default()
        };
        let built = catalog.built_in("", Some(choice.clone())).unwrap();
        assert_eq!(built.routes, Routes::default());
        let doc = &built.entry.document;
        assert!(!needs(doc, "wireguard") && !needs(doc, "warp"));
        assert!(!doc.to_string().contains("wireguard"));
    }

    #[test]
    fn keeps_legacy_keys_and_adds_only_missing_foreign_routes() {
        let catalog = bundled();
        for entry in &catalog.profiles {
            let selected = catalog.built_in(&entry.key(), None).unwrap();
            assert_eq!(selected.entry.key(), entry.key());
            let mut document = selected.entry.document;
            if matches!(
                entry.id.as_str(),
                "warp-zapret" | "direct-zapret" | "all-except-ru-vless"
            ) {
                assert_eq!(selected.routes.ai, None);
                let rules = array(&mut document["routing"]["rules"]).unwrap();
                for name in [
                    "chatgpt.com",
                    "claude.ai",
                    "gemini.google.com",
                    "grok.com",
                    "grokusercontent.com",
                    "x.ai",
                    "notion.so",
                    "patreon.com",
                    "patreonusercontent.com",
                    "medium.com",
                    "mediumcdn.com",
                ] {
                    assert!(rules.iter().any(|r| r["outbound"] == "vless"
                        && (contains(&r["domain_suffix"], name) || contains(&r["domain"], name))));
                }
                rules.retain(|r| {
                    !contains(&r["domain_suffix"], "chatgpt.com")
                        && !contains(&r["domain"], "gemini.google.com")
                });
            }
            assert_eq!(document, entry.document);
            let rebuilt = catalog.built_in("", Some(selected.routes)).unwrap();
            assert_eq!(
                rebuilt.entry.document["routing"]["final"],
                entry.document["routing"]["final"]
            );
        }
    }

    #[test]
    fn former_modes_map_to_visible_choices_and_preserve_tunnel_defaults() {
        let catalog = bundled();
        for (id, mode, ru) in [
            ("all-vless", "all", TrafficRoute::Vless),
            ("all-except-ru-vless", "exceptRu", TrafficRoute::Direct),
        ] {
            let source = catalog.source(id).unwrap();
            let choices = catalog.built_in(&source.key(), None).unwrap().routes;
            assert_eq!(choices, Routes::full_vless(ru));
            let mut older = serde_json::to_value(Routes::default()).unwrap();
            older.as_object_mut().unwrap().remove("ru");
            older["scope"] = json!(mode);
            for input in [choices.clone(), serde_json::from_value(older).unwrap()] {
                let built = catalog.built_in("", Some(input)).unwrap();
                assert_eq!(built.routes, choices);
                assert!(serde_json::to_value(&built.routes)
                    .unwrap()
                    .get("scope")
                    .is_none());
                let mut doc = built.entry.document;
                doc["name"] = source.document["name"].clone();
                if ru == TrafficRoute::Direct {
                    let foreign =
                        foreign_rules(&catalog.source("youtube-3ggl-direct").unwrap().document)
                            .unwrap();
                    let rules = array(&mut doc["routing"]["rules"]).unwrap();
                    assert!(rules.windows(2).any(|pair| pair == foreign));
                    rules.retain(|rule| !foreign.contains(rule));
                }
                assert_eq!(doc, source.document);
            }
        }
        let previous = Routes {
            scope: Some(LegacyScope::Services),
            remaining: TrafficRoute::Warp,
            ..Routes::default()
        };
        let migrated = catalog.built_in("", Some(previous)).unwrap().routes;
        assert_eq!(migrated.ru, TrafficRoute::Warp);
        assert_eq!(migrated.scope, None);
    }

    #[test]
    fn region_uses_signed_domains_and_subnets_without_changing_lan_or_services() {
        let catalog = bundled();
        let split = &catalog.source("all-except-ru-vless").unwrap().document;
        let subnets = find_rule(split, |r| r.get("ip_cidr").is_some()).unwrap();
        let exits = [
            (TrafficRoute::Direct, "direct", "direct-doh"),
            (TrafficRoute::Warp, "warp", "warp-doh"),
            (TrafficRoute::Vless, "vless", "vless-dns"),
        ];
        for (ru, tag, server) in exits {
            for (remaining, default, _) in exits {
                let choices = Routes {
                    ru,
                    remaining,
                    ..Default::default()
                };
                let built = catalog.built_in("", Some(choices)).unwrap();
                let doc = &built.entry.document;
                check_choices(built.routes, doc);
                assert_eq!(doc["routing"]["final"], default);
                let ordered = rules(doc).unwrap();
                let subnet = ordered
                    .iter()
                    .position(|r| r["ip_cidr"] == subnets["ip_cidr"]);
                if ru == remaining {
                    assert!(subnet.is_none());
                    continue;
                }
                let index = subnet.unwrap();
                assert_eq!(ordered[index]["outbound"], tag);
                assert!(ordered[..index].iter().any(|r| r["action"] == "resolve"));
                for domain in ["ru", "xn--p1ai", "localhost", "local", "home.arpa"] {
                    let is_local = matches!(domain, "localhost" | "local" | "home.arpa");
                    let rule = find_rule(doc, |r| contains(&r["domain_suffix"], domain)).unwrap();
                    assert_eq!(rule["outbound"], if is_local { "direct" } else { tag });
                    let dns = dns_rules(doc)
                        .unwrap()
                        .iter()
                        .find(|r| contains(&r["domain_suffix"], domain))
                        .unwrap();
                    assert_eq!(dns["server"], if is_local { "direct-doh" } else { server });
                }
                for name in ["discord.com", "youtube.com", "instagram.com", "x.com"] {
                    assert!(ordered[..index]
                        .iter()
                        .any(|r| contains(&r["domain_suffix"], name)));
                }
            }
        }
    }

    #[test]
    fn refresh_uses_new_signed_rules_and_keeps_service_choices() {
        let mut catalog = bundled();
        let routes = Routes {
            youtube: Service::Vless,
            remaining: TrafficRoute::Warp,
            ai: None,
            ..Routes::default()
        };
        let before = catalog.built_in("", Some(routes.clone())).unwrap();
        let base = catalog
            .profiles
            .iter_mut()
            .find(|p| p.id == "warp-zapret")
            .unwrap();
        array(&mut base.document["routing"]["rules"])
            .unwrap()
            .push(json!({
                "domain": "youtube-test.example.com", "outbound": "direct"
            }));
        let newer = catalog
            .built_in(&before.entry.key(), Some(before.routes))
            .unwrap();
        assert_eq!(newer.routes, routes);
        assert_ne!(before.entry.document, newer.entry.document);
        assert!(rules(&newer.entry.document)
            .unwrap()
            .iter()
            .any(|rule| rule["domain"] == "youtube-test.example.com"));
        catalog.profiles.retain(|p| p.id != "discord-vless");
        assert!(catalog.built_in("", Some(routes)).is_err());
    }

    #[test]
    fn proton_website_uses_zapret_only_when_selected_for_blocked_sites() {
        let catalog = bundled();
        for other in [
            Other::Zapret,
            Other::Mixed,
            Other::MixedWarp,
            Other::MixedProton,
            Other::Warp,
            Other::Vless,
            Other::Proton,
        ] {
            let options = Routes {
                other,
                ..Routes::default()
            };
            let built = catalog.built_in("", Some(options)).unwrap();
            let web = rules(&built.entry.document)
                .unwrap()
                .iter()
                .filter(|r| contains(&r["domain_suffix"], "protonvpn.com"))
                .collect::<Vec<_>>();
            if matches!(other, Other::Warp | Other::Vless | Other::Proton) {
                assert!(web.is_empty(), "{other:?}");
                continue;
            }
            assert!(web.iter().any(|r| r["network"] == "udp"
                && r["port"] == 443
                && r["action"] == "reject"
                && r["no_drop"] == true));
            for port in [80, 443] {
                assert!(
                    web.iter().any(|r| r["network"] == "tcp"
                        && r["port"] == port
                        && r["outbound"] == "dpi"),
                    "{other:?} TCP/{port}"
                );
            }
        }
    }

    #[test]
    fn instagram_static_follows_meta_selection_and_preserves_the_main_site() {
        let catalog = bundled();
        for meta in [
            Service::Zapret,
            Service::Vless,
            Service::Warp,
            Service::Proton,
        ] {
            let built = catalog
                .built_in(
                    "",
                    Some(Routes {
                        meta,
                        other: Other::Mixed,
                        ..Routes::default()
                    }),
                )
                .unwrap();
            let doc = &built.entry.document;
            let dns = dns_rules(doc).unwrap();
            let direct = dns.iter().position(|r| {
                r["server"] == "direct-doh" && contains(&r["domain"], "static.cdninstagram.com")
            });
            assert_eq!(direct.is_some(), meta == Service::Zapret, "{meta:?}");
            let site = dns.iter().position(|r| {
                r["server"] == "meta-vless" && contains(&r["domain_suffix"], "instagram.com")
            });
            assert_eq!(
                site.is_some(),
                matches!(meta, Service::Zapret | Service::Vless)
            );
            if let Some(i) = direct {
                assert!(i < site.unwrap());
                assert_eq!(dns[i]["domain"], json!(["static.cdninstagram.com"]));
                assert!(rules(doc)
                    .unwrap()
                    .iter()
                    .any(|r| r["override_address"] == "instagram-sni.invalid"
                        && r["network"] == "tcp"
                        && r["outbound"] == "dpi"));
            }
        }
    }

    #[test]
    fn youtube_cache_rules_follow_the_service_without_changing_chatgpt() {
        let catalog = bundled();
        let local = &catalog.source("direct-zapret").unwrap().document;
        let regional = rules(local)
            .unwrap()
            .iter()
            .find(|r| contains(&r["domain"], "rr1---sn-hxb54vo-3gg6.googlevideo.com"))
            .unwrap();
        for youtube in [
            Service::Zapret,
            Service::Vless,
            Service::Warp,
            Service::Proton,
        ] {
            let built = catalog
                .built_in(
                    "",
                    Some(Routes {
                        youtube,
                        other: Other::Mixed,
                        telegram: Telegram::Ws,
                        ..Routes::default()
                    }),
                )
                .unwrap();
            let doc = &built.entry.document;
            let routes = rules(doc).unwrap();
            for name in [
                "chatgpt.com",
                "openai.com",
                "oaistatic.com",
                "oaiusercontent.com",
            ] {
                let first = routes
                    .iter()
                    .find(|r| contains(&r["domain_suffix"], name))
                    .unwrap();
                assert_eq!(first["outbound"], "vless", "{name} with {youtube:?}");
            }
            let dns = dns_rules(doc).unwrap();
            if youtube == Service::Zapret {
                let index = routes.iter().position(|r| r == regional).unwrap();
                assert!(routes[index + 1..].iter().any(|r| {
                    r["action"] == "reject" && r.get("domain_regex").is_some() && youtube_rule(r)
                }));
                let local_dns: Vec<_> = dns_rules(local)
                    .unwrap()
                    .iter()
                    .filter(|r| youtube_rule(r))
                    .collect();
                assert_eq!(
                    dns.iter().filter(|r| youtube_rule(r)).collect::<Vec<_>>(),
                    local_dns
                );
            } else {
                assert!(!routes.iter().any(|r| r["domain"] == regional["domain"]));
                assert!(!dns.iter().any(youtube_rule));
            }
        }
    }

    #[test]
    fn independent_routes_keep_exit_and_rule_priority() {
        let catalog = bundled();
        let services = [Service::Zapret, Service::Warp, Service::Vless];
        for other in [
            Other::Zapret,
            Other::MixedWarp,
            Other::Mixed,
            Other::Warp,
            Other::Vless,
        ] {
            for remaining in [
                TrafficRoute::Direct,
                TrafficRoute::Warp,
                TrafficRoute::Vless,
            ] {
                for telegram in [Telegram::Ws, Telegram::Vless, Telegram::Warp] {
                    for (i, youtube) in services.into_iter().enumerate() {
                        for (j, discord) in services.into_iter().enumerate() {
                            let options = Routes {
                                other,
                                remaining,
                                ru: [
                                    TrafficRoute::Direct,
                                    TrafficRoute::Warp,
                                    TrafficRoute::Vless,
                                ][(i + j) % 3],
                                telegram,
                                youtube,
                                discord,
                                meta: services[(i + j) % 3],
                                twitter: services[(i + 2 * j) % 3],
                                ..Routes::default()
                            };
                            let built = catalog.built_in("", Some(options)).unwrap();
                            check_choices(built.routes, &built.entry.document);
                        }
                    }
                }
            }
        }
    }

    fn check_choices(options: Routes, doc: &Value) {
        validation::parse(&doc.to_string()).unwrap();
        let routing = &doc["routing"];
        let uses = |tag| {
            transport::uses(
                routing,
                &doc["dns"],
                doc["telegramWsFallback"].as_str(),
                tag,
            )
        };
        let services = [
            options.discord,
            options.youtube,
            options.meta,
            options.twitter,
        ];
        assert!(uses("vless"), "{options:?}");
        assert_eq!(
            uses("warp"),
            matches!(options.other, Other::Warp | Other::MixedWarp)
                || options.ru == TrafficRoute::Warp
                || options.remaining == TrafficRoute::Warp
                || options.telegram == Telegram::Warp
                || services.contains(&Service::Warp),
            "{options:?}"
        );
        assert_eq!(uses("telegram-ws"), options.telegram == Telegram::Ws);
        let (default, dns) = match options.remaining {
            TrafficRoute::Direct => ("direct", "direct-doh"),
            TrafficRoute::Warp => ("warp", "warp-doh"),
            TrafficRoute::Vless => ("vless", "vless-dns"),
            TrafficRoute::Proton => ("wireguard-warp", "wireguard-dns"),
        };
        assert_eq!(routing["final"], default);
        assert_eq!(doc["dns"]["final"], dns);
        let ordered = rules(doc).unwrap();
        let first =
            |key: &str, value: &str| ordered.iter().find(|r| contains(&r[key], value)).unwrap();
        assert_eq!(
            first("process_name", "Discord.exe")["outbound"],
            options.discord.tag()
        );
        assert_eq!(
            first("ip_cidr", "149.154.160.0/20")["outbound"],
            match options.telegram {
                Telegram::Ws => "telegram-ws",
                Telegram::Vless => "vless",
                Telegram::Warp => "warp",
                Telegram::Proton => "wireguard-warp",
            }
        );
        for (domain, choice) in [
            ("discord.com", options.discord),
            ("youtube.com", options.youtube),
            ("googlevideo.com", options.youtube),
            ("instagram.com", options.meta),
            ("facebook.com", options.meta),
            ("x.com", options.twitter),
        ] {
            let rule = first("domain_suffix", domain);
            if rule["action"] != "reject" {
                assert_eq!(rule["outbound"], choice.tag(), "{domain}");
            }
        }
        let zapret = options.youtube == Service::Zapret;
        assert_eq!(doc["youtubeStartupRetry"] == true, zapret);
        assert_eq!(dns_rules(doc).unwrap().iter().any(youtube_rule), zapret);
        assert_eq!(
            ordered.iter().any(meta_rule),
            options.meta == Service::Zapret
        );
        assert_eq!(
            ordered.iter().any(twitter_rule),
            options.twitter == Service::Zapret
        );
        assert_eq!(
            ordered
                .iter()
                .filter(|r| r["domain"] == "video.twimg.com")
                .count(),
            if options.twitter == Service::Zapret {
                2
            } else {
                0
            }
        );
        assert_eq!(options.ai, None);
        for domain in [
            "chatgpt.com",
            "openai.com",
            "claude.ai",
            "anthropic.com",
            "grok.com",
            "grokusercontent.com",
            "x.ai",
            "notion.so",
            "notion.site",
            "notion.com",
            "notionusercontent.com",
            "notion-static.com",
            "patreon.com",
            "patreonusercontent.com",
            "medium.com",
            "mediumcdn.com",
        ] {
            assert_eq!(
                first("domain_suffix", domain)["outbound"],
                "vless",
                "{options:?}"
            );
        }
        assert_eq!(first("domain", "gemini.google.com")["outbound"], "vless");
        if matches!(options.other, Other::Mixed | Other::MixedWarp) {
            let tag = if options.other == Other::MixedWarp {
                "warp"
            } else {
                "vless"
            };
            assert_eq!(first("domain", "portwatch-vi.xyz")["outbound"], tag);
            assert_eq!(first("domain_suffix", "vercel.app")["outbound"], "dpi");
            if options.telegram == Telegram::Ws {
                assert_eq!(doc["telegramWsFallback"], tag);
            }
        }
        assert!(
            ordered.iter().position(|r| r["ip_is_private"] == true)
                < ordered.iter().position(|r| r.get("process_name").is_some())
        );
    }

    #[test]
    fn retired_ai_selection_is_ignored_and_shared_logins_are_not_forced_through_vless() {
        let catalog = bundled();
        for ai in [Value::Null, json!("warp"), json!("vless")] {
            let mut saved = serde_json::to_value(Routes {
                remaining: TrafficRoute::Warp,
                ru: TrafficRoute::Warp,
                other: Other::Warp,
                ..Default::default()
            })
            .unwrap();
            saved["ai"] = ai;
            let built = catalog
                .built_in("", Some(serde_json::from_value(saved).unwrap()))
                .unwrap();
            assert!(serde_json::to_value(&built.routes)
                .unwrap()
                .get("ai")
                .is_none());
            let doc = &built.entry.document;
            check_choices(built.routes, doc);
            assert!(!rules(doc).unwrap().iter().any(|r| r["outbound"] == "vless"
                && (contains(&r["domain_suffix"], "auth0.com")
                    || contains(&r["domain"], "accounts.google.com"))));
        }
    }

    #[test]
    fn warp_only_on_a_single_service_keeps_other_traffic_local() {
        let catalog = bundled();
        for update in [
            Routes {
                discord: Service::Warp,
                ..Default::default()
            },
            Routes {
                youtube: Service::Warp,
                ..Default::default()
            },
            Routes {
                telegram: Telegram::Warp,
                ..Default::default()
            },
            Routes {
                meta: Service::Warp,
                ..Default::default()
            },
            Routes {
                twitter: Service::Warp,
                ..Default::default()
            },
            Routes {
                other: Other::Warp,
                ..Default::default()
            },
        ] {
            let built = catalog.built_in("", Some(update)).unwrap();
            check_choices(built.routes, &built.entry.document);
        }
    }
}
