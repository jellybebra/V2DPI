//! Talk to the tray that owns the connection. No privileged-helper commands or settings files.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::PathBuf,
    time::Duration,
};

const LIMIT: u64 = 1_200_000;
const USAGE: &str =
    "live status | caches | export | try ФАЙЛ [--seconds 5..300] | rollback ID | apply";

fn request(args: &[OsString]) -> Result<Value> {
    let cmd = args.first().and_then(|s| s.to_str()).context(USAGE)?;
    match (cmd, args.len()) {
        ("status" | "caches" | "export" | "apply", 1) => Ok(json!({"command":cmd})),
        ("rollback", 2) => Ok(json!({"command":cmd,"id":args[1].to_str().context(USAGE)?})),
        ("try", 2 | 4) => {
            let seconds = if args.len() == 4 {
                ensure!(args[2] == "--seconds", USAGE);
                args[3]
                    .to_str()
                    .and_then(|s| s.parse::<u16>().ok())
                    .context(USAGE)?
            } else {
                60
            };
            ensure!((5..=300).contains(&seconds), USAGE);
            let input: Box<dyn Read> = if args[1] == "-" {
                Box::new(io::stdin().lock())
            } else {
                Box::new(File::open(&args[1])?)
            };
            let mut data = Vec::new();
            input.take(LIMIT + 1).read_to_end(&mut data)?;
            ensure!(data.len() as u64 <= LIMIT, "Слишком большой профиль");
            let draft: Value = serde_json::from_slice(&data)?;
            ensure!(
                draft["base"].is_string() && draft["document"].is_object(),
                "Нужен результат live export"
            );
            Ok(json!({"command":"try","seconds":seconds,"draft":draft}))
        }
        _ => bail!(USAGE),
    }
}

pub(super) fn run(args: &[OsString]) -> Result<(Value, bool)> {
    let bytes = serde_json::to_vec(&request(args)?)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Слишком большой профиль");
    let path = PathBuf::from(env::var_os("HOME").context("Нет домашней папки")?)
        .join("Library/Application Support/com.jellybebra.zapret-cudy/live.sock");
    let mut conn = UnixStream::connect(path).context("Запустите V2DPI с поддержкой live")?;
    let (mut uid, mut gid) = (libc::uid_t::MAX, libc::gid_t::MAX);
    // SAFETY: this is a connected local socket and both pointers are writable.
    let trusted = unsafe {
        libc::getpeereid(conn.as_raw_fd(), &mut uid, &mut gid) == 0 && uid == libc::geteuid()
    };
    ensure!(trusted, "Неверный владелец сеанса V2DPI");
    conn.set_write_timeout(Some(Duration::from_secs(5)))?;
    conn.set_read_timeout(Some(Duration::from_secs(60)))?;
    conn.write_all(&bytes)?;
    conn.shutdown(Shutdown::Write)?;
    let mut reply = Vec::new();
    conn.take(LIMIT + 1).read_to_end(&mut reply)?;
    ensure!(reply.len() as u64 <= LIMIT, "Слишком большой ответ V2DPI");
    let value: Value = serde_json::from_slice(&reply).context("Нет ответа V2DPI")?;
    let ok = value.is_object() && value.get("error").is_none();
    Ok((value, ok))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Value> {
        request(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }
    #[test]
    fn rejects_unknown_commands_and_unbounded_trials() {
        assert_eq!(parse(&["status"]).unwrap(), json!({"command":"status"}));
        for args in [
            &["apply", "file"][..],
            &["rollback"],
            &["commit", "id"],
            &["try", "-", "--seconds", "0"],
            &["try", "-", "--seconds", "301"],
            &["try", "-", "--force", "60"],
        ] {
            assert!(parse(args).is_err());
        }
    }
    #[test]
    fn exports_cannot_override_the_command_or_timeout() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        write!(
            file,
            "{}",
            json!({"command":"apply","seconds":301,"base":"revision","document":{}})
        )
        .unwrap();
        let body = parse(&["try", file.path().to_str().unwrap()]).unwrap();
        assert_eq!(body["command"], "try");
        assert_eq!(body["seconds"], 60);
        assert!(body["draft"]["document"].is_object());
    }
}
