use anyhow::Result;
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

pub(super) struct Endpoint {
    pub interface: u32,
    pub alias: String,
    pub remote: Ipv4Addr,
    pub source: Ipv4Addr,
    pub network: Option<String>,
}

pub(super) struct UplinkMonitor {
    bound: Endpoint,
    last_network: Option<String>,
    next_check: Instant,
}

impl UplinkMonitor {
    pub(super) fn new(bound: Endpoint) -> Self {
        Self {
            last_network: bound.network.clone(),
            bound,
            next_check: Instant::now(),
        }
    }

    pub(super) fn failure(
        &mut self,
        now: Instant,
        current: impl FnOnce(Ipv4Addr) -> Result<Endpoint>,
    ) -> Option<String> {
        if now < self.next_check {
            return None;
        }
        self.next_check = now + Duration::from_secs(2);
        let network = match self.current_network(current) {
            Ok(network) => network,
            Err(error) => return Some(error),
        };
        // NLA can briefly report zero or a stale GUID while an adapter settles.
        // Confirm a new identity on two consecutive polls. An unknown sample
        // breaks the streak but never replaces the last confirmed identity.
        if network.is_some() && self.last_network == network {
            if self.bound.network.is_none() {
                self.bound.network.clone_from(&network);
            } else if self.bound.network != network {
                return Some("Изменилась сеть Windows.".into());
            }
        }
        self.last_network = network;
        None
    }

    pub(super) fn cache_network(&self) -> Option<&str> {
        // Do not publish counters under the previous network during a transition.
        self.bound
            .network
            .as_deref()
            .filter(|key| self.last_network.as_deref() == Some(*key))
    }

    pub(super) fn check(
        &self,
        current: impl FnOnce(Ipv4Addr) -> Result<Endpoint>,
    ) -> Option<String> {
        // An engine has already exited, so there is no second poll. Classify
        // distinct known identities as recoverable, without hiding engine errors
        // merely because Windows cannot report a GUID.
        match self.current_network(current) {
            Err(error) => Some(error),
            Ok(Some(key)) if self.bound.network.as_ref().is_some_and(|old| *old != key) => {
                Some("Изменилась сеть Windows.".into())
            }
            _ => None,
        }
    }

    fn current_network(
        &self,
        current: impl FnOnce(Ipv4Addr) -> Result<Endpoint>,
    ) -> Result<Option<String>, String> {
        let active = current(self.bound.remote)
            .map_err(|error| format!("Исходящая сеть недоступна: {error}."))?;
        if active.interface != self.bound.interface
            || active.alias != self.bound.alias
            || active.remote != self.bound.remote
            || active.source != self.bound.source
        {
            return Err("Сетевой интерфейс или его IPv4-адрес изменился.".into());
        }
        Ok(active.network)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(network: Option<&str>) -> Endpoint {
        Endpoint {
            interface: 1,
            alias: "Wi-Fi".into(),
            source: Ipv4Addr::new(192, 0, 2, 10),
            remote: Ipv4Addr::new(192, 0, 2, 50),
            network: network.map(str::to_owned),
        }
    }

    fn poll(monitor: &mut UplinkMonitor, network: Option<&str>) -> bool {
        monitor
            .failure(monitor.next_check, |_| Ok(endpoint(network)))
            .is_some()
    }

    #[test]
    fn same_route_new_network_needs_two_separate_polls() {
        let mut monitor = UplinkMonitor::new(endpoint(Some("home")));
        let now = monitor.next_check;
        assert_eq!(monitor.cache_network(), Some("home"));
        assert!(!poll(&mut monitor, Some("work")));
        assert_eq!(monitor.cache_network(), None);
        assert!(monitor
            .failure(now + Duration::from_secs(1), |_| panic!("early poll"))
            .is_none());
        assert!(poll(&mut monitor, Some("work")));
        let mut restored = UplinkMonitor::new(endpoint(Some("work")));
        assert!(!poll(&mut restored, Some("work")));
        assert_eq!(restored.cache_network(), Some("work"));
    }

    #[test]
    fn transient_or_missing_guid_does_not_restart_or_replace_known_network() {
        let mut monitor = UplinkMonitor::new(endpoint(Some("home")));
        for _ in 0..30 {
            assert!(!poll(&mut monitor, None));
            assert_eq!(monitor.cache_network(), None);
        }
        for key in [
            Some("work"),
            None,
            Some("third"),
            Some("work"),
            Some("home"),
        ] {
            assert!(!poll(&mut monitor, key));
        }
        assert_eq!(monitor.cache_network(), Some("home"));
        for key in [None, Some("work"), None, Some("work")] {
            assert!(!poll(&mut monitor, key));
        }
        assert!(poll(&mut monitor, Some("work")));
    }

    #[test]
    fn late_guid_becomes_baseline_without_reconnecting() {
        let mut monitor = UplinkMonitor::new(endpoint(None));
        for key in [None, None, Some("transient"), Some("home")] {
            assert!(!poll(&mut monitor, key));
            assert_eq!(monitor.cache_network(), None);
        }
        assert!(!poll(&mut monitor, Some("home")));
        assert_eq!(monitor.cache_network(), Some("home"));
        assert!(!poll(&mut monitor, Some("work")));
        assert!(poll(&mut monitor, Some("work")));
    }

    #[test]
    fn stopped_engine_can_recover_when_both_known_networks_differ() {
        let monitor = UplinkMonitor::new(endpoint(Some("home")));
        assert!(monitor.check(|_| Ok(endpoint(Some("work")))).is_some());
        assert!(monitor.check(|_| Ok(endpoint(Some("home")))).is_none());
        assert!(monitor.check(|_| Ok(endpoint(None))).is_none());
        let unknown = UplinkMonitor::new(endpoint(None));
        assert!(unknown.check(|_| Ok(endpoint(Some("home")))).is_none());
    }

    #[test]
    fn monitor_detects_adapter_change_dhcp_renewal_and_lost_route() {
        let remote = Ipv4Addr::new(192, 0, 2, 50);
        let source = Ipv4Addr::new(192, 0, 2, 10);
        let endpoint = |interface, source| Endpoint {
            interface,
            alias: format!("NIC {interface}"),
            remote,
            source,
            network: None,
        };
        let mut monitor = UplinkMonitor::new(endpoint(1, source));
        let now = monitor.next_check;
        assert!(monitor
            .failure(now, |ip| {
                assert_eq!(ip, remote);
                Ok(endpoint(1, source))
            })
            .is_none());
        assert!(monitor
            .failure(now, |_| panic!("unexpected route lookup"))
            .is_none());
        for (elapsed, candidate) in [
            (2, Ok(endpoint(2, source))),
            (4, Ok(endpoint(1, Ipv4Addr::new(192, 0, 2, 20)))),
            (6, Err(anyhow::anyhow!("no default route"))),
        ] {
            assert!(monitor
                .failure(now + Duration::from_secs(elapsed), |_| candidate)
                .is_some());
        }
    }
}
