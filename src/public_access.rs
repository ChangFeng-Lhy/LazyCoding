use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PublicAccessConfig {
    pub origin: String,
    pub trusted_proxy_peers: Vec<String>,
    pub trusted_proxy_hops: usize,
}

impl Default for PublicAccessConfig {
    fn default() -> Self {
        Self {
            origin: String::new(),
            trusted_proxy_peers: Vec::new(),
            trusted_proxy_hops: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedPublicAccess {
    pub origin: String,
    host: String,
    port: u16,
    trusted_proxy_peers: Vec<IpPrefix>,
    trusted_proxy_hops: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IpPrefix {
    address: IpAddr,
    length: u8,
}

impl PublicAccessConfig {
    pub fn validate(&self) -> Result<ValidatedPublicAccess, String> {
        let origin = self.origin.trim();
        if !origin.starts_with("https://") {
            return Err("公网地址必须以 https:// 开头".to_string());
        }
        let authority = origin.strip_prefix("https://").unwrap_or_default();
        if authority.contains(['/', '?', '#']) {
            return Err("公网地址只能包含 HTTPS、主机名和端口".to_string());
        }
        let url = Url::parse(origin).map_err(|_| "公网地址必须是 HTTPS origin".to_string())?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("公网地址只能包含 HTTPS、主机名和端口".to_string());
        }

        let explicit_port =
            explicit_port(origin).ok_or_else(|| "公网地址必须显式填写端口".to_string())?;
        if explicit_port == 0 {
            return Err("公网端口必须大于 0".to_string());
        }
        let host = url
            .host_str()
            .ok_or_else(|| "公网地址缺少主机名".to_string())?
            .to_ascii_lowercase();
        if matches!(url.host(), Some(Host::Ipv6(_))) {
            return Err("IPv6 公网地址不受支持".to_string());
        }
        let port = url.port_or_known_default().unwrap_or(explicit_port);

        if self.trusted_proxy_peers.is_empty() {
            return Err("请填写反向代理的可信来源网段".to_string());
        }
        if !(1..=8).contains(&self.trusted_proxy_hops) {
            return Err("可信代理 hop 数必须在 1 到 8 之间".to_string());
        }
        let trusted_proxy_peers = self
            .trusted_proxy_peers
            .iter()
            .map(|value| IpPrefix::parse(value))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(ValidatedPublicAccess {
            origin: url.origin().ascii_serialization(),
            host,
            port,
            trusted_proxy_peers,
            trusted_proxy_hops: self.trusted_proxy_hops,
        })
    }
}

impl ValidatedPublicAccess {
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
                host.eq_ignore_ascii_case(&self.host)
                    && url.port_or_known_default() == Some(self.port)
            })
    }

    pub fn origin_matches(&self, origin: &str) -> bool {
        origin == self.origin
    }

    pub fn client_ip(
        &self,
        peer: IpAddr,
        forwarded_for: &str,
        forwarded_proto: &str,
    ) -> Option<IpAddr> {
        if !self.is_trusted_proxy(peer) || forwarded_proto != "https" {
            return None;
        }
        let chain = forwarded_for
            .split(',')
            .map(|value| value.trim().parse::<IpAddr>())
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let client_index = chain.len().checked_sub(self.trusted_proxy_hops)?;
        if chain[client_index + 1..]
            .iter()
            .any(|proxy| !self.is_trusted_proxy(*proxy))
        {
            return None;
        }
        chain.get(client_index).copied()
    }

    pub fn is_trusted_proxy(&self, address: IpAddr) -> bool {
        self.trusted_proxy_peers
            .iter()
            .any(|network| network.contains(address))
    }
}

impl IpPrefix {
    fn parse(value: &str) -> Result<Self, String> {
        let (address, length) = value
            .trim()
            .split_once('/')
            .ok_or_else(|| format!("代理来源必须使用 CIDR 格式：{value}"))?;
        let address = address
            .parse::<IpAddr>()
            .map_err(|_| format!("代理来源 IP 无效：{value}"))?;
        let length = length
            .parse::<u8>()
            .map_err(|_| format!("代理来源前缀长度无效：{value}"))?;
        let maximum = match address {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        if length > maximum {
            return Err(format!("代理来源前缀长度超出范围：{value}"));
        }
        Ok(Self { address, length })
    }

    fn contains(&self, candidate: IpAddr) -> bool {
        match (self.address, candidate) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                prefix_matches(u32::from(network), u32::from(address), self.length, 32)
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                prefix_matches(u128::from(network), u128::from(address), self.length, 128)
            }
            _ => false,
        }
    }
}

fn prefix_matches<T>(network: T, address: T, length: u8, width: u8) -> bool
where
    T: Into<u128> + Copy,
{
    if length == 0 {
        return true;
    }
    let shift = width - length;
    (network.into() >> shift) == (address.into() >> shift)
}

fn explicit_port(origin: &str) -> Option<u16> {
    let authority = origin
        .strip_prefix("https://")?
        .split(['/', '?', '#'])
        .next()?;
    let port = if let Some(bracketed) = authority.strip_prefix('[') {
        let (_, suffix) = bracketed.split_once(']')?;
        suffix.strip_prefix(':')?
    } else {
        authority.rsplit_once(':')?.1
    };
    port.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn config() -> PublicAccessConfig {
        PublicAccessConfig {
            origin: "https://remote.example:3397".into(),
            trusted_proxy_peers: vec!["127.0.0.0/8".into(), "::1/128".into()],
            trusted_proxy_hops: 1,
        }
    }

    #[test]
    fn validates_a_canonical_https_origin_with_an_explicit_port() {
        let validated = config().validate().unwrap();
        assert_eq!(validated.origin, "https://remote.example:3397");
        assert!(validated.authority_matches("REMOTE.EXAMPLE:3397"));
        assert!(!validated.authority_matches("remote.example:3398"));
        assert!(validated.origin_matches("https://remote.example:3397"));
        assert!(!validated.origin_matches("https://remote.example:3397/"));
    }

    #[test]
    fn rejects_non_https_or_non_origin_configuration() {
        for origin in [
            "http://remote.example:3397",
            "https://user@remote.example:3397",
            "https://remote.example:3397/remote",
            "https://remote.example:3397/",
            "https://remote.example:3397?next=/",
            "https://remote.example",
        ] {
            let mut candidate = config();
            candidate.origin = origin.into();
            assert!(candidate.validate().is_err(), "{origin}");
        }
    }

    #[test]
    fn rejects_ipv6_public_origin_urls() {
        let mut candidate = config();
        candidate.origin = "https://[2001:db8::1]:3397".into();
        assert!(candidate.validate().is_err());
    }

    #[test]
    fn resolves_forwarded_addresses_only_from_a_trusted_proxy_chain() {
        let validated = config().validate().unwrap();
        assert_eq!(
            validated.client_ip("127.0.0.1".parse().unwrap(), "198.51.100.4", "https"),
            Some("198.51.100.4".parse().unwrap())
        );
        assert_eq!(
            validated.client_ip("192.0.2.10".parse().unwrap(), "203.0.113.7", "https"),
            None
        );
        assert_eq!(
            validated.client_ip("127.0.0.1".parse().unwrap(), "198.51.100.4", "http"),
            None
        );
    }

    #[test]
    fn multiple_proxy_hops_must_match_the_configured_networks() {
        let mut candidate = config();
        candidate.trusted_proxy_hops = 2;
        let validated = candidate.validate().unwrap();
        assert_eq!(
            validated.client_ip(
                "127.0.0.1".parse().unwrap(),
                "198.51.100.4, 127.0.0.2",
                "https"
            ),
            Some("198.51.100.4".parse().unwrap())
        );
        assert_eq!(
            validated.client_ip(
                "127.0.0.1".parse().unwrap(),
                "198.51.100.4, 192.0.2.10",
                "https"
            ),
            None
        );
    }

    #[test]
    fn ipv4_and_ipv6_ranges_are_checked_without_cross_family_matches() {
        let ipv4 = IpPrefix::parse("192.0.2.0/24").unwrap();
        assert!(ipv4.contains(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11))));
        assert!(!ipv4.contains(IpAddr::V4(Ipv4Addr::new(192, 0, 3, 11))));
        assert!(!ipv4.contains(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(
            IpPrefix::parse("::1/128")
                .unwrap()
                .contains(IpAddr::V6(Ipv6Addr::LOCALHOST))
        );
    }
}
