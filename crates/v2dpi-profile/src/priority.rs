//! Generate matching private SOCKS listeners, TCP relays and routing rules for both platforms.
use crate::vless::Node;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
pub struct Route {
    pub first: Node,
    pub reserves: Vec<Node>,
}

impl Route {
    pub fn from_nodes(nodes: Vec<Node>) -> Result<Self> {
        ensure!(!nodes.is_empty(), "Добавьте VLESS-сервер");
        let mut keys = HashSet::new();
        ensure!(
            nodes.iter().all(|n| keys.insert(n.identity())),
            "Сервер в списке повторяется"
        );
        let mut nodes = nodes.into_iter();
        Ok(Self {
            first: nodes.next().unwrap(),
            reserves: nodes.collect(),
        })
    }

    pub fn import(value: &Value) -> Result<Self> {
        if let Some(items) = value.get("priority") {
            let nodes = items
                .as_array()
                .filter(|v| v.len() >= 2)
                .ok_or_else(|| anyhow::anyhow!("Для автопереключения нужны хотя бы два сервера"))?;
            let mut route =
                Self::from_nodes(nodes.iter().map(Node::import).collect::<Result<_>>()?)?;
            route.first.fast_connect_retry = value["fastConnectRetry"] == true;
            return Ok(route);
        }
        Self::from_nodes(vec![Node::import(value)?])
    }
}

pub struct PoolConfig {
    pub port: u16,
    pub socks_ports: Vec<u16>,
    pub xray: Value,
    pub gateway: Value,
}

impl PoolConfig {
    pub fn new(route: &Route, fast: bool) -> Result<Self> {
        let count = 1 + route.reserves.len();
        ensure!(count >= 2, "Для автопереключения нужны хотя бы два сервера");
        // Hold all temporary reservations until the complete pair of configs is built.
        let mut sockets = Vec::new();
        let mut udp_sockets = Vec::new();
        let mut ports = Vec::new();
        let mut conflicts = 0;
        while ports.len() < 1 + count * 2 {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let address = socket.local_addr()?;
            if ports.len() % 2 == 1 {
                match UdpSocket::bind(address) {
                    Ok(udp) => udp_sockets.push(udp),
                    Err(e) => {
                        // On Windows a TCP ephemeral port can be inside a UDP-only
                        // exclusion. Winsock reports WSAEACCES for that specific port.
                        let unavailable = e.kind() == std::io::ErrorKind::AddrInUse
                            || (cfg!(windows) && e.raw_os_error() == Some(10013));
                        conflicts += 1;
                        if unavailable && conflicts < 1024 {
                            continue;
                        }
                        return Err(e).context("Не удалось зарезервировать общий порт TCP и UDP");
                    }
                }
            }
            conflicts = 0;
            ports.push(address.port());
            sockets.push(socket);
        }
        let mut inbounds = Vec::new();
        let mut outbounds = Vec::new();
        let mut rules = Vec::new();
        let mut members = Vec::new();
        for (i, node) in std::iter::once(&route.first)
            .chain(&route.reserves)
            .enumerate()
        {
            let socks = ports[1 + 2 * i];
            let dial = ports[2 + 2 * i];
            let tag = format!("member-{i}");
            let mut out = node.outbound();
            members.push(
                json!({"socks":socks,"dial":dial,"host":node.host,"port":out["settings"]["port"]}),
            );
            out["tag"] = json!(tag);
            out["settings"]["address"] = json!("127.0.0.1");
            out["settings"]["port"] = json!(dial);
            inbounds.push(json!({"tag":tag,"protocol":"socks","listen":"127.0.0.1","port":socks,"settings":{"udp":true,"ip":"127.0.0.1"}}));
            outbounds.push(out);
            rules.push(json!({"type":"field","inboundTag":[tag],"outboundTag":tag}));
        }
        Ok(Self {
            port: ports[0],
            socks_ports: ports[1..].iter().step_by(2).copied().collect(),
            xray: json!({"log":{"loglevel":"warning"},"inbounds":inbounds,"outbounds":outbounds,"routing":{"rules":rules}}),
            gateway: json!({"listen":ports[0],"members":members,"fast":fast}),
        })
    }
}

/// The gateway returns a 1-based position, with 0xff introducing a full-width index.
pub fn active_index(port: u16) -> Option<usize> {
    let timeout = Duration::from_millis(150);
    let mut socket =
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), timeout).ok()?;
    socket.set_read_timeout(Some(timeout)).ok()?;
    socket.set_write_timeout(Some(timeout)).ok()?;
    socket.write_all(&[0xfe]).ok()?;
    let mut result = [0];
    socket.read_exact(&mut result).ok()?;
    let index = if result[0] == 0xff {
        let mut bytes = [0; 4];
        socket.read_exact(&mut bytes).ok()?;
        u32::from_be_bytes(bytes) as usize
    } else {
        usize::from(result[0])
    };
    index.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vless::parse_link;
    use std::{fs, path::PathBuf};

    fn link(port: u16) -> String {
        format!("vless://00000000-0000-4000-8000-000000000001@127.0.0.1:{port}?security=tls&sni=example.com")
    }

    #[test]
    fn priority_requires_distinct_members_and_preserves_tls_identity() -> Result<()> {
        let node = |p| parse_link(&link(p)).unwrap().node.outbound();
        for items in [json!([]), json!([node(1)]), json!([node(1), node(1)])] {
            assert!(Route::import(&json!({"priority":items})).is_err());
        }
        let route = Route::import(
            &json!({"priority":[node(1),node(2),node(3),node(4)],"fastConnectRetry":true}),
        )?;
        let pool = PoolConfig::new(&route, route.first.fast_connect_retry)?;
        assert_eq!(pool.gateway["fast"], true);
        for i in 0..4 {
            assert_eq!(pool.gateway["members"][i]["port"], i + 1);
            let out = &pool.xray["outbounds"][i];
            assert_eq!(
                out["streamSettings"]["tlsSettings"]["serverName"],
                "example.com"
            );
            assert_eq!(out["settings"]["port"], pool.gateway["members"][i]["dial"]);
            assert_eq!(out["tag"], pool.xray["routing"]["rules"][i]["outboundTag"]);
        }
        Ok(())
    }

    // Invoked by the isolated real-engine integration test in dns/priority_test.go.
    #[test]
    #[ignore]
    fn write_priority_fixture() -> Result<()> {
        let dir = PathBuf::from(std::env::var("V2DPI_POOL_FIXTURE")?);
        let ports: Vec<u16> = serde_json::from_slice(&fs::read(dir.join("ports.json"))?)?;
        let nodes = ports
            .into_iter()
            .map(|p| Ok(parse_link(&link(p))?.node))
            .collect::<Result<_>>()?;
        let pool = PoolConfig::new(&Route::from_nodes(nodes)?, true)?;
        fs::write(dir.join("gateway.json"), serde_json::to_vec(&pool.gateway)?)?;
        fs::write(dir.join("client.json"), serde_json::to_vec(&pool.xray)?)?;
        Ok(())
    }
}
