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

// Auto leaves sites without a zapret strategy to the normal profile rules,
// just as the old "zapret" selection did. It does not force a direct exit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RknExit {
    Auto,
    #[default]
    Warp,
    Vless,
    Proton,
}

impl RknExit {
    fn tag(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Warp => Some("warp"),
            Self::Vless => Some("vless"),
            Self::Proton => Some("proton"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RknRoutes {
    pub with_zapret: Service,
    pub without_zapret: RknExit,
}

impl RknRoutes {
    fn new(with_zapret: Service, without_zapret: RknExit) -> Self {
        Self {
            with_zapret,
            without_zapret,
        }
    }

    fn read<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum Legacy {
            Zapret,
            MixedWarp,
            Mixed,
            MixedProton,
            Warp,
            Vless,
            Proton,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Split(RknRoutes),
            Combined(Legacy),
        }
        let legacy = match Saved::deserialize(input)? {
            Saved::Split(routes) => return Ok(routes),
            Saved::Combined(value) => value,
        };
        Ok(match legacy {
            Legacy::Zapret => Self::new(Service::Zapret, RknExit::Auto),
            Legacy::MixedWarp => Self::new(Service::Zapret, RknExit::Warp),
            Legacy::Mixed => Self::new(Service::Zapret, RknExit::Vless),
            Legacy::MixedProton => Self::new(Service::Zapret, RknExit::Proton),
            Legacy::Warp => Self::new(Service::Warp, RknExit::Warp),
            Legacy::Vless => Self::new(Service::Vless, RknExit::Vless),
            Legacy::Proton => Self::new(Service::Proton, RknExit::Proton),
        })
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

// Older built-in profiles used "direct" or omitted the field for Auto.
// Personal JSON profiles keep their own telegramWsFallback semantics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TelegramFallback {
    #[default]
    #[serde(alias = "direct")]
    Warp,
    Vless,
}

impl TelegramFallback {
    fn tag(self) -> &'static str {
        match self {
            Self::Warp => "warp",
            Self::Vless => "vless",
        }
    }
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
    #[serde(default)]
    pub telegram_fallback: TelegramFallback,
    #[serde(alias = "other", deserialize_with = "RknRoutes::read")]
    pub rkn: RknRoutes,
    pub remaining: TrafficRoute,
}

#[derive(Clone, Serialize)]
pub struct BuiltIn {
    pub revision: u64,
    pub entry: Entry,
    pub routes: Routes,
}

impl Routes {
    pub fn uses_proton(&self) -> bool {
        self.chatgpt == Some(ForeignExit::Proton)
            || self.foreign == ForeignExit::Proton
            || [self.youtube, self.discord, self.meta, self.twitter].contains(&Service::Proton)
            || self.telegram == Telegram::Proton
            || self.rkn.with_zapret == Service::Proton
            || self.rkn.without_zapret == RknExit::Proton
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
            telegram_fallback: TelegramFallback::default(),
            rkn: RknRoutes::new(Service::Vless, RknExit::Vless),
            remaining: TrafficRoute::Vless,
        }
    }

    fn legacy(id: &str) -> Option<Self> {
        let mut routes = Self::default();
        match id {
            "direct-zapret" => routes.rkn.without_zapret = RknExit::Auto,
            "warp-zapret" => {
                routes.rkn.without_zapret = RknExit::Auto;
                routes.ru = TrafficRoute::Warp;
                routes.remaining = TrafficRoute::Warp;
                routes.telegram = Telegram::Warp;
            }
            "youtube-3ggl-direct" | "discord-vless" | "telegram-ws" => {
                routes.rkn.without_zapret = RknExit::Vless;
                if id == "discord-vless" {
                    routes.discord = Service::Vless;
                }
                if id == "telegram-ws" {
                    // This specific v3 template explicitly selected VLESS.
                    routes.telegram_fallback = TelegramFallback::Vless;
                } else {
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
    fn in_group(&self, group: &str, domain: &Value) -> bool {
        domain
            .as_str()
            .is_some_and(|host| contains(&self.shared["domains"][group], host))
    }

    fn foreign_site(&self, domain: &Value) -> bool {
        ["openai", "claude", "grok", "notion", "patreon", "medium"]
            .iter()
            .any(|key| self.in_group(key, domain))
    }

    fn source(&self, id: &str) -> Result<&Entry> {
        self.profiles
            .iter()
            .find(|e| e.id == id)
            .with_context(|| format!("В каталоге нет правил {id}"))
    }

    pub fn built_in(&self, key: &str, mut routes: Option<Routes>) -> Result<BuiltIn> {
        // Start from the route defaults on first use. A specific v3 key still
        // loads the saved policy until the user edits its routes.
        let id = key.strip_prefix(MANAGED_PREFIX).unwrap_or("configured");
        if id == "configured" && routes.is_none() {
            routes = Some(Routes::default());
        }
        // Compose the base first, so service overrides do not change the
        // full-tunnel template or its LAN exceptions.
        let overrides = routes
            .as_mut()
            .map(|r| std::mem::take(&mut r.my_rules))
            .unwrap_or_default();
        // A dormant preference must not defeat full-tunnel template matching.
        let fallback = routes
            .as_mut()
            .map(|r| std::mem::take(&mut r.telegram_fallback));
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
            let document = if routes == Routes::full_vless(TrafficRoute::Vless) {
                self.source("all-vless")?.document.clone()
            } else if routes == Routes::full_vless(TrafficRoute::Direct) {
                self.source("all-except-ru-vless")?.document.clone()
            } else {
                self.services(&routes, fallback.unwrap_or_default())?
            };
            (
                Entry {
                    id: "configured".into(),
                    document,
                },
                routes,
            )
        } else {
            let routes = Routes::legacy(id).context("Неизвестный встроенный профиль")?;
            (self.source(id)?.clone(), routes)
        };
        // The key identifies a saved snapshot, not a selectable preset. Never
        // expose a v3 template name through exports, copies or diagnostics.
        entry.document["name"] = json!("Встроенный профиль");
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
            let overrides = self.foreign_rules(mixed, chatgpt, foreign)?;
            rules.splice(sniff + 1..sniff + 1, overrides);
        }
        if let Some(fallback) = fallback {
            routes.telegram_fallback = fallback;
        }
        if routes.telegram == Telegram::Ws {
            let reserve = routes.telegram_fallback.tag();
            entry.document["telegramWsFallback"] = json!(reserve);
            // This v3 snapshot only had the TCP bridge. Add the same coverage
            // for domains and other ports as in a newly configured profile.
            if entry.id == "direct-zapret" {
                let ws = find_rule(&entry.document, |r| r["outbound"] == "telegram-ws")?;
                let rules = array(&mut entry.document["routing"]["rules"])?;
                let index = rules
                    .iter()
                    .position(|r| r["action"] == "sniff")
                    .context("Нет правила распознавания доменов")?
                    + 1;
                rules.splice(index..index, self.telegram_rules(&ws, reserve)?);
            }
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
        Ok(BuiltIn {
            revision: self.revision,
            entry,
            routes,
        })
    }

    fn foreign_rules(
        &self,
        mixed: &Value,
        chatgpt: ForeignExit,
        foreign: ForeignExit,
    ) -> Result<Vec<Value>> {
        let mut sites = find_rule(mixed, |r| contains(&r["domain_suffix"], "openai.com"))?;
        array(&mut sites["domain_suffix"])?.retain(|d| self.foreign_site(d));
        let mut selected = Vec::new();
        if chatgpt != foreign {
            let mut openai = sites.clone();
            array(&mut openai["domain_suffix"])?.retain(|d| self.in_group("openai", d));
            ensure!(
                contains(&openai["domain_suffix"], "chatgpt.com")
                    && contains(&openai["domain_suffix"], "openai.com"),
                "В каталоге нет доменов ChatGPT"
            );
            array(&mut sites["domain_suffix"])?.retain(|name| !self.in_group("openai", name));
            openai["outbound"] = json!(chatgpt);
            selected.push(openai);
        }
        sites["outbound"] = json!(foreign);
        selected.push(sites);
        // Keep each signed rule intact, including any port or protocol limits.
        for mut rule in rules(mixed)?
            .iter()
            .filter(|r| foreign_service_rule(r))
            .cloned()
        {
            rule["outbound"] = json!(foreign);
            selected.push(rule);
        }
        for host in FOREIGN_SERVICES {
            ensure!(
                selected.iter().any(|r| contains(&r["domain"], host)),
                "В каталоге нет правила для {host}"
            );
        }
        Ok(selected)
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

    fn service_template(&self, rkn: RknRoutes, remaining: TrafficRoute) -> Result<Value> {
        let template = match (rkn.with_zapret, rkn.without_zapret, remaining) {
            (Service::Zapret, RknExit::Auto, TrafficRoute::Warp) => "warp-zapret",
            (Service::Zapret, RknExit::Auto, _) => "direct-zapret",
            (Service::Zapret, _, _) => "youtube-3ggl-direct",
            // Changing only one group in a full tunnel must not restore
            // unrelated direct exceptions for Twitch, GitHub assets, etc.
            (Service::Vless, _, TrafficRoute::Vless)
            | (_, RknExit::Vless, TrafficRoute::Vless)
            | (Service::Warp, _, TrafficRoute::Warp)
            | (_, RknExit::Warp, TrafficRoute::Warp)
            | (Service::Proton, _, TrafficRoute::Proton)
            | (_, RknExit::Proton, TrafficRoute::Proton) => "all-vless",
            _ => "blocked",
        };
        let mut all = self.source(template)?.document.clone();
        if template != "all-vless" {
            return Ok(all);
        }
        match remaining {
            TrafficRoute::Warp => {
                let warp = &self.source("warp-zapret")?.document;
                all["dns"] = warp["dns"].clone();
                all["routing"]["default_domain_resolver"] =
                    warp["routing"]["default_domain_resolver"].clone();
                all["routing"]["final"] = warp["routing"]["final"].clone();
            }
            TrafficRoute::Proton => {
                all["dns"] = self.source("direct-zapret")?.document["dns"].clone()
            }
            _ => {}
        }
        if rkn.without_zapret.tag() != Some(rkn.with_zapret.tag()) {
            // Keep the full template's LAN checks and DNS. Import just the
            // blocked-site routes and their protocol restrictions, in order.
            let blocked = rules(&self.source("blocked")?.document)?;
            let sniff = blocked
                .iter()
                .position(|r| r["action"] == "sniff")
                .context("Нет правила распознавания доменов")?;
            array(&mut all["routing"]["rules"])?.extend(
                blocked[sniff + 1..]
                    .iter()
                    .filter(|r| r["outbound"] == "vless" || r["action"] == "reject")
                    .cloned(),
            );
        }
        Ok(all)
    }

    fn telegram_rules(&self, ws: &Value, tag: &str) -> Result<[Value; 2]> {
        let domains = &self.shared["domains"]["telegram"];
        ensure!(
            contains(domains, "telegram.org") && ws["ip_cidr"].is_array(),
            "В каталоге нет доменов или сетей Telegram"
        );
        Ok([
            json!({"domain_suffix": domains, "outbound": tag}),
            json!({"ip_cidr": ws["ip_cidr"], "outbound": tag}),
        ])
    }

    fn services(&self, options: &Routes, fallback: TelegramFallback) -> Result<Value> {
        let local = &self.source("direct-zapret")?.document;
        let mixed = &self.source("youtube-3ggl-direct")?.document;
        let warp = &self.source("warp-zapret")?.document;
        let RknRoutes {
            with_zapret,
            without_zapret,
        } = options.rkn;
        let mut doc = self.service_template(options.rkn, options.remaining)?;
        match options.remaining {
            TrafficRoute::Warp if doc["routing"]["final"] != "warp" => set_default(&mut doc, warp)?,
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
            TrafficRoute::Vless if doc["routing"]["final"] != "vless" => {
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
        // The narrow TCP bridge goes before sniffing. Telegram HTTPS by
        // name, UDP and other TCP ports use the same exit as bridge failures.
        let tag = match options.telegram {
            Telegram::Ws => fallback.tag(),
            Telegram::Warp => "warp",
            Telegram::Vless => "vless",
            Telegram::Proton => "proton",
        };
        service_rules.extend(self.telegram_rules(&ws, tag)?);

        add_youtube(self, &mut doc, local, options.youtube, &mut service_rules)?;
        // Keep zapret's SNI rewrites and QUIC exceptions only for services
        // using it. In particular these must run before the broad domain rule.
        for (service, groups, special) in [
            (
                options.meta,
                &["instagram", "facebook"][..],
                meta_rule as fn(&Value) -> bool,
            ),
            (options.twitter, &["twitter"][..], twitter_rule),
        ] {
            if service == Service::Zapret {
                for rule in rules(local)?.iter().filter(|r| special(r)) {
                    if !service_rules.contains(rule) {
                        service_rules.push(rule.clone());
                    }
                }
            }
            let mut domains = find_rule(local, |r| contains(&r["domain_suffix"], "youtube.com"))?;
            array(&mut domains["domain_suffix"])?
                .retain(|d| groups.iter().any(|g| self.in_group(g, d)));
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
            && !(options.meta == Service::Zapret
                && with_zapret == Service::Zapret
                && without_zapret == RknExit::Vless)
        {
            array(&mut doc["dns"]["rules"])?.retain(|r| r["server"] != "meta-vless");
            array(&mut doc["dns"]["servers"])?.retain(|s| s["tag"] != "meta-vless");
        }
        if with_zapret != Service::Zapret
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

        let mixed_rules = rules(mixed)?;
        let mut result = Vec::new();
        for mut rule in rules(&doc)?.iter().cloned() {
            if youtube_rule(&rule)
                || meta_rule(&rule)
                || twitter_rule(&rule)
                || foreign_service_rule(&rule)
                || contains(&rule["process_name"], "Discord.exe")
                || rule["outbound"] == "telegram-ws"
                || rule["ip_cidr"] == ws["ip_cidr"]
            {
                continue;
            }
            // The blocked template turns DPI rules into VLESS rules. Only
            // those already using VLESS in the mixed template need a tunnel.
            // Compare whole rules before splitting shared service domains.
            if rule["outbound"] == "vless" {
                let tag = if mixed_rules.contains(&rule) {
                    let Some(exit) = without_zapret.tag() else {
                        continue;
                    };
                    exit
                } else {
                    with_zapret.tag()
                };
                rule["outbound"] = json!(tag);
            }
            if let Some(domains) = rule.get_mut("domain_suffix").and_then(Value::as_array_mut) {
                domains.retain(|d| {
                    !self.in_group("youtube", d)
                        && !self.in_group("instagram", d)
                        && !self.in_group("facebook", d)
                        && !self.in_group("twitter", d)
                        && !contains(&discord_names, d.as_str().unwrap_or_default())
                        && !self.foreign_site(d)
                        && !self.in_group("telegram", d)
                });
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
    catalog: &Catalog,
    doc: &mut Value,
    local: &Value,
    service: Service,
    service_rules: &mut Vec<Value>,
) -> Result<()> {
    // Cache exclusions, QUIC and address rewrites only belong to the local
    // YouTube route. Place them ahead of the generic domain/CDN matchers.
    let mut youtube = find_rule(local, |r| contains(&r["domain_suffix"], "youtube.com"))?;
    array(&mut youtube["domain_suffix"])?.retain(|d| catalog.in_group("youtube", d));
    let dns = array(&mut doc["dns"]["rules"])?;
    dns.retain(|r| !youtube_rule(r));
    if service != Service::Zapret {
        youtube["outbound"] = json!(service.tag());
        for group in ["youtubeKids", "youtubeEmbed"] {
            let names = catalog.shared["domains"][group]
                .as_array()
                .context("Нет дополнительных доменов YouTube")?;
            array(&mut youtube["domain_suffix"])?.extend(names.iter().cloned());
        }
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
fn meta_rule(rule: &Value) -> bool {
    contains(&rule["domain_suffix"], "instagram.com") && rule.get("domain_regex").is_some()
}
fn twitter_rule(rule: &Value) -> bool {
    matches!(
        rule["domain"].as_str(),
        Some("abs.twimg.com" | "pbs.twimg.com" | "video.twimg.com")
    )
}
// The signed catalog groups Google sign-in with AI Studio, the Office
// installer with its region check and the Twitch API with its playlist.
// Match the exact-name groups before inferring RKN routes from their exit.
const FOREIGN_SERVICES: [&str; 3] = ["gemini.google.com", "gql.twitch.tv", "ecs.office.com"];

fn foreign_service_rule(rule: &Value) -> bool {
    rule["outbound"] == "vless"
        && FOREIGN_SERVICES
            .iter()
            .any(|host| contains(&rule["domain"], host))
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
                assert!(names
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|d| catalog.in_group("openai", d)));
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
                        .retain(|d| !catalog.in_group("openai", d));
                } else {
                    // A full tunnel originally had only a final exit. Verify
                    // each inserted service still takes VLESS before comparing.
                    let rules = array(&mut doc["routing"]["rules"]).unwrap();
                    let sites = rules.remove(index);
                    assert_eq!(sites["outbound"], "vless");
                    assert!(contains(&sites["domain_suffix"], "claude.ai"));
                    for host in FOREIGN_SERVICES {
                        assert!(rules
                            .iter()
                            .any(|r| r["outbound"] == "vless" && contains(&r["domain"], host)));
                    }
                    rules.retain(|rule| !foreign_service_rule(rule));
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
    fn new_install_routes_rkn_sites_without_a_vless_server() {
        let catalog = bundled();
        let built = catalog.built_in("", None).unwrap();
        assert_eq!(built.entry.id, "configured");
        assert_eq!(
            built.routes.rkn,
            RknRoutes::new(Service::Zapret, RknExit::Warp)
        );
        assert_eq!(built.routes.telegram_fallback, TelegramFallback::Warp);
        let doc = &built.entry.document;
        assert_eq!(doc["routing"]["final"], "direct");
        assert_eq!(doc["dns"]["final"], "direct-doh");
        assert!(needs(doc, "warp"));
        for (host, tag) in [
            ("rutracker.org", "dpi"),
            ("vercel.app", "dpi"),
            ("portwatch-vi.xyz", "dpi"),
            ("fluxer.media", "warp"),
            ("ecs.office.com", "vless"),
            ("officecdn.microsoft.com", "vless"),
        ] {
            let rule = find_rule(doc, |r| {
                r["outbound"].is_string()
                    && (contains(&r["domain"], host) || contains(&r["domain_suffix"], host))
            })
            .unwrap();
            assert_eq!(rule["outbound"], tag);
        }
        let restored = catalog
            .built_in(&built.entry.key(), Some(built.routes))
            .unwrap();
        assert_eq!(restored.entry.document, *doc);
        let previous = catalog.built_in("recommended:direct-zapret", None).unwrap();
        assert_eq!(previous.routes.rkn.without_zapret, RknExit::Auto);
        assert_eq!(previous.entry.document["telegramWsFallback"], "warp");
        assert!(needs(&previous.entry.document, "warp"));
    }

    #[test]
    fn combined_rkn_settings_migrate_to_two_choices() {
        let mut saved = json!(Routes::default());
        saved.as_object_mut().unwrap().remove("rkn");
        for (old, first, second) in [
            ("zapret", "zapret", "auto"),
            ("mixedWarp", "zapret", "warp"),
            ("mixed", "zapret", "vless"),
            ("mixedProton", "zapret", "proton"),
            ("warp", "warp", "warp"),
            ("vless", "vless", "vless"),
            ("proton", "proton", "proton"),
        ] {
            saved["other"] = json!(old);
            let routes: Routes = serde_json::from_value(saved.clone()).unwrap();
            let migrated = json!(routes);
            assert!(migrated.get("other").is_none());
            assert_eq!(
                migrated["rkn"],
                json!({"withZapret":first,"withoutZapret":second})
            );
            assert_eq!(serde_json::from_value::<Routes>(migrated).unwrap(), routes);
        }
        saved["other"] = json!("invalid");
        assert!(serde_json::from_value::<Routes>(saved).is_err());
        let mut split = json!(Routes::default());
        split["rkn"]["withoutZapret"] = json!("zapret");
        assert!(serde_json::from_value::<Routes>(split).is_err());
    }

    fn rkn_combinations() -> impl Iterator<Item = RknRoutes> {
        use Service::{Proton, Vless, Warp, Zapret};
        let tunnels = [
            RknExit::Auto,
            RknExit::Warp,
            RknExit::Vless,
            RknExit::Proton,
        ];
        [Zapret, Warp, Vless, Proton]
            .into_iter()
            .flat_map(move |first| tunnels.map(|second| RknRoutes::new(first, second)))
    }

    #[test]
    fn rkn_groups_route_independently_and_keep_service_overrides() {
        let catalog = bundled();
        let exit = |tag| match tag {
            "proton" => "wireguard-warp",
            _ => tag,
        };
        for rkn in rkn_combinations() {
            let first = exit(rkn.with_zapret.tag());
            let second = rkn.without_zapret.tag().map(exit);
            for (remaining, default, resolver) in [
                (TrafficRoute::Direct, "direct", "direct-doh"),
                (TrafficRoute::Warp, "warp", "warp-doh"),
                (TrafficRoute::Vless, "vless", "vless-dns"),
                (TrafficRoute::Proton, "wireguard-warp", "wireguard-dns"),
            ] {
                let routes = Routes {
                    rkn,
                    ru: remaining,
                    remaining,
                    telegram: Telegram::Warp,
                    ..Routes::default()
                };
                let built = catalog.built_in("", Some(routes)).unwrap();
                let doc = &built.entry.document;
                validation::parse(&doc.to_string()).unwrap();
                assert_eq!(built.routes.rkn, rkn);
                assert_eq!(doc["routing"]["final"], default);
                assert_eq!(doc["dns"]["final"], resolver);
                let ordered = rules(doc).unwrap();
                for (host, expected) in [
                    ("rutracker.org", first),
                    ("vercel.app", first),
                    ("portwatch-vi.xyz", first),
                    ("fluxer.media", second.unwrap_or(default)),
                    ("ecs.office.com", "vless"),
                    ("officecdn.microsoft.com", "vless"),
                    ("accounts.google.com", "vless"),
                    ("www.googleapis.com", "vless"),
                    ("play.googleapis.com", default),
                    ("gemini.google.com", "vless"),
                    ("gql.twitch.tv", "vless"),
                    ("usher.ttvnw.net", "vless"),
                    ("telegram.org", "warp"),
                    ("youtube.com", "dpi"),
                ] {
                    let matches = |r: &Value| {
                        (contains(&r["domain"], host) || contains(&r["domain_suffix"], host))
                            && (host != "fluxer.media"
                                || (r["network"] == "tcp" && r["port"] == 443))
                    };
                    let tag = ordered
                        .iter()
                        .filter(|r| matches(r))
                        .find_map(|r| r["outbound"].as_str())
                        .unwrap_or(default);
                    assert_eq!(tag, expected, "{rkn:?} {host} via {default}");
                    if remaining == TrafficRoute::Direct
                        && ["vercel.app", "portwatch-vi.xyz"].contains(&host)
                    {
                        let proton = dns_rules(doc)
                            .unwrap()
                            .iter()
                            .any(|r| matches(r) && r["server"] == "wireguard-dns");
                        assert_eq!(proton, expected == "wireguard-warp", "{rkn:?} {host}");
                    }
                }
                // A different choice in one group must not reintroduce public
                // direct routes (Twitch, GitHub assets) in a full tunnel.
                if first != "dpi" && (first == default || second == Some(default)) {
                    assert!(ordered
                        .iter()
                        .any(|r| contains(&r["domain_suffix"], "localhost")));
                    assert!(ordered.iter().all(|r| r["outbound"] != "direct"
                        || r["ip_is_private"] == true
                        || contains(&r["domain_suffix"], "localhost")));
                }
            }
        }
    }

    #[test]
    fn no_rule_defers_only_the_second_rkn_group_to_region_routing() {
        let catalog = bundled();
        for (first, remaining) in [
            (Service::Warp, TrafficRoute::Warp),
            (Service::Vless, TrafficRoute::Vless),
            (Service::Proton, TrafficRoute::Proton),
        ] {
            let options = Routes {
                rkn: RknRoutes::new(first, RknExit::Auto),
                remaining,
                ru: TrafficRoute::Direct,
                ..Routes::default()
            };
            let doc = catalog.built_in("", Some(options)).unwrap().entry.document;
            validation::parse(&doc.to_string()).unwrap();
            let ordered = rules(&doc).unwrap();
            let region = ordered
                .iter()
                .position(|r| contains(&r["domain_suffix"], "ru"))
                .unwrap();
            for host in ["rutracker.org", "portwatch-vi.xyz", "vercel.app"] {
                assert!(ordered[..region].iter().any(|r| {
                    r["outbound"] == doc["routing"]["final"]
                        && (contains(&r["domain"], host) || contains(&r["domain_suffix"], host))
                }));
            }
            assert!(!ordered
                .iter()
                .any(|r| contains(&r["domain_suffix"], "fluxer.media")
                    && r["network"] == "tcp"
                    && r["port"] == 443));
        }
    }

    #[test]
    fn telegram_reserve_is_independent_of_rkn_and_handles_all_other_telegram_traffic() {
        let catalog = bundled();
        for rkn in [
            RknExit::Auto,
            RknExit::Warp,
            RknExit::Vless,
            RknExit::Proton,
        ] {
            for (saved, tag) in [
                (None, "warp"),
                (Some("direct"), "warp"),
                (Some("warp"), "warp"),
                (Some("vless"), "vless"),
            ] {
                let mut options = json!(Routes {
                    rkn: RknRoutes::new(Service::Zapret, rkn),
                    ..Default::default()
                });
                if let Some(value) = saved {
                    options["telegramFallback"] = json!(value);
                } else {
                    options.as_object_mut().unwrap().remove("telegramFallback");
                }
                let built = catalog
                    .built_in("", Some(serde_json::from_value(options).unwrap()))
                    .unwrap();
                let doc = &built.entry.document;
                assert_eq!(json!(built.routes)["telegramFallback"], tag);
                assert_eq!(doc["telegramWsFallback"], tag);
                assert!(needs(doc, tag));
                validation::parse(&doc.to_string()).unwrap();
                let rules = rules(doc).unwrap();
                let sniff = rules.iter().position(|r| r["action"] == "sniff").unwrap();
                let ws = find_rule(doc, |r| r["outbound"] == "telegram-ws").unwrap();
                assert!(rules[..sniff].contains(&ws));
                assert_eq!(ws["network"], "tcp");
                assert_eq!(ws["port"], json!([80, 443, 5222]));
                let other = json!({"ip_cidr": ws["ip_cidr"], "outbound": tag});
                assert!(rules[sniff + 1..].contains(&other));
                assert_eq!(
                    rules
                        .iter()
                        .filter(|r| r["ip_cidr"] == ws["ip_cidr"])
                        .count(),
                    2
                );
                for name in catalog.shared["domains"]["telegram"].as_array().unwrap() {
                    let mut matching = rules
                        .iter()
                        .filter(|r| contains(&r["domain_suffix"], name.as_str().unwrap()));
                    assert_eq!(matching.next().unwrap()["outbound"], tag, "{name}");
                    assert!(
                        matching.next().is_none(),
                        "shadowed Telegram rule for {name}"
                    );
                }
                let fluxer = rules.iter().find(|r| {
                    contains(&r["domain_suffix"], "fluxer.media")
                        && r["network"] == "tcp"
                        && r["port"] == 443
                });
                assert_eq!(
                    fluxer.and_then(|r| r["outbound"].as_str()),
                    match rkn {
                        RknExit::Proton => Some("wireguard-warp"),
                        other => other.tag(),
                    }
                );
                let restored = catalog.built_in("", Some(built.routes)).unwrap();
                assert_eq!(restored.entry.document, *doc);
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
            selected.telegram_fallback = TelegramFallback::Vless;
            let mut built = catalog.built_in("", Some(selected)).unwrap();
            assert!(built.entry.document.get("telegramWsFallback").is_none());
            assert_eq!(built.entry.document, original.entry.document);
            assert_eq!(built.routes.telegram_fallback, TelegramFallback::Vless);
            built.routes.telegram = Telegram::Ws;
            let restored = catalog.built_in("", Some(built.routes)).unwrap();
            assert_eq!(restored.entry.document["telegramWsFallback"], "vless");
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
                    rkn: RknRoutes::new(Service::Proton, RknExit::Proton),
                    ..base.clone()
                },
                "domain",
                "portwatch-vi.xyz",
            ),
            (
                Routes {
                    rkn: RknRoutes::new(Service::Zapret, RknExit::Proton),
                    ..base.clone()
                },
                "domain_suffix",
                "fluxer.media",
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
                // Fluxer signaling is TCP/443 only. A matching DNS detour
                // would also change the address used for direct UDP media.
                let dns_via_proton = dns_rules(doc)
                    .unwrap()
                    .iter()
                    .any(|r| contains(&r[field], target) && r["server"] == "wireguard-dns");
                assert_eq!(dns_via_proton, target != "fluxer.media", "{choice:?}");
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
    fn foreign_services_are_independent_of_both_rkn_choices() {
        let catalog = bundled();
        for (foreign, tag) in [
            (ForeignExit::Vless, "vless"),
            (ForeignExit::Proton, "wireguard-warp"),
        ] {
            for rkn in rkn_combinations() {
                let routes = Routes {
                    foreign,
                    rkn,
                    ..Default::default()
                };
                let built = catalog.built_in("", Some(routes)).unwrap();
                let doc = &built.entry.document;
                let rules = rules(doc).unwrap();
                for host in [
                    "accounts.google.com",
                    "www.googleapis.com",
                    "ecs.office.com",
                    "officecdn.microsoft.com",
                    "f.c2r.ts.cdn.office.net",
                    "mrodevicemgr.officeapps.live.com",
                    "gql.twitch.tv",
                    "usher.ttvnw.net",
                ] {
                    let mut exact = rules
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| contains(&r["domain"], host));
                    let (index, rule) = exact
                        .next()
                        .unwrap_or_else(|| panic!("missing {host} for {rkn:?}"));
                    assert!(exact.next().is_none(), "duplicate route for {host}");
                    assert_eq!(rule["outbound"], tag);
                    assert!(rule.get("network").is_none());
                    assert!(rule.get("port").is_none());
                    if let Some(suffix) = host
                        .strip_prefix("gql.")
                        .or_else(|| host.strip_prefix("usher."))
                    {
                        let general = rules
                            .iter()
                            .position(|r| contains(&r["domain_suffix"], suffix))
                            .unwrap();
                        assert!(index < general);
                        assert_eq!(rules[general]["outbound"], "direct");
                    }
                    let proton_dns = dns_rules(doc)
                        .unwrap()
                        .iter()
                        .any(|r| contains(&r["domain"], host) && r["server"] == "wireguard-dns");
                    assert_eq!(proton_dns, foreign == ForeignExit::Proton);
                }
            }
        }
    }

    #[test]
    fn shared_proton_needs_warp_without_vless() {
        let catalog = bundled();
        for rkn in rkn_combinations()
            .filter(|r| r.with_zapret != Service::Vless && r.without_zapret != RknExit::Vless)
        {
            for remaining in [
                TrafficRoute::Direct,
                TrafficRoute::Proton,
                TrafficRoute::Warp,
            ] {
                for via in [None, Some(WireGuardHop::Warp)] {
                    let choice = Routes {
                        rkn,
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
    fn last_proton_route_removed_keeps_only_explicit_warp_dependencies() {
        let catalog = bundled();
        for exit in [RknExit::Auto, RknExit::Warp] {
            let choice = Routes {
                rkn: RknRoutes::new(Service::Zapret, exit),
                telegram_fallback: TelegramFallback::Vless,
                wireguard_via: Some(WireGuardHop::Warp),
                chatgpt: Some(ForeignExit::Vless),
                ..Default::default()
            };
            let built = catalog.built_in("", Some(choice)).unwrap();
            assert_eq!(built.routes.wireguard_via, None);
            assert_eq!(built.routes.chatgpt, None);
            let doc = &built.entry.document;
            assert_eq!(needs(doc, "warp"), exit == RknExit::Warp);
            assert!(!needs(doc, "wireguard"));
            assert!(!doc.to_string().contains("wireguard"));
        }
    }

    #[test]
    fn legacy_snapshots_keep_their_keys_and_rules_under_one_built_in_name() {
        let catalog = bundled();
        for entry in &catalog.profiles {
            let selected = catalog.built_in(&entry.key(), None).unwrap();
            assert_eq!(selected.entry.key(), entry.key());
            assert_eq!(selected.entry.name(), "Встроенный профиль");
            let mut document = selected.entry.document;
            document["name"] = entry.document["name"].clone();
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
                    !contains(&r["domain_suffix"], "chatgpt.com") && !foreign_service_rule(r)
                });
            }
            if entry.id == "direct-zapret" {
                assert_eq!(
                    document
                        .as_object_mut()
                        .unwrap()
                        .remove("telegramWsFallback"),
                    Some(json!("warp"))
                );
                let ws = find_rule(&document, |r| r["outbound"] == "telegram-ws").unwrap();
                let additions = catalog.telegram_rules(&ws, "warp").unwrap();
                let rules = array(&mut document["routing"]["rules"]).unwrap();
                for extra in additions {
                    let index = rules.iter().position(|r| r == &extra).unwrap();
                    rules.remove(index);
                }
            }
            assert_eq!(document, entry.document);
            let rebuilt = catalog.built_in("", Some(selected.routes)).unwrap();
            assert_eq!(rebuilt.entry.name(), "Встроенный профиль");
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
                    let foreign = catalog
                        .foreign_rules(
                            &catalog.source("youtube-3ggl-direct").unwrap().document,
                            ForeignExit::Vless,
                            ForeignExit::Vless,
                        )
                        .unwrap();
                    let rules = array(&mut doc["routing"]["rules"]).unwrap();
                    assert!(rules.windows(foreign.len()).any(|group| group == foreign));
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
    fn a_new_signed_domain_inherits_the_selected_service_route() {
        let mut catalog = bundled();
        let host = "catalog-test.example.org";
        array(&mut catalog.shared["domains"]["twitter"])
            .unwrap()
            .push(json!(host));
        for entry in &mut catalog.profiles {
            for rule in array(&mut entry.document["routing"]["rules"]).unwrap() {
                if contains(&rule["domain_suffix"], "twitter.com") {
                    array(&mut rule["domain_suffix"]).unwrap().push(json!(host));
                }
            }
        }
        for twitter in [
            Service::Zapret,
            Service::Vless,
            Service::Warp,
            Service::Proton,
        ] {
            let built = catalog
                .built_in(
                    "",
                    Some(Routes {
                        twitter,
                        ..Routes::default()
                    }),
                )
                .unwrap();
            let matches: Vec<_> = rules(&built.entry.document)
                .unwrap()
                .iter()
                .filter(|rule| contains(&rule["domain_suffix"], host))
                .collect();
            assert_eq!(matches.len(), 1);
            let resolved = if twitter == Service::Proton {
                "wireguard-warp"
            } else {
                twitter.tag()
            };
            assert_eq!(matches[0]["outbound"], resolved);
            assert!(contains(&matches[0]["domain_suffix"], "twitter.com"));
        }
    }

    #[test]
    fn refresh_uses_new_signed_rules_and_keeps_service_choices() {
        let mut catalog = bundled();
        let routes = Routes {
            youtube: Service::Vless,
            rkn: RknRoutes::new(Service::Zapret, RknExit::Auto),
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
    fn built_in_keeps_bodycam_separate_from_discord_and_cdn_rules() {
        let catalog = bundled();
        for discord in [Service::Zapret, Service::Vless] {
            let options = Routes {
                discord,
                ..Routes::default()
            };
            let built = catalog.built_in("", Some(options)).unwrap();
            let routes = rules(&built.entry.document).unwrap();
            let peer = routes
                .iter()
                .position(|r| contains(&r["process_name"], "Bodycam-Win64-Shipping.exe"))
                .unwrap();
            let api = routes
                .iter()
                .position(|r| contains(&r["domain"], "api.epicgames.dev"))
                .unwrap();
            let sniff = routes.iter().position(|r| r["action"] == "sniff").unwrap();
            let cdn = routes
                .iter()
                .position(|r| contains(&r["ip_cidr"], "104.16.0.0/13"))
                .unwrap();
            assert!(peer < sniff && sniff < api && api < cdn);
            assert_eq!(routes[peer]["outbound"], "direct");
            assert_eq!(routes[api]["outbound"], "direct");
        }
    }

    #[test]
    fn proton_t3_and_crl_hosts_use_zapret_only_when_selected_for_blocked_sites() {
        let catalog = bundled();
        for rkn in rkn_combinations() {
            let options = Routes {
                rkn,
                ..Routes::default()
            };
            let built = catalog.built_in("", Some(options)).unwrap();
            let routes = rules(&built.entry.document).unwrap();
            for (host, port) in [
                ("t3.codes", 443),
                ("yr2.c.lencr.org", 80),
                ("ye2.c.lencr.org", 80),
                ("ye1.c.lencr.org", 80),
                ("yr1.c.lencr.org", 80),
            ] {
                assert_eq!(
                    routes.iter().any(|r| contains(&r["domain"], host)
                        && r["network"] == "tcp"
                        && r["port"] == port
                        && r["outbound"] == "dpi"),
                    rkn.with_zapret == Service::Zapret,
                    "{rkn:?} {host}"
                );
            }
            let web = routes
                .iter()
                .filter(|r| contains(&r["domain_suffix"], "protonvpn.com"))
                .collect::<Vec<_>>();
            if rkn.with_zapret != Service::Zapret {
                assert!(web.is_empty(), "{rkn:?}");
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
                    "{rkn:?} TCP/{port}"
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
                        rkn: RknRoutes::new(Service::Zapret, RknExit::Vless),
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
        let named = [
            "www.youtube.com",
            "rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com",
            "rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com",
        ];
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
                        rkn: RknRoutes::new(Service::Zapret, RknExit::Vless),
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
                for (rule, host) in routes[index - named.len()..index].iter().zip(named) {
                    assert_eq!(rule["domain"], host);
                    assert_eq!(rule["override_address"], host);
                }
                assert!(routes[index + 1..].iter().any(|r| {
                    r["action"] == "reject"
                        && r["network"] == "udp"
                        && r["domain_regex"] == regional["domain_regex"]
                        && youtube_rule(r)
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
                for host in named {
                    assert!(!routes.iter().any(|r| r["override_address"] == host));
                }
                assert!(!dns.iter().any(youtube_rule));
            }
        }
    }

    #[test]
    fn independent_routes_keep_exit_and_rule_priority() {
        let catalog = bundled();
        let services = [Service::Zapret, Service::Warp, Service::Vless];
        for rkn in [
            RknRoutes::new(Service::Zapret, RknExit::Auto),
            RknRoutes::new(Service::Zapret, RknExit::Warp),
            RknRoutes::new(Service::Zapret, RknExit::Vless),
            RknRoutes::new(Service::Warp, RknExit::Warp),
            RknRoutes::new(Service::Vless, RknExit::Vless),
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
                                rkn,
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
            options.rkn.with_zapret == Service::Warp
                || options.rkn.without_zapret == RknExit::Warp
                || options.ru == TrafficRoute::Warp
                || options.remaining == TrafficRoute::Warp
                || options.telegram == Telegram::Warp
                || (options.telegram == Telegram::Ws
                    && options.telegram_fallback == TelegramFallback::Warp)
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
        if options.rkn.with_zapret == Service::Zapret && options.rkn.without_zapret != RknExit::Auto
        {
            let tag = options.rkn.without_zapret.tag().unwrap();
            assert_eq!(first("domain_suffix", "fluxer.media")["outbound"], tag);
            assert_eq!(first("domain_suffix", "vercel.app")["outbound"], "dpi");
        }
        if options.telegram == Telegram::Ws {
            let reserve = options.telegram_fallback.tag();
            assert_eq!(doc["telegramWsFallback"], reserve);
            assert_eq!(first("domain_suffix", "t.me")["outbound"], reserve);
        }
        assert!(
            ordered.iter().position(|r| r["ip_is_private"] == true)
                < ordered.iter().position(|r| r.get("process_name").is_some())
        );
    }

    #[test]
    fn retired_ai_selection_does_not_override_google_or_other_applications() {
        let catalog = bundled();
        for ai in [Value::Null, json!("warp"), json!("vless")] {
            let mut saved = serde_json::to_value(Routes {
                remaining: TrafficRoute::Warp,
                ru: TrafficRoute::Warp,
                rkn: RknRoutes::new(Service::Warp, RknExit::Warp),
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
            for name in ["accounts.google.com", "www.googleapis.com"] {
                let rule = find_rule(doc, |r| contains(&r["domain"], name)).unwrap();
                assert!(contains(&rule["domain"], "gemini.google.com"));
                assert_eq!(rule["outbound"], "vless");
            }
            for name in [
                "play.googleapis.com",
                "play.google.com",
                "docs.google.com",
                "auth0.com",
            ] {
                assert!(
                    !rules(doc).unwrap().iter().any(
                        |r| contains(&r["domain"], name) || contains(&r["domain_suffix"], name)
                    ),
                    "{name}"
                );
            }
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
                rkn: RknRoutes::new(Service::Warp, RknExit::Warp),
                ..Default::default()
            },
        ] {
            let built = catalog.built_in("", Some(update)).unwrap();
            check_choices(built.routes, &built.entry.document);
        }
    }
}
