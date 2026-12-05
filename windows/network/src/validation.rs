pub(crate) use v2dpi_profile::validation::parse;
#[cfg(windows)]
pub(crate) use v2dpi_profile::validation::PAYLOADS;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn elevated_engines_only_accept_data_and_scoped_files() {
        let original = crate::profile::builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        for (field, bad) in [
            ("lists", json!({"../config.txt":"bad"})),
            ("lists", json!({"CoM1.txt":"bad"})),
            ("dpiArguments", json!(["--wf-raw=true"])),
            ("dpiArguments", json!(["--hostlist=C:\\outside.txt"])),
            ("dpiArguments", json!(["--ipset=[списки]/../ip.txt"])),
            (
                "dpiArguments",
                json!(["--dpi-desync-fake-tls=@outside.bin"]),
            ),
            (
                "dns",
                json!({"rules":[],"servers":[{"type":"hosts","path":"outside.txt"}]}),
            ),
            (
                "routing",
                json!({"final":"direct","rules":[],"rule_set":[{"type":"local","path":"outside.srs"}]}),
            ),
        ] {
            let mut p = original.clone();
            p[field] = bad;
            assert!(parse(&p.to_string()).is_err(), "{field}");
        }
        let json = crate::builtin_profile("youtube-3ggl-direct.json").unwrap();
        assert_eq!(parse(&json).unwrap()["youtubeStartupRetry"], true);
    }
}
