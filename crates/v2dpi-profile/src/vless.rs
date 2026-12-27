use anyhow::{bail, ensure, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{borrow::Cow, collections::HashMap};
use url::Url;

// URLComponents on macOS treats '+' as a literal in a VLESS link. Form decoding
// would change an ECH blob or a REALITY key before it reached Xray.
fn decoded(value: &str) -> Result<Cow<'_, str>> {
    let value = percent_decode_str(value)
        .decode_utf8()
        .context("Некорректная кодировка ссылки")?;
    ensure!(
        !value.chars().any(char::is_control),
        "Недопустимый символ в ссылке"
    );
    Ok(value)
}

#[derive(Default, Deserialize, Serialize)]
enum Transport {
    #[default]
    Raw,
    Grpc {
        service: String,
        authority: String,
        multi: bool,
    },
    Xhttp {
        path: String,
        host: String,
        mode: String,
    },
}

impl Transport {
    fn parse(
        network: &str,
        service: &str,
        authority: &str,
        path: &str,
        host: &str,
        mode: &str,
    ) -> Result<Self> {
        ensure!(
            [service, authority, path, host, mode]
                .iter()
                .all(|v| v.len() <= 2048 && !v.chars().any(char::is_control)),
            "Некорректные параметры транспорта"
        );
        ensure!(
            [host, authority].iter().all(|v| v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))),
            "Некорректное имя транспорта"
        );
        Ok(match network {
            "" | "tcp" | "raw" => {
                ensure!(
                    [service, authority, path, host, mode]
                        .iter()
                        .all(|s| s.is_empty()),
                    "Параметры транспорта не подходят для TCP"
                );
                Self::Raw
            }
            "grpc" => {
                ensure!(
                    matches!(mode, "" | "gun" | "multi") && host.is_empty() && path.is_empty(),
                    "Некорректные параметры gRPC"
                );
                Self::Grpc {
                    service: service.into(),
                    authority: authority.into(),
                    multi: mode == "multi",
                }
            }
            "xhttp" | "splithttp" => {
                ensure!(
                    matches!(mode, "" | "auto" | "stream-up" | "stream-one" | "packet-up")
                        && service.is_empty()
                        && authority.is_empty(),
                    "Некорректные параметры XHTTP"
                );
                Self::Xhttp {
                    path: if path.is_empty() { "/" } else { path }.into(),
                    host: host.into(),
                    mode: if mode.is_empty() { "auto" } else { mode }.into(),
                }
            }
            _ => bail!("Поддерживаются TCP, gRPC и XHTTP"),
        })
    }
    fn apply(&self, stream: &mut Value) {
        match self {
            Self::Raw => {}
            Self::Grpc {
                service,
                authority,
                multi,
            } => {
                stream["network"] = json!("grpc");
                stream["grpcSettings"] =
                    json!({"serviceName":service,"authority":authority,"multiMode":multi});
            }
            Self::Xhttp { path, host, mode } => {
                stream["network"] = json!("xhttp");
                stream["xhttpSettings"] = json!({"path":path,"host":host,"mode":mode});
            }
        }
    }
}

pub struct ParsedServer {
    pub name: String,
    pub node: Node,
}

/// Parse only connection data. Each platform supplies its runtime socket options.
pub fn parse_link(link: &str) -> Result<ParsedServer> {
    let link = link.trim();
    ensure!(
        link.len() <= 16384 && !link.chars().any(char::is_control),
        "Некорректная ссылка VLESS"
    );
    let url = Url::parse(link).context("Некорректная ссылка VLESS")?;
    ensure!(
        url.scheme() == "vless" && url.password().is_none() && matches!(url.path(), "" | "/"),
        "Нужна ссылка vless:// с ID, адресом сервера и портом"
    );
    let user = decoded(url.username())?;
    ensure!(!user.is_empty() && user.len() <= 128, "Неверный ID узла");
    let host = url.host_str().context("В ссылке нет адреса сервера")?;
    ensure!(
        host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')),
        "Укажите имя сервера или его IPv4-адрес"
    );
    let port = url
        .port()
        .filter(|p| *p != 0)
        .context("Укажите порт от 1 до 65535")?;
    let mut opts = HashMap::new();
    for item in url
        .query()
        .unwrap_or("")
        .split('&')
        .filter(|v| !v.is_empty())
    {
        let (k, v) = item.split_once('=').unwrap_or((item, ""));
        let key = decoded(k)?;
        ensure!(
            matches!(
                &*key,
                "security"
                    | "type"
                    | "sni"
                    | "fp"
                    | "alpn"
                    | "pbk"
                    | "sid"
                    | "spx"
                    | "pqv"
                    | "flow"
                    | "encryption"
                    | "ech"
                    | "serviceName"
                    | "authority"
                    | "path"
                    | "host"
                    | "mode"
                    | "headerType"
                    | "allowInsecure"
                    | "support-x25519mlkem768"
            ),
            "В ссылке есть неизвестный параметр"
        );
        ensure!(
            opts.insert(key, decoded(v)?).is_none(),
            "В ссылке повторяется параметр"
        );
    }
    let get = |k: &str| opts.get(k).map(|v| &**v).unwrap_or("");
    let security = get("security");
    ensure!(
        matches!(security, "tls" | "reality")
            && matches!(get("headerType"), "" | "none")
            && matches!(get("allowInsecure"), "" | "0" | "false"),
        "Поддерживается VLESS поверх TCP с TLS или REALITY и проверкой сертификата"
    );
    let transport = Transport::parse(
        get("type"),
        get("serviceName"),
        get("authority"),
        get("path"),
        get("host"),
        get("mode"),
    )?;
    let public_key = normalize_key(get("pbk"));
    if security == "reality" {
        ensure!(
            URL_SAFE_NO_PAD
                .decode(&public_key)
                .is_ok_and(|b| b.len() == 32),
            "Некорректный публичный ключ REALITY"
        );
        let sid = get("sid");
        ensure!(
            sid.len() <= 16
                && sid.len().is_multiple_of(2)
                && sid.bytes().all(|b| b.is_ascii_hexdigit()),
            "Некорректный short ID REALITY"
        );
        ensure!(
            get("alpn").is_empty() && !opts.contains_key("ech"),
            "Эти параметры TLS не поддерживаются для REALITY"
        );
        ensure!(
            !opts.contains_key("support-x25519mlkem768")
                || matches!(get("support-x25519mlkem768"), "true" | "false"),
            "Некорректный параметр support-x25519mlkem768"
        );
    } else {
        ensure!(
            !opts.contains_key("support-x25519mlkem768")
                && ["pbk", "sid", "spx", "pqv"]
                    .iter()
                    .all(|k| get(k).is_empty()),
            "Параметры REALITY требуют security=reality"
        );
        if !get("ech").is_empty() {
            let ech = get("ech");
            ensure!(
                ech.len() <= 4096 && STANDARD.decode(ech).is_ok(),
                "Нужна встроенная конфигурация ECH в base64"
            );
        }
    }
    let label = decoded(url.fragment().unwrap_or(""))?;
    let name = if label.trim().is_empty() {
        host
    } else {
        label.trim()
    }
    .to_owned();
    Ok(ParsedServer {
        name,
        node: Node {
            transport,
            host: host.to_owned(),
            port,
            id: user.into_owned(),
            encryption: opts
                .get("encryption")
                .map_or("none", |s| s.as_ref())
                .to_owned(),
            flow: normalized_flow(get("flow"))?.to_owned(),
            security: security.to_owned(),
            server_name: if get("sni").is_empty() {
                host
            } else {
                get("sni")
            }
            .to_owned(),
            fingerprint: get("fp").to_owned(),
            public_key,
            short_id: get("sid").to_owned(),
            spider: get("spx").to_owned(),
            mldsa: get("pqv").to_owned(),
            alpn: get("alpn")
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            ech_config: get("ech").to_owned(),
            fast_connect_retry: false,
        },
    })
}

fn normalized_flow(flow: &str) -> Result<&'static str> {
    match flow {
        "" => Ok(""),
        "xtls-rprx-vision" | "xtls-rprx-vision-udp443" => Ok("xtls-rprx-vision-udp443"),
        _ => bail!("Неизвестный VLESS flow"),
    }
}

fn normalize_key(key: &str) -> String {
    key.trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

#[derive(Deserialize, Serialize)]
pub struct Node {
    #[serde(default)]
    transport: Transport,
    pub host: String,
    port: u16,
    id: String,
    encryption: String,
    security: String,
    server_name: String,
    fingerprint: String,
    public_key: String,
    short_id: String,
    spider: String,
    alpn: Vec<String>,
    mldsa: String,
    ech_config: String,
    flow: String,
    #[serde(default)]
    pub fast_connect_retry: bool,
}

impl Node {
    // Keep only connection data. Feeding the result through parse_link also
    // applies the public URI validation rules to provider-supplied profiles.
    pub(crate) fn subscription_link(&self, name: &str) -> String {
        const COMPONENT: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'.')
            .remove(b'_')
            .remove(b'~');
        let encode = |s: &str| utf8_percent_encode(s, COMPONENT).to_string();
        let mut uri = format!(
            "vless://{}@{}?security={}",
            encode(&self.id),
            self.endpoint_label(),
            self.security
        );
        let mut put = |key: &str, value: &str| {
            if !value.is_empty() {
                uri.push('&');
                uri.push_str(key);
                uri.push('=');
                uri.push_str(&encode(value));
            }
        };
        put("encryption", &self.encryption);
        put("flow", &self.flow);
        put("sni", &self.server_name);
        put("fp", &self.fingerprint);
        put("pbk", &self.public_key);
        put("sid", &self.short_id);
        put("spx", &self.spider);
        put("pqv", &self.mldsa);
        put("alpn", &self.alpn.join(","));
        put("ech", &self.ech_config);
        match &self.transport {
            Transport::Raw => put("type", "tcp"),
            Transport::Grpc {
                service,
                authority,
                multi,
            } => {
                put("type", "grpc");
                put("serviceName", service);
                put("authority", authority);
                put("mode", if *multi { "multi" } else { "gun" });
            }
            Transport::Xhttp { path, host, mode } => {
                put("type", "xhttp");
                put("path", path);
                put("host", host);
                put("mode", mode);
            }
        }
        uri.push('#');
        uri.push_str(&encode(name));
        uri
    }

    pub fn endpoint_label(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn is_reality(&self) -> bool {
        self.security == "reality"
    }
    fn text(v: &Value, k: &str) -> String {
        v[k].as_str().unwrap_or_default().to_owned()
    }
    pub fn import(o: &Value) -> Result<Self> {
        ensure!(o["protocol"] == "vless", "Нужен исходящий профиль VLESS");
        let stream = &o["streamSettings"];
        let network = stream["network"].as_str().context("Не указан транспорт")?;
        let grpc = &stream["grpcSettings"];
        let xhttp = &stream["xhttpSettings"];
        ensure!(
            xhttp.get("extra").is_none(),
            "Дополнительные параметры XHTTP не поддерживаются"
        );
        let mode = if grpc["multiMode"] == true {
            "multi"
        } else {
            xhttp["mode"].as_str().unwrap_or("")
        };
        let transport = Transport::parse(
            network,
            grpc["serviceName"].as_str().unwrap_or(""),
            grpc["authority"].as_str().unwrap_or(""),
            xhttp["path"].as_str().unwrap_or(""),
            xhttp["host"].as_str().unwrap_or(""),
            mode,
        )?;
        let security = Self::text(stream, "security");
        ensure!(
            matches!(security.as_str(), "tls" | "reality"),
            "Нужен VLESS с TLS или REALITY"
        );
        let tls = &stream[if security == "tls" {
            "tlsSettings"
        } else {
            "realitySettings"
        }];
        ensure!(
            tls["allowInsecure"] != true
                && tls.get("certificates").is_none()
                && tls.get("pinnedPeerCertSha256").is_none(),
            "Неподдерживаемые параметры проверки TLS"
        );
        let settings = &o["settings"];
        let (server, user) = if let Some(servers) = settings["vnext"].as_array() {
            ensure!(servers.len() == 1, "Нужен один узел VLESS");
            (&servers[0], &servers[0]["users"][0])
        } else {
            (settings, settings)
        };
        let host = Self::text(server, "address");
        ensure!(
            !host.is_empty()
                && host.len() <= 253
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
            "Некорректный IPv4 адрес или имя VLESS"
        );
        let id = Self::text(user, "id");
        ensure!(!id.is_empty() && id.len() <= 128, "Неверный ID узла");
        let flow = normalized_flow(user["flow"].as_str().unwrap_or_default())?.to_owned();
        let server_name = tls["serverName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&host)
            .to_owned();
        let alpn = serde_json::from_value(tls.get("alpn").cloned().unwrap_or(json!([])))?;
        let port = u16::try_from(server["port"].as_u64().context("Неверный порт узла")?)?;
        ensure!(port != 0, "Неверный порт узла");
        let public_key = tls["publicKey"]
            .as_str()
            .or(tls["password"].as_str())
            .unwrap_or_default()
            .to_owned();
        ensure!(
            security != "reality" || !public_key.is_empty(),
            "Нет публичного ключа REALITY"
        );
        let ech_config = Self::text(tls, "echConfigList");
        ensure!(
            ech_config.len() <= 4096
                && ech_config
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)),
            "Поддерживаются только встроенные конфигурации ECH"
        );
        Ok(Self {
            transport,
            host,
            port,
            id,
            encryption: user["encryption"].as_str().unwrap_or("none").to_owned(),
            security,
            server_name,
            fingerprint: Self::text(tls, "fingerprint"),
            public_key,
            short_id: Self::text(tls, "shortId"),
            spider: Self::text(tls, "spiderX"),
            alpn,
            mldsa: Self::text(tls, "mldsa65Verify"),
            ech_config,
            flow,
            fast_connect_retry: o["fastConnectRetry"].as_bool().unwrap_or(false),
        })
    }
    pub fn outbound(&self) -> Value {
        let mut stream = json!({"network":"raw", "security":self.security});
        self.transport.apply(&mut stream);
        if self.security == "reality" {
            stream["realitySettings"] = json!({"serverName":self.server_name,"fingerprint":self.fingerprint,"publicKey":self.public_key,"shortId":self.short_id,"spiderX":self.spider,"mldsa65Verify":self.mldsa});
        } else {
            stream["tlsSettings"] = json!({"serverName":self.server_name,"alpn":self.alpn,"fingerprint":self.fingerprint});
            if !self.ech_config.is_empty() {
                stream["tlsSettings"]["echConfigList"] = json!(self.ech_config);
            }
        }
        json!({"protocol":"vless", "settings":{"address":self.host,"port":self.port,"id":self.id,
            "encryption":self.encryption,"flow":self.flow}, "streamSettings":stream})
    }

    /// Keep connection-significant fields and ignore names, socket policy and DNS name case.
    pub fn identity(&self) -> String {
        let mut outbound = self.outbound();
        outbound["settings"]["address"] = json!(self.host.to_ascii_lowercase());
        let tls = &mut outbound["streamSettings"][format!("{}Settings", self.security)];
        tls["serverName"] = json!(self.server_name.to_lowercase());
        if self.security == "reality" {
            tls["publicKey"] = json!(normalize_key(&self.public_key));
            tls["shortId"] = json!(self.short_id.to_ascii_lowercase());
        }
        outbound.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn xray(link: &str) -> Result<Value> {
        Ok(parse_link(link)?.node.outbound())
    }

    const LINK: &str = "vless://custom%20id@node.example.com:443";

    #[test]
    fn identity_matches_legacy_outbound_and_ignores_only_equivalent_settings() {
        let uri = format!("{LINK}?security=tls&type=&flow=xtls-rprx-vision&alpn=h2#My%20node");
        let parsed = parse_link(&uri).unwrap();
        assert_eq!(parsed.name, "My node");
        let legacy = json!({
            "protocol":"vless", "fastConnectRetry":true,
            "settings":{"vnext":[{"address":"NODE.EXAMPLE.COM","port":443,
                "users":[{"id":"custom id","flow":"xtls-rprx-vision"}]}]},
            "streamSettings":{"network":"tcp","security":"tls","tlsSettings":{"alpn":["h2"]}}
        });
        assert_eq!(
            Node::import(&legacy).unwrap().identity(),
            parsed.node.identity()
        );
        for uri in [
            uri.replace("type=", "sni=NODE.Example.Com"),
            uri.replace("vision&", "vision-udp443&"),
            uri.replace("My%20node", "Renamed"),
        ] {
            assert_eq!(
                parse_link(&uri).unwrap().node.identity(),
                parsed.node.identity()
            );
        }
        for uri in [
            uri.replace(":443", ":8443"),
            uri.replace("custom%20id", "other"),
            uri.replace("type=", "sni=other.example.com"),
            uri.replace("alpn=h2", "alpn=http%2F1.1"),
        ] {
            assert_ne!(
                parse_link(&uri).unwrap().node.identity(),
                parsed.node.identity()
            );
        }
    }

    #[test]
    fn legacy_reality_password_and_padded_key_match_a_new_import() {
        let key = URL_SAFE_NO_PAD.encode([255; 32]);
        let node = parse_link(&format!("{LINK}?security=reality&pbk={key}&sid=AB12"))
            .unwrap()
            .node;
        let mut old = node.outbound();
        let settings = old["streamSettings"]["realitySettings"]
            .as_object_mut()
            .unwrap();
        settings.remove("publicKey");
        settings.insert("password".into(), json!(STANDARD.encode([255; 32])));
        settings.insert("shortId".into(), json!("ab12"));
        assert_eq!(Node::import(&old).unwrap().identity(), node.identity());
    }
    #[test]
    fn tls_preserves_original_fields_and_base64() {
        let o = xray(&format!(
            "{LINK}?type=tcp&security=tls&alpn=h2%2Chttp%2F1.1&ech=+w==#Work"
        ))
        .unwrap();
        assert_eq!(o["settings"]["id"], "custom id");
        assert_eq!(
            o["streamSettings"]["tlsSettings"],
            json!({"alpn":["h2","http/1.1"],"serverName":"node.example.com","fingerprint":"","echConfigList":"+w=="})
        );
    }
    #[test]
    fn reality_preserves_original_fields_and_vision_udp() {
        let key = URL_SAFE_NO_PAD.encode([42; 32]);
        let o=xray(&format!("{LINK}?type=raw&security=reality&sni=domain.example.com&pbk={key}&sid=ab12&spx=%2Fping&pqv=sample&fp=chrome&flow=xtls-rprx-vision")).unwrap();
        assert_eq!(
            o["streamSettings"]["realitySettings"],
            json!({"serverName":"domain.example.com","publicKey":key,"shortId":"ab12","spiderX":"/ping","mldsa65Verify":"sample","fingerprint":"chrome"})
        );
        assert_eq!(o["settings"]["flow"], "xtls-rprx-vision-udp443");
    }
    #[test]
    fn reject_insecure_or_ambiguous_links() {
        for q in [
            "security=none",
            "security=tls&type=ws",
            "security=tls&allowInsecure=1",
            "security=reality&pbk=invalid",
            "security=tls&security=reality",
            "security=tls&pqv=example",
            "security=tls&ech=https%3A%2F%2Fexample.com",
        ] {
            assert!(xray(&format!("{LINK}?{q}")).is_err());
        }
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    #[test]
    fn grpc_and_xhttp_round_trip_without_importing_arbitrary_engine_options() -> Result<()> {
        for (kind, options) in [
            ("grpc", "serviceName=mesh&mode=multi&authority=example.com"),
            ("xhttp", "path=%2Fa&host=example.com&mode=stream-up"),
        ] {
            let uri =
                format!("vless://test@edge.example.com:443?security=tls&type={kind}&{options}");
            let node = parse_link(&uri)?.node;
            let out = node.outbound();
            assert_eq!(out["streamSettings"]["network"], kind);
            assert_eq!(Node::import(&out)?.identity(), node.identity());
            assert!(parse_link(&(uri + "&extra=%7B%7D")).is_err());
        }
        Ok(())
    }
}
