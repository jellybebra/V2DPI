use super::*;
use serde_json::{json, Value};
use v2dpi_profile::policy as portable;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CustomPolicy {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub youtube_startup_retry: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram_ws_fallback: Option<String>,
    pub routing: Value,
    pub dns: Value,
    pub dpi_arguments: Vec<String>,
    pub lists: BTreeMap<String, String>,
}

impl CustomPolicy {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(
                self.telegram_ws_fallback.as_deref(),
                None | Some("direct" | "vless" | "warp" | "dpi")
            ),
            "Неизвестный запасной маршрут Telegram"
        );
        ensure!(
            self.routing.is_object() && self.routing["rules"].is_array(),
            "routing.rules must be an array"
        );
        ensure!(
            self.dns.is_object() && self.dns["servers"].is_array() && self.dns["rules"].is_array(),
            "dns requires servers and rules"
        );
        ensure!(
            self.dpi_arguments.len() <= portable::MAX_DPI_ARGUMENTS
                && self.lists.len() <= portable::MAX_LISTS,
            "Configuration too large"
        );
        // No caller-selected files, executables, rule-set downloads or privileged engine controls.
        enum Scope {
            Dns,
            DnsServer,
            Other,
        }
        fn json_fields(value: &Value, scope: Scope) -> Result<()> {
            match value {
                Value::Object(map) => {
                    for (k, v) in map {
                        if matches!(scope, Scope::Dns) && k == "servers" {
                            for server in v.as_array().context("dns.servers must be an array")? {
                                json_fields(server, Scope::DnsServer)?;
                            }
                            continue;
                        }
                        if matches!(scope, Scope::DnsServer) && k == "path" {
                            ensure!(
                                v2dpi_profile::validation::valid_doh_path(value),
                                "Недопустимый путь DoH"
                            );
                            continue;
                        }
                        ensure!(
                            !(k.ends_with("_path") && k != "process_path")
                                && ![
                                    "path",
                                    "rule_set",
                                    "rule_set_ip_cidr_match_source",
                                    "certificate_path",
                                    "key_path",
                                    "client_key_path",
                                    "client_certificate_path",
                                    "cache_file",
                                    "geosite",
                                    "geoip"
                                ]
                                .contains(&k.as_str()),
                            "Unsupported file-backed option: {k}"
                        );
                        json_fields(v, Scope::Other)?;
                    }
                }
                Value::Array(a) => {
                    for v in a {
                        json_fields(v, Scope::Other)?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
        json_fields(&self.routing, Scope::Other)?;
        json_fields(&self.dns, Scope::Dns)?;
        for name in self.lists.keys() {
            ensure!(
                name.ends_with(".txt")
                    && name.len() <= 80
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    && !name.contains(".."),
                "Invalid list filename"
            );
        }
        for arg in &self.dpi_arguments {
            let option = arg.split('=').next().unwrap();
            ensure!(
                option == "--new"
                    || option.starts_with("--filter-")
                    || option.starts_with("--dpi-desync")
                    || option.starts_with("--orig-")
                    || option.starts_with("--dup")
                    || [
                        "--skip",
                        "--comment",
                        "--ctrack-timeouts",
                        "--ctrack-disable",
                        "--ipcache-lifetime",
                        "--ipcache-hostname",
                        "--wsize",
                        "--wssize",
                        "--wssize-ramp",
                        "--wssize-cutoff",
                        "--wssize-forced-cutoff",
                        "--synack-split",
                        "--hostcase",
                        "--hostspell",
                        "--hostnospace",
                        "--domcase",
                        "--methodeol",
                        "--ip-id",
                        "--ipset-ip",
                        "--ipset-exclude-ip"
                    ]
                    .contains(&option)
                    || [
                        "--hostlist",
                        "--hostlist-domains",
                        "--hostlist-exclude",
                        "--hostlist-exclude-domains",
                        "--ipset",
                        "--ipset-exclude"
                    ]
                    .contains(&option),
                "Unsupported DPI option: {option}"
            );
            ensure!(
                !arg.contains('\0') && !arg.contains('\n'),
                "Invalid DPI argument"
            );
            if let Some((_, value)) = arg.split_once('=') {
                let file_option = portable::LIST_OPTIONS.contains(&option);
                let payload_option = portable::PAYLOAD_OPTIONS.contains(&option);
                if file_option || payload_option {
                    if let Some((prefix, name)) = value.split_once("[списки]/") {
                        ensure!(
                            prefix.is_empty()
                                || prefix == "@"
                                || (prefix.starts_with('+')
                                    && prefix.ends_with('@')
                                    && prefix[1..prefix.len() - 1]
                                        .bytes()
                                        .all(|b| b.is_ascii_digit())),
                            "Invalid file offset"
                        );
                        ensure!(
                            !name.contains('/') && !name.contains('\\') && !name.contains(".."),
                            "Unsafe path"
                        );
                        ensure!(
                            FILES.contains(&name) || self.lists.contains_key(name),
                            "Unknown DPI file: {name}"
                        );
                    } else {
                        ensure!(
                            payload_option
                                && (value.starts_with("0x")
                                    || (option == "--dpi-desync-fake-tls"
                                        && value.starts_with('!'))),
                            "Use [списки]/filename or inline payload bytes"
                        );
                    }
                } else {
                    ensure!(
                        !value.contains('@') && !value.contains("[списки]"),
                        "File references are only allowed in file options"
                    );
                }
            }
        }
        ensure!(
            serde_json::to_vec(self)?.len() <= portable::MAX_PROFILE_BYTES,
            "Configuration exceeds 1 MB"
        );
        Ok(())
    }
    pub fn args(&self, directory: &Path, drop_root: bool) -> Result<Vec<String>> {
        self.validate()?;
        let mut args = Vec::new();
        if drop_root {
            args.push(format!("--uid={ENGINE_UID}:{GROUP}"));
        }
        args.extend(
            v2dpi_profile::transport::dpi_arguments(
                &self.routing,
                &self.dns,
                self.telegram_ws_fallback.as_deref(),
                &self.dpi_arguments,
            )
            .into_iter()
            .map(|v| v.replace("[списки]", &directory.to_string_lossy())),
        );
        Ok(args)
    }
    pub fn prepare(&self, source: &Path, target: &Path) -> Result<()> {
        self.validate()?;
        fs::create_dir(target)?;
        fs::set_permissions(target, fs::Permissions::from_mode(0o755))?;
        for name in FILES {
            fs::copy(source.join(name), target.join(name))?;
        }
        for (name, contents) in &self.lists {
            atomic_write(&target.join(name), contents.as_bytes(), 0o644)?;
        }
        let mut hashes = BTreeMap::new();
        for name in FILES {
            hashes.insert(
                name,
                format!("{:x}", Sha256::digest(fs::read(target.join(name))?)),
            );
        }
        atomic_write(
            &target.join("manifest.json"),
            &serde_json::to_vec(&json!({"commit":COMMIT,"sha256":hashes}))?,
            0o644,
        )?;
        Ok(())
    }
    pub fn check_engines(&self, source: &Path, sing: &Path) -> Result<()> {
        let parent = if unsafe { libc::geteuid() } == 0 {
            PathBuf::from("/var/run")
        } else {
            std::env::temp_dir()
        };
        let stage = tempfile::Builder::new()
            .prefix("v2dpi-check-")
            .tempdir_in(parent)?;
        fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o755))?;
        let directory = stage.path().join("engine");
        self.prepare(source, &directory)?;
        let mut args = self.args(&directory, false)?;
        args.push("--dry-run".into());
        checked(
            directory.join("utunws").to_str().unwrap(),
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            None,
        )?;
        network::check_custom(self, sing, stage.path())
    }
    pub fn apply(&self, config: &mut Value) {
        let port = config["dns"]["servers"]
            .as_array()
            .and_then(|servers| servers.iter().find(|s| s["tag"] == "direct-doh"))
            .and_then(|s| s["server_port"].as_u64())
            .and_then(|p| u16::try_from(p).ok());
        config["route"] = self.routing.clone();
        config["dns"] = self.dns.clone();
        if let (Some(port), Some(servers)) = (port, config["dns"]["servers"].as_array_mut()) {
            v2dpi_profile::dns::set_local_dns_port(servers, port);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> CustomPolicy {
        let snapshot = network::inspect_policy(&[]);
        CustomPolicy {
            youtube_startup_retry: false,
            telegram_ws_fallback: None,
            routing: snapshot["route"].clone(),
            dns: snapshot["dns"].clone(),
            dpi_arguments: vec![
                "--filter-tcp=443".into(),
                "--dpi-desync=multidisorder".into(),
            ],
            lists: BTreeMap::new(),
        }
    }
    #[test]
    fn only_managed_dns_servers_need_the_local_selector() {
        let mut custom = policy();
        custom.dns["servers"][0]["domain_resolver"] = json!("meta-vless");
        assert!(v2dpi_profile::dns::uses_local_dns(&custom.dns));
        let mut runtime = network::inspect_policy(&[]);
        runtime["dns"]["servers"][0]["server_port"] = json!(49958);
        custom.apply(&mut runtime);
        assert_eq!(runtime["dns"]["servers"][0]["server_port"], 49958);

        custom.dns["servers"][0]["server_port"] = json!(5353);
        assert!(!v2dpi_profile::dns::uses_local_dns(&custom.dns));
        custom.dns = json!({
            "servers":[{"type":"https","tag":"remote","server":"1.1.1.1","detour":"vless"}],
            "rules":[], "final":"remote"
        });
        assert!(!v2dpi_profile::dns::uses_local_dns(&custom.dns));
        custom.apply(&mut runtime);
        assert_eq!(runtime["dns"], custom.dns);
    }

    #[test]
    fn only_https_dns_servers_can_set_a_request_path() {
        let mut custom = policy();
        let server =
            json!({"type":"https","tag":"remote","server":"192.0.2.1","path":"/custom/dns-query"});
        custom.dns = json!({"servers":[server], "rules":[], "final":"remote"});
        custom.validate().unwrap();

        for path in [
            json!(""),
            json!("//example.com"),
            json!("dns-query"),
            json!(42),
        ] {
            let mut invalid = custom.clone();
            invalid.dns["servers"][0]["path"] = path;
            assert!(invalid.validate().is_err());
        }
        let mut udp = custom.clone();
        udp.dns["servers"][0]["type"] = json!("udp");
        assert!(udp.validate().is_err());
        let mut nested = custom.clone();
        nested.dns["servers"][0]["tls"] = server.clone();
        assert!(nested.validate().is_err());
        let mut rule = custom.clone();
        rule.dns["rules"] = json!([server]);
        assert!(rule.validate().is_err());
        custom.routing["rules"] = json!([server]);
        assert!(custom.validate().is_err());
    }

    #[test]
    fn preserves_user_rules_dns_ports_and_inline_cidrs() {
        let mut custom = policy();
        custom.routing =
            json!({"rules":[{"domain_suffix":"example.com","outbound":"vless"}],"final":"dpi"});
        custom.dns["servers"][0]["server_port"] = json!(5353);
        custom.dpi_arguments.push("--ipset-ip=192.0.2.0/24".into());
        custom.validate().unwrap();
        let mut result = network::inspect_policy(&[]);
        custom.apply(&mut result);
        assert_eq!(result["route"], custom.routing);
        assert_eq!(result["dns"], custom.dns);
    }
    #[test]
    fn rejects_files_outside_configuration_and_privileged_controls() {
        for arg in [
            "--uid=0",
            "--debug=@/etc/passwd",
            "--dpi-desync-fake-unknown=passwd",
            "--dpi-desync-split-seqovl-pattern=@/etc/passwd",
            "--hostlist=[списки]/../passwd",
            "--hostlist=[списки]/absent.txt",
        ] {
            let mut custom = policy();
            custom.dpi_arguments.push(arg.into());
            assert!(custom.validate().is_err(), "{arg}");
        }
        let mut custom = policy();
        custom.dns["servers"][0]["tls"] = json!({"certificate_path":"/etc/passwd"});
        assert!(custom.validate().is_err());
        let mut custom = policy();
        custom.lists.insert("../secret.txt".into(), "".into());
        assert!(custom.validate().is_err());
    }
    #[test]
    fn editable_lists_reach_policy_and_real_engines() {
        let source = Path::new(INSTALL).join("engine");
        if !source.exists() {
            return;
        }
        let mut custom = policy();
        custom
            .lists
            .insert("my-domains.txt".into(), "example.com\n".into());
        custom
            .dpi_arguments
            .insert(1, "--hostlist=[списки]/my-domains.txt".into());
        custom
            .check_engines(&source, &Path::new(INSTALL).join("network/sing-box"))
            .unwrap();
        let selection = Selection {
            custom: Some(custom.clone()),
            ..Default::default()
        };
        let report = policy::inspect(&selection, None, &source).unwrap();
        assert!(report
            .entries
            .iter()
            .any(|e| e.title == "my-domains.txt" && e.details == "example.com\n"));
        custom.routing["rules"][0]["outbound"] = json!("missing-outbound");
        assert!(custom
            .check_engines(&source, &Path::new(INSTALL).join("network/sing-box"))
            .is_err());
    }
}
