use anyhow::{bail, ensure, Context, Result};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

pub(crate) fn curl(
    exe: &Path,
    url: &str,
    proxy: Option<u16>,
    upload: Option<(&str, &str)>,
    limit: usize,
    redirects: bool,
) -> Result<(u16, Vec<u8>)> {
    ensure!(!url.chars().any(char::is_control), "Некорректный адрес");
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args([
        "--disable",
        "--globoff",
        "--silent",
        "--fail",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "4",
        "--max-time",
        "9",
        "--max-filesize",
        &limit.to_string(),
    ]);
    if redirects {
        cmd.args(["--location", "--max-redirs", "3"]);
    }
    if let Some(port) = proxy {
        cmd.args([
            "--noproxy",
            "",
            "--proxy",
            &format!("socks5h://127.0.0.1:{port}"),
        ]);
    }
    let escape = |v: &str| {
        v.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    };
    let mut config = format!("url = \"{}\"\n", escape(url));
    if let Some((token, body)) = upload {
        config.push_str(&format!("request = \"PUT\"\nheader = \"Content-Type: application/json\"\nheader = \"Authorization: Bearer {}\"\ndata-binary = \"{}\"\n",token,escape(body)));
    }
    cmd.args(["--write-out", "\n%{http_code}"]);
    let mut child = cmd
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Не удалось запустить системный curl")?;
    let result = (|| -> Result<_> {
        child
            .stdin
            .take()
            .context("curl stdin")?
            .write_all(config.as_bytes())?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .context("curl stdout")?
            .take(limit as u64 + 5)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= limit + 4 && bytes.len() >= 4,
            "Некорректный размер ответа"
        );
        let suffix = bytes.split_off(bytes.len() - 4);
        ensure!(suffix[0] == b'\n', "Нет статуса HTTP");
        let status: u16 = std::str::from_utf8(&suffix[1..])?.parse()?;
        ensure!((200..300).contains(&status), "HTTP {status}");
        Ok((status, bytes))
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if !status.success() {
        let detail = match status.code() {
            Some(7) => "не удалось подключиться",
            Some(28) => "истекло время ожидания",
            Some(35) => "ошибка TLS",
            Some(60) => "ошибка сертификата",
            Some(97) => "ошибка SOCKS",
            Some(22) => "ошибка HTTP",
            _ => "ошибка соединения",
        };
        bail!("HTTPS: {detail} (curl {})", status.code().unwrap_or(-1))
    }
    result
}

/// Sample a bounded transfer through the checked proxy. Credentials never enter the command line.
pub(crate) fn speed(exe: &Path, port: u16, upload: bool) -> Option<f64> {
    const BYTES: usize = 262144;
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args([
        "--disable",
        "--silent",
        "--fail",
        "--noproxy",
        "",
        "--proto",
        "=https",
        "--proxy",
        &format!("socks5h://127.0.0.1:{port}"),
        "--max-time",
        "8",
        "--output",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
    ]);
    if upload {
        cmd.args([
            "--data-binary",
            "@-",
            "--write-out",
            "%{http_code} %{size_upload} %{speed_upload}",
            "https://speed.cloudflare.com/__up",
        ]);
    } else {
        cmd.args([
            "--max-filesize",
            "262144",
            "--write-out",
            "%{http_code} %{size_download} %{speed_download}",
            "https://speed.cloudflare.com/__down?bytes=262144",
        ]);
    }
    let mut child = cmd
        .stdin(if upload {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&vec![0x71; BYTES]);
    }
    let out = child.wait_with_output().ok()?;
    let fields: Vec<_> = std::str::from_utf8(&out.stdout)
        .ok()?
        .split_whitespace()
        .collect();
    if !out.status.success()
        || fields.len() != 3
        || fields[0] != "200"
        || fields[1].parse::<usize>().ok()? != BYTES
    {
        return None;
    }
    let mbps = fields[2].parse::<f64>().ok()? * 8. / 1_000_000.;
    (mbps.is_finite() && mbps > 0.).then_some(mbps)
}
