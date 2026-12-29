use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

/// Persisted public endpoint settings. The listener port is fixed by the runtime.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PublicAccessConfig {
    #[serde(alias = "origin")]
    pub address: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedPublicAccess {
    address: String,
    origin: String,
    host: PublicHost,
    port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PublicHost {
    Domain(String),
    Ipv4(Ipv4Addr),
}

impl PublicHost {
    fn text(&self) -> String {
        match self {
            Self::Domain(host) => host.clone(),
            Self::Ipv4(address) => address.to_string(),
        }
    }
}

impl PublicAccessConfig {
    pub fn validate(&self, port: u16) -> Result<ValidatedPublicAccess, String> {
        if port == 0 {
            return Err("公网端口必须大于 0".to_string());
        }
        let address = self.address.trim();
        if address.is_empty() {
            return Err("请填写公网地址".to_string());
        }

        let url = parse_address(address)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("公网地址只能包含 HTTPS 主机名或 IPv4 地址".to_string());
        }

        if let Some(configured_port) = explicit_port(address)?
            && configured_port != port
        {
            return Err(format!("公网端口固定为 {port}，不能自行配置"));
        }

        let host_text = url
            .host_str()
            .ok_or_else(|| "公网地址缺少主机名".to_string())?
            .to_ascii_lowercase();
        let host = match url.host() {
            Some(Host::Domain(_)) => {
                if host_text.is_empty() {
                    return Err("公网地址缺少主机名".to_string());
                }
                PublicHost::Domain(host_text)
            }
            Some(Host::Ipv4(address)) => PublicHost::Ipv4(address),
            Some(Host::Ipv6(_)) => return Err("IPv6 公网地址不受支持".to_string()),
            None => return Err("公网地址缺少主机名".to_string()),
        };
        let canonical_address = host.text();
        let origin = format!("https://{canonical_address}:{port}");

        Ok(ValidatedPublicAccess {
            address: canonical_address,
            origin,
            host,
            port,
        })
    }
}

impl ValidatedPublicAccess {
    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn host_for_tls(&self) -> &str {
        &self.address
    }

    pub fn authority_matches(&self, authority: &str) -> bool {
        let Ok(url) = Url::parse(&format!("https://{authority}")) else {
            return false;
        };
        url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.host_str().is_some_and(|host| {
                host.eq_ignore_ascii_case(&self.address)
                    && url.port_or_known_default() == Some(self.port)
            })
    }

    pub fn origin_matches(&self, origin: &str) -> bool {
        origin == self.origin
    }
}

fn parse_address(address: &str) -> Result<Url, String> {
    let candidate = if address.contains("://") {
        address.to_string()
    } else {
        format!("https://{address}")
    };
    let authority = candidate
        .split_once("://")
        .map(|(_, authority)| authority)
        .unwrap_or(candidate.as_str());
    if authority.contains(['/', '?', '#']) {
        return Err("公网地址不能包含路径、查询参数或片段".to_string());
    }
    let url =
        Url::parse(&candidate).map_err(|_| "公网地址必须是有效的主机名或 IPv4 地址".to_string())?;
    if url.scheme() != "https" {
        return Err("公网地址必须使用 HTTPS".to_string());
    }
    Ok(url)
}

fn explicit_port(address: &str) -> Result<Option<u16>, String> {
    let candidate = if address.contains("://") {
        address.to_string()
    } else {
        format!("https://{address}")
    };
    let authority = candidate
        .strip_prefix("https://")
        .and_then(|value| value.split(['/', '?', '#']).next())
        .unwrap_or_default();
    let port = if let Some(bracketed) = authority.strip_prefix('[') {
        let (_, suffix) = bracketed
            .split_once(']')
            .ok_or_else(|| "公网地址端口无效".to_string())?;
        suffix.strip_prefix(':')
    } else {
        authority.rsplit_once(':').map(|(_, port)| port)
    };
    let Some(port) = port else {
        return Ok(None);
    };
    if port.is_empty() {
        return Err("公网地址端口无效".to_string());
    }
    port.parse::<u16>()
        .map(Some)
        .map_err(|_| "公网地址端口无效".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(address: &str) -> PublicAccessConfig {
        PublicAccessConfig {
            address: address.into(),
            enabled: true,
        }
    }

    #[test]
    fn validates_a_hostname_with_the_fixed_public_port() {
        let validated = config("Remote.Example").validate(3397).unwrap();
        assert_eq!(validated.address(), "remote.example");
        assert_eq!(validated.origin(), "https://remote.example:3397");
        assert_eq!(validated.host_for_tls(), "remote.example");
        assert!(validated.authority_matches("REMOTE.EXAMPLE:3397"));
        assert!(!validated.authority_matches("remote.example:3398"));
        assert!(validated.origin_matches("https://remote.example:3397"));
        assert!(!validated.origin_matches("http://remote.example:3397"));
        assert!(!validated.origin_matches("https://remote.example:3397/"));
    }

    #[test]
    fn accepts_an_ipv4_address_and_an_old_full_https_origin() {
        let ip = config("203.0.113.8").validate(3397).unwrap();
        assert_eq!(ip.address(), "203.0.113.8");
        assert_eq!(ip.origin(), "https://203.0.113.8:3397");

        let legacy = config("https://remote.example:3397")
            .validate(3397)
            .unwrap();
        assert_eq!(legacy.address(), "remote.example");
        assert_eq!(legacy.origin(), "https://remote.example:3397");
    }

    #[test]
    fn rejects_other_ports_schemes_paths_and_ipv6() {
        for address in [
            "http://remote.example:3397",
            "remote.example:3398",
            "https://remote.example:3398",
            "https://remote.example:443",
            "remote.example/remote",
            "remote.example/",
            "https://remote.example:3397/",
            "remote.example?next=/",
            "remote.example#fragment",
            "user@remote.example",
            "https://[2001:db8::1]:3397",
            "",
        ] {
            assert!(config(address).validate(3397).is_err(), "{address}");
        }
    }

    #[test]
    fn old_proxy_fields_are_ignored_without_losing_the_address() {
        let parsed: PublicAccessConfig = serde_json::from_str(
            r#"{
                "origin": "https://remote.example:3397",
                "trustedProxyPeers": ["127.0.0.1/32"],
                "trustedProxyHops": 2
            }"#,
        )
        .unwrap();
        assert_eq!(parsed.address, "https://remote.example:3397");
        assert!(!parsed.enabled);
        assert_eq!(parsed.validate(3397).unwrap().address(), "remote.example");

        let serialized = serde_json::to_value(&parsed).unwrap();
        assert_eq!(
            serialized,
            serde_json::json!({
                "address": "https://remote.example:3397",
                "enabled": false,
            })
        );
    }
}
