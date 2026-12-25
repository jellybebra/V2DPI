use crate::session::contain_worker;
use anyhow::{ensure, Context, Result};
use v2dpi_profile::vless::parse_link;

use std::{
    ffi::OsString,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::null_mut,
};
use windows_sys::Win32::{
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Networking::WinSock::AF_INET,
    System::{SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW},
};

// Use the very same adapter snapshot for routing and network identity.
// Neither the GUID nor the interface name is persisted in the cache archive.
fn cache_network(row: &MIB_IF_ROW2) -> Option<String> {
    use sha2::{Digest, Sha256};
    let id = row.NetworkGuid;
    if id.data1 == 0 && id.data2 == 0 && id.data3 == 0 && id.data4 == [0; 8] {
        return None;
    }
    let digest = Sha256::new()
        .chain_update(b"v2dpi-network-v1")
        .chain_update(id.data1.to_le_bytes())
        .chain_update(id.data2.to_le_bytes())
        .chain_update(id.data3.to_le_bytes())
        .chain_update(id.data4)
        .finalize();
    Some(format!("{digest:x}")[..24].to_owned())
}

pub(super) fn physical_interface() -> Result<(u32, String, Option<String>)> {
    unsafe {
        let mut table = null_mut();
        let status = GetIpForwardTable2(AF_INET, &mut table);
        ensure!(
            status == 0,
            "Не удалось получить таблицу маршрутов Windows ({status})"
        );
        let routes =
            std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let selected = routes
            .iter()
            .filter(|r| r.DestinationPrefix.PrefixLength == 0 && !r.Loopback)
            .filter_map(|r| {
                let mut link = MIB_IF_ROW2 {
                    InterfaceIndex: r.InterfaceIndex,
                    ..Default::default()
                };
                let mut ip = MIB_IPINTERFACE_ROW {
                    InterfaceIndex: r.InterfaceIndex,
                    Family: AF_INET,
                    ..Default::default()
                };
                if GetIfEntry2(&mut link) != 0
                    || GetIpInterfaceEntry(&mut ip) != 0
                    || link.OperStatus != IfOperStatusUp
                    || link.InterfaceAndOperStatusFlags._bitfield & 1 == 0
                {
                    return None;
                }
                // HardwareInterface bit excludes Wintun and other virtual VPNs.
                let len = link.Alias.iter().position(|v| *v == 0)?;
                Some((
                    r.Metric.saturating_add(ip.Metric),
                    (
                        r.InterfaceIndex,
                        String::from_utf16_lossy(&link.Alias[..len]),
                        cache_network(&link),
                    ),
                ))
            })
            .min_by_key(|(metric, (index, _, _))| (*metric, *index));
        FreeMibTable(table.cast());
        selected
            .map(|(_, name)| name)
            .context("Нет активного физического интерфейса с IPv4-маршрутом")
    }
}

pub fn system_curl() -> Result<PathBuf> {
    let mut buf = [0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    ensure!(
        n > 0 && (n as usize) < buf.len(),
        "Не найдена системная папка"
    );
    Ok(PathBuf::from(OsString::from_wide(&buf[..n as usize])).join("curl.exe"))
}

pub fn finder(app: &Path, data: &Path) -> Result<()> {
    contain_worker()?;
    let network = app.join("network");
    v2dpi_finder::worker(
        &system_curl()?,
        &network.join("cudy-dns.exe"),
        data,
        &|node, remote, action| {
            let endpoint = crate::uplink::Endpoint::resolve(&node.host, &network)?;
            ensure!(
                !remote || v2dpi_finder::public_endpoint(endpoint.remote),
                "Подписка содержит локальный адрес"
            );
            let client = crate::xray::Client::start(node.outbound(), &endpoint, false, &network)?;
            action(client.port)
        },
    )
}

/// Called by a short-lived unprivileged process so its job ends with the UI's
/// request. No TUN or system DNS is configured for a probe.
pub fn probe(uri: &str, fast_retry: bool, app: &Path) -> Result<u32, String> {
    fn run(uri: &str, fast: bool, app: &Path) -> Result<u32> {
        let server = parse_link(uri)?.node.outbound();
        let network = app.join("network");
        contain_worker()?;
        let endpoint = crate::uplink::Endpoint::resolve(
            server["settings"]["address"]
                .as_str()
                .context("Нет адреса VLESS")?,
            &network,
        )?;
        let client = crate::xray::Client::start(server, &endpoint, fast, &network)?;
        measure(client.port, "https://www.gstatic.com/generate_204", None)
    }
    run(uri, fast_retry, app).map_err(|e| format!("{e:#}"))
}

fn measure(port: u16, url: &str, ca: Option<&Path>) -> Result<u32> {
    let mut request = Command::new(system_curl()?);
    request.args([
        "--disable",
        "--silent",
        "--show-error",
        "--proto",
        "=https",
        "--noproxy",
        "",
        "--proxy",
        &format!("socks5h://127.0.0.1:{port}"),
        "--max-time",
        "12",
        "--output",
        "NUL",
        "--write-out",
        "%{http_code} %{time_total}",
    ]);
    if let Some(trust) = ca {
        request.arg("--cacert").arg(trust);
    }
    let response = request
        .arg(url)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()?;
    #[cfg(test)]
    if !response.status.success() {
        eprintln!(
            "curl {}: {}",
            response.status,
            String::from_utf8_lossy(&response.stderr)
        );
    }
    ensure!(
        response.status.success(),
        "Не удалось выполнить HTTPS-запрос через выбранный VLESS-сервер"
    );
    let value = std::str::from_utf8(&response.stdout)?;
    let (code, duration) = value
        .trim()
        .split_once(' ')
        .context("Не получено время ответа")?;
    let seconds: f64 = duration.parse()?;
    ensure!(
        code == "204" && (0.0..=12.0).contains(&seconds),
        "Сервер не прошёл проверку HTTPS"
    );
    Ok((seconds * 1000.0).round().max(1.0) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
        thread,
    };

    #[test]
    fn zero_guid_is_unknown_and_existing_network_hashes_are_preserved() {
        let mut row = MIB_IF_ROW2::default();
        assert_eq!(cache_network(&row), None);
        row.NetworkGuid.data1 = 1;
        assert_eq!(
            cache_network(&row).as_deref(),
            Some("2ecddb3f6871b13f5f67e13f")
        );
        row.InterfaceIndex = 42;
        assert_eq!(
            cache_network(&row).as_deref(),
            Some("2ecddb3f6871b13f5f67e13f")
        );
        row.NetworkGuid.data1 = 0;
        row.NetworkGuid.data4[7] = 1;
        assert!(cache_network(&row).is_some());
    }

    #[test]
    #[ignore = "checks full HTTPS through the packaged Xray over loopback, with a temporary test-only certificate"]
    fn packaged_https_probe() -> Result<()> {
        let network =
            PathBuf::from(std::env::var_os("V2DPI_PACKAGE_DIR").context("V2DPI_PACKAGE_DIR")?)
                .canonicalize()?
                .join("network");
        let free =
            || -> Result<u16> { Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port()) };
        let keypair = Command::new(network.join("sing-box.exe"))
            .args(["generate", "tls-keypair", "localhost"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        let material = String::from_utf8(keypair.stdout)?;
        let pem = |name: &str| -> Result<String> {
            let head = format!("-----BEGIN {name}-----");
            let tail = format!("-----END {name}-----");
            let start = material.find(&head).context("PEM header")?;
            let end = material[start..].find(&tail).context("PEM end")? + start + tail.len();
            Ok(material[start..end].to_owned())
        };
        let cert = pem("CERTIFICATE")?;
        let key = pem("PRIVATE KEY")?;
        let tls = json!({"network":"raw","security":"tls","tlsSettings":{"certificates":[{
            "certificate":cert.lines().collect::<Vec<_>>(),"key":key.lines().collect::<Vec<_>>()}]}});
        let origin = TcpListener::bind(("127.0.0.1", 0))?;
        let origin_port = origin.local_addr()?.port();
        let vless_port = free()?;
        let https_port = free()?;
        let uuid = "00000000-0000-4000-8000-000000000001";
        let server = json!({"log":{"loglevel":"warning"},"inbounds":[
            {"listen":"127.0.0.1","port":vless_port,"protocol":"vless","settings":{"decryption":"none","clients":[{"id":uuid}]},"streamSettings":tls},
            {"listen":"127.0.0.1","port":https_port,"protocol":"dokodemo-door","settings":{"address":"127.0.0.1","port":origin_port,"network":"tcp"},"streamSettings":tls}],
            "outbounds":[{"protocol":"freedom","settings":{"finalRules":[{"action":"allow","ip":["127.0.0.1/32"]}]},"streamSettings":{"sockopt":{"domainStrategy":"UseIPv4"}}}]});
        let _server = crate::session::launch(
            &network,
            &network,
            "xray.exe",
            &["run".into(), "-c".into(), "stdin:".into()],
            Some(&serde_json::to_vec(&server)?),
            " started",
        )?;
        let dir = tempfile::tempdir()?;
        let ca = dir.path().join("test-ca.pem");
        std::fs::write(&ca, &cert)?;
        let mut adapter = MIB_IF_ROW2 {
            InterfaceIndex: 1,
            ..Default::default()
        };
        ensure!(
            unsafe { GetIfEntry2(&mut adapter) } == 0,
            "No loopback interface"
        );
        let alias = String::from_utf16_lossy(
            &adapter.Alias[..adapter.Alias.iter().position(|v| *v == 0).unwrap()],
        );
        let endpoint = crate::uplink::Endpoint {
            interface: 1,
            network: None,
            source: Ipv4Addr::LOCALHOST,
            remote: Ipv4Addr::LOCALHOST,
            alias,
        };
        let response = thread::spawn(move || -> std::io::Result<()> {
            for socket in origin.incoming().take(2) {
                let mut stream = socket?;
                let mut request = [0; 2048];
                let n = stream.read(&mut request)?;
                assert!(request[..n].starts_with(b"GET /generate_204 "));
                stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")?;
            }
            Ok(())
        });
        for retry in [false, true] {
            let mut outbound: Value = parse_link(&format!(
                "vless://{uuid}@127.0.0.1:{vless_port}?security=tls&sni=localhost"
            ))?
            .node
            .outbound();
            outbound["streamSettings"]["tlsSettings"]["certificates"] =
                json!([{"usage":"verify","certificate":cert.lines().collect::<Vec<_>>()}]);
            let client = crate::xray::Client::start(outbound, &endpoint, retry, &network)?;
            let ms = measure(
                client.port,
                &format!("https://localhost:{https_port}/generate_204"),
                Some(&ca),
            )?;
            assert!((1..=12000).contains(&ms));
        }
        response.join().unwrap()?;
        Ok(())
    }
}
