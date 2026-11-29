use crate::{server_identity, server_label};
use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use std::collections::HashSet;
use url::Url;

pub fn subscription_url(input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.len() > 16384 || input.chars().any(char::is_control) {
        return Err("Некорректный адрес подписки".into());
    }
    let mut url = Url::parse(input).map_err(|_| "Некорректный адрес подписки")?;
    if !matches!(url.scheme(), "https" | "http") || url.host().is_none() {
        return Err("Укажите HTTP- или HTTPS-ссылку на подписку".into());
    }
    url.set_fragment(None);
    Ok(url.into())
}

pub fn parse_subscription(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "Подписка не содержит текста UTF-8")?
        .trim_start_matches('\u{feff}')
        .trim();
    let decoded;
    let contents = if text.contains("://") {
        text
    } else {
        let compact: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
        decoded = [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
            .iter()
            .find_map(|b| b.decode(&compact).ok())
            .and_then(|v| String::from_utf8(v).ok())
            .ok_or("Ожидался список ссылок или подписка в Base64")?;
        &decoded
    };
    let mut seen = HashSet::new();
    let mut servers = Vec::new();
    for uri in contents
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
    {
        if !uri.starts_with("vless://") {
            continue;
        }
        if let (Ok(identity), Ok(label)) = (server_identity(uri), server_label(uri)) {
            if seen.insert(identity) {
                servers.push((label, uri.to_owned()));
                if servers.len() > 1024 {
                    return Err("В подписке больше 1024 серверов".into());
                }
            }
        }
    }
    if servers.is_empty() {
        return Err("В подписке нет поддерживаемых серверов VLESS TCP с TLS или REALITY".into());
    }
    Ok(servers)
}

#[cfg(windows)]
pub fn download_subscription(url: &str) -> Result<Vec<(String, String)>, String> {
    use std::{
        io::{Read, Write},
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let url = subscription_url(url)?;
    let mut child = Command::new(crate::probe::system_curl().map_err(|e| e.to_string())?)
        .args([
            "--disable",
            "--globoff",
            "--silent",
            "--fail",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=http,https",
            "--proto-redir",
            if url.starts_with("https:") {
                "=https"
            } else {
                "=http,https"
            },
            "--connect-timeout",
            "8",
            "--max-time",
            "25",
            "--max-filesize",
            "4194304",
            "--user-agent",
            "V2DPI/1.0",
            "--config",
            "-",
        ])
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Не удалось запустить загрузку подписки")?;
    // Subscription URLs frequently carry credentials. Keep them off the command line.
    let sent = writeln!(
        child.stdin.take().unwrap(),
        "url = \"{}\"",
        url.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(4194305)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > 4194304 || sent.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Не удалось прочитать подписку (до 4 МиБ)".into());
    }
    if !child.wait().is_ok_and(|s| s.success()) {
        return Err("Не удалось загрузить подписку. Проверьте ссылку и подключение.".into());
    }
    parse_subscription(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_plain_and_base64_feeds_with_duplicate_and_unsupported_nodes() {
        let uri = "vless://test@server.example:443?security=tls#Berlin";
        let plain = format!("{uri}\r\nss://ignored\n{uri}");
        for text in [
            plain.clone(),
            STANDARD.encode(&plain),
            URL_SAFE_NO_PAD.encode(&plain),
        ] {
            assert_eq!(
                parse_subscription(text.as_bytes()).unwrap(),
                vec![("Berlin".into(), uri.into())]
            );
        }
        assert!(parse_subscription(b"<html>expired</html>").is_err());
        assert!(subscription_url("file:///c:/test").is_err());
    }
}

#[cfg(all(windows, test))]
#[test]
fn downloads_base64_subscription_from_http() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut req = [0u8; 4096];
        let received = socket.read(&mut req).unwrap();
        assert!(req[..received].starts_with(b"GET /feed?token=fixture "));
        let body = STANDARD.encode("vless://test@demo.example:443?security=tls#Amsterdam");
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let nodes = download_subscription(&format!("http://{addr}/feed?token=fixture")).unwrap();
    server.join().unwrap();
    assert_eq!(nodes[0].0, "Amsterdam");
}
