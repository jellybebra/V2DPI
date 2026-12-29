//! The packet engine owns BPF. Only the worker can update its Ethernet destination.
use super::{Network, Selection};
use anyhow::{ensure, Context, Result};
use std::os::unix::net::UnixDatagram;
use std::time::Duration;

pub(super) fn channel() -> Result<(UnixDatagram, UnixDatagram)> {
    let (parent, child) = UnixDatagram::pair()?;
    let timeout = Some(Duration::from_secs(2));
    parent.set_read_timeout(timeout)?;
    parent.set_write_timeout(timeout)?;
    Ok((parent, child))
}

impl Network {
    pub(super) fn same_path(&self, next: &Self) -> bool {
        self.interface == next.interface
            && self.source == next.source
            && self.mtu == next.mtu
            && self.gateway == next.gateway
    }

    pub(super) fn refresh_gateway(
        &mut self,
        next: Self,
        selection: &Selection,
        control: &UnixDatagram,
    ) -> Result<()> {
        ensure!(
            self.same_path(&next),
            "Physical network changed; proxy stopped"
        );
        if self.mac == next.mac {
            return Ok(());
        }
        // An explicitly selected per-network policy still requires reconfiguration.
        ensure!(
            selection.profile(&self.key()) == selection.profile(&next.key()),
            "Network profile changed; proxy stopped"
        );
        let mut mac = [0u8; 6];
        let mut parts = next.mac.split(':');
        for byte in &mut mac {
            *byte = u8::from_str_radix(parts.next().context("Incomplete gateway MAC")?, 16)?;
        }
        ensure!(
            parts.next().is_none() && mac != [0; 6] && mac[0] & 1 == 0,
            "Invalid gateway MAC"
        );
        ensure!(
            control.send(&mac)? == mac.len(),
            "Incomplete gateway update"
        );
        let mut ack = [0; 7];
        let size = control
            .recv(&mut ack)
            .context("No response to gateway update")?;
        ensure!(ack[..size] == mac, "Unexpected gateway acknowledgment");
        self.mac = next.mac;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategies::NetworkProfile;

    fn network() -> Network {
        Network {
            interface: "en0".into(),
            source: "192.0.2.4".parse().unwrap(),
            mtu: 1500,
            gateway: "192.0.2.1".parse().unwrap(),
            mac: "02:00:00:00:00:01".into(),
        }
    }

    #[test]
    fn alternating_macs_use_one_channel_and_require_acknowledgment() {
        let (control, engine) = channel().unwrap();
        engine
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let task = std::thread::spawn(move || {
            for id in [2, 1, 2, 1] {
                let mut frame = [0; 7];
                assert_eq!(engine.recv(&mut frame).unwrap(), 6);
                assert_eq!(frame[..6], [2, 0, 0, 0, 0, id]);
                engine.send(&frame[..6]).unwrap();
            }
            let mut invalid = [0; 7];
            engine.recv(&mut invalid).unwrap();
            engine.send(&invalid).unwrap();
        });
        let mut active = network();
        let policy = Selection::default();
        for id in [1, 2, 2, 1, 2, 1] {
            let mut next = network();
            next.mac = format!("02:00:00:00:00:{id:02x}");
            active
                .refresh_gateway(next.clone(), &policy, &control)
                .unwrap();
            assert_eq!(active, next);
        }
        let mut next = network();
        next.mac = "02:00:00:00:00:03".into();
        assert!(active.refresh_gateway(next, &policy, &control).is_err());
        assert_eq!(active, network());
        task.join().unwrap();
    }

    #[test]
    fn path_and_profile_changes_never_reuse_the_engine() {
        let (control, engine) = channel().unwrap();
        engine.set_nonblocking(true).unwrap();
        let mut active = network();
        let mut policy = Selection::default();
        for next in [
            Network {
                interface: "en1".into(),
                ..network()
            },
            Network {
                source: "192.0.2.9".parse().unwrap(),
                ..network()
            },
            Network {
                gateway: "192.0.2.5".parse().unwrap(),
                ..network()
            },
            Network {
                mtu: 1420,
                ..network()
            },
            Network {
                mac: "ff:ff:ff:ff:ff:ff".into(),
                ..network()
            },
            Network {
                mac: "00:00:00:00:00:00".into(),
                ..network()
            },
        ] {
            assert!(active.refresh_gateway(next, &policy, &control).is_err());
        }
        let next = Network {
            mac: "02:00:00:00:00:02".into(),
            ..network()
        };
        for key in [active.key(), next.key()] {
            policy.network_profiles = vec![NetworkProfile {
                key,
                name: "office".into(),
                strategy: "local".into(),
                ipset: "none".into(),
                rules: vec![],
            }];
            assert!(active
                .refresh_gateway(next.clone(), &policy, &control)
                .is_err());
        }
        assert_eq!(active, network());
        assert_eq!(
            engine.recv(&mut [0; 7]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
