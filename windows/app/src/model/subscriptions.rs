use super::{network, Model, Server, Settings};
use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, SystemTime},
};

type Nodes = Vec<(String, String)>;
pub(super) struct Download {
    url: String,
    response: Receiver<Result<Nodes, String>>,
}

impl Model {
    pub fn downloading(&self) -> bool {
        self.refreshing_subscription().is_some()
    }

    pub fn refreshing_subscription(&self) -> Option<&str> {
        self.subscription
            .as_ref()
            .map(|download| download.url.as_str())
            .or(self.applying_subscription.as_deref())
    }

    pub(super) fn mark_subscription_updated(&mut self, url: String) {
        self.subscription_checks_until
            .insert(url, SystemTime::now() + Duration::from_secs(2));
    }

    pub fn import_subscription(&mut self, url: &str) -> Result<(), String> {
        self.ready()?;
        if self.downloading() {
            return Err("Подписка уже загружается".into());
        }
        let url = network::subscription_url(url)?;
        let request = url.clone();
        let (tx, response) = mpsc::channel();
        thread::Builder::new()
            .name("V2DPI subscription".into())
            .spawn(move || {
                let _ = tx.send(network::download_subscription(&request));
            })
            .map_err(|e| e.to_string())?;
        self.notice = None;
        self.subscription_checks_until.remove(&url);
        self.subscription = Some(Download { url, response });
        Ok(())
    }

    pub(super) fn poll_subscription(&mut self) {
        let now = SystemTime::now();
        self.subscription_checks_until
            .retain(|_, until| *until > now);
        if self.busy {
            return;
        }
        let Some(download) = &self.subscription else {
            return;
        };
        let result = match download.response.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Загрузка прервана".into()),
        };
        let url = self.subscription.take().unwrap().url;
        let result = result.and_then(|nodes| {
            let next = replace(&self.settings, &url, nodes, self.enabled)?;
            self.save_catalog(next)?;
            self.probes.cancel();
            Ok(())
        });
        if result.is_ok() {
            if self.busy {
                // The live connection must accept the new routes before settings are saved.
                self.applying_subscription = Some(url);
            } else {
                self.mark_subscription_updated(url);
            }
        }
        self.remember_error(result);
    }
}

fn replace(
    settings: &Settings,
    url: &str,
    nodes: Nodes,
    connected: bool,
) -> Result<Settings, String> {
    let mut next = settings.clone();
    next.servers.clear();
    next.selected = None;
    let mut incoming: HashMap<_, _> = nodes
        .iter()
        .map(|(name, uri)| Ok((network::server_identity(uri)?, (name, uri))))
        .collect::<Result<_, String>>()?;
    for (i, old) in settings.servers.iter().enumerate() {
        let mut server = old.clone();
        let selected = Some(i) == settings.selected;
        if old.subscription.as_deref() == Some(url) {
            match incoming.remove(&network::server_identity(&old.uri)?) {
                Some((name, uri)) => {
                    server.name.clone_from(name);
                    server.uri.clone_from(uri);
                }
                None if connected && !settings.cascade.enabled && settings.uses_server(i) => {
                    return Err("Подписка больше не содержит активный сервер. Выберите другой сервер и обновите подписку.".into());
                }
                None => continue,
            }
        }
        if selected {
            next.selected = Some(next.servers.len());
        }
        next.servers.push(server);
    }
    for (name, uri) in &nodes {
        if incoming.remove(&network::server_identity(uri)?).is_some() {
            next.servers.push(Server {
                name: name.clone(),
                uri: uri.clone(),
                subscription: Some(url.into()),
                priority: None,
            });
        }
    }
    next.deduplicate_servers();
    if next.selected.is_none() && !next.servers.is_empty() {
        next.selected = Some(0);
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(n: &str) -> (String, String) {
        (
            n.into(),
            format!("vless://test@{n}.example.com:443?security=tls#{n}"),
        )
    }

    #[test]
    fn first_subscription_changes_the_vless_route_but_renaming_a_node_does_not() {
        let url = "https://example.com/feed";
        let state = Settings {
            profile: "personal".into(),
            profiles: vec![crate::settings::Profile {
                key: "personal".into(),
                name: "VLESS".into(),
                json: network::builtin_profile("all-vless.json").unwrap(),
            }],
            ..Settings::default()
        };
        let first = replace(&state, url, vec![node("a")], true).unwrap();
        assert_eq!(first.selected, Some(0));
        assert!(state.server_route_changed(&first).unwrap());
        let renamed = ("Renamed".into(), node("a").1.replace("#a", "#Renamed"));
        let refreshed = replace(&first, url, vec![renamed, node("b")], true).unwrap();
        assert!(!first.server_route_changed(&refreshed).unwrap());
    }

    #[test]
    fn refresh_preserves_selection_and_protects_active_node() {
        let url = "https://feed.example/key";
        let mut state =
            replace(&Settings::default(), url, vec![node("a"), node("b")], false).unwrap();
        state.selected = Some(1);
        let refreshed = replace(&state, url, vec![node("b"), node("c")], true).unwrap();
        assert_eq!(refreshed.selected, Some(0));
        assert_eq!(refreshed.servers.len(), 2);
        assert_eq!(refreshed.servers[0].name, "b");
        assert!(replace(&state, url, vec![node("a")], true).is_err());
        state.profile = "personal".into();
        state.profiles.push(crate::settings::Profile {
            key: state.profile.clone(),
            name: "Direct".into(),
            json: network::builtin_profile("direct-zapret.json").unwrap(),
        });
        let direct = replace(&state, url, vec![node("a")], true).unwrap();
        assert_eq!(direct.selected, Some(0));
        assert!(!state.server_route_changed(&direct).unwrap());
    }

    #[test]
    fn overlapping_feeds_preserve_manual_servers_and_the_original_subscription() {
        let first = "https://example.com/first";
        let second = "https://example.com/second";
        let mut state = Settings::default();
        state.servers.push(Server {
            name: "My server".into(),
            uri: node("a").1.replace("#a", "&sni=A.EXAMPLE.COM#personal"),
            subscription: None,
            priority: None,
        });
        state.selected = Some(0);
        let state = replace(&state, first, vec![node("a"), node("b")], true).unwrap();
        let state = replace(&state, second, vec![node("a"), node("b"), node("c")], true).unwrap();
        assert_eq!(state.servers.len(), 3);
        assert_eq!(state.selected, Some(0));
        assert_eq!(state.servers[0].name, "My server");
        assert!(state.servers[0].subscription.is_none());
        assert_eq!(state.servers[1].subscription.as_deref(), Some(first));
        assert_eq!(state.servers[2].subscription.as_deref(), Some(second));
    }
}
