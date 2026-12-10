use anyhow::Result;
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

#[derive(PartialEq, Eq)]
pub(super) struct Endpoint {
    pub interface: u32,
    pub alias: String,
    pub remote: Ipv4Addr,
    pub source: Ipv4Addr,
}

pub(super) struct UplinkMonitor {
    bound: Endpoint,
    next_check: Instant,
}

impl UplinkMonitor {
    pub(super) fn new(bound: Endpoint) -> Self {
        Self {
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
        self.check(current)
    }

    pub(super) fn check(
        &self,
        current: impl FnOnce(Ipv4Addr) -> Result<Endpoint>,
    ) -> Option<String> {
        // Reuse the resolved VLESS IP. Checking local route and address tables
        // does not generate traffic or depend on an external DNS/HTTPS service.
        match current(self.bound.remote) {
            Ok(active) if active == self.bound => None,
            Ok(_) => Some("Сетевой интерфейс или его IPv4-адрес изменился.".into()),
            Err(error) => Some(format!("Исходящая сеть недоступна: {error}.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_detects_adapter_change_dhcp_renewal_and_lost_route() {
        let remote = Ipv4Addr::new(192, 0, 2, 50);
        let source = Ipv4Addr::new(192, 0, 2, 10);
        let endpoint = |interface, source| Endpoint {
            interface,
            alias: format!("NIC {interface}"),
            remote,
            source,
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
