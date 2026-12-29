use std::{
    fs::{self, OpenOptions},
    io::{Cursor, Write},
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
};

#[cfg(windows)]
use std::process::Command;

use anyhow::{Context, Result, anyhow};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose, SanType,
};
use sha2::{Digest, Sha256};
use time::{Duration as TimeDuration, OffsetDateTime};

const CA_CERT_FILE: &str = "ca-cert.pem";
const CA_KEY_FILE: &str = "ca-key.pem";
const SERVER_CERT_FILE: &str = "server-cert.pem";
const SERVER_KEY_FILE: &str = "server-key.pem";

#[derive(Clone)]
pub struct TlsMaterial {
    pub identity_dir: PathBuf,
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
    pub ca_cert_path: PathBuf,
    pub ca_pem: String,
    pub ca_fingerprint: String,
}

impl TlsMaterial {
    pub fn load_or_create(
        config_dir: &Path,
        lan_ips: &[IpAddr],
        public_host: Option<&str>,
    ) -> Result<Self> {
        let identity_dir = config_dir.join("identity");
        create_private_dir(&identity_dir)?;

        let ca_cert_path = identity_dir.join(CA_CERT_FILE);
        let ca_key_path = identity_dir.join(CA_KEY_FILE);
        let cert_path = identity_dir.join(SERVER_CERT_FILE);
        let key_path = identity_dir.join(SERVER_KEY_FILE);

        let ca_pem = match (
            fs::read_to_string(&ca_cert_path),
            fs::read_to_string(&ca_key_path),
        ) {
            (Ok(cert_pem), Ok(key_pem))
                if CertificateParams::from_ca_cert_pem(&cert_pem).is_ok()
                    && KeyPair::from_pem(&key_pem).is_ok() =>
            {
                cert_pem
            }
            _ => create_ca(&ca_cert_path, &ca_key_path)?.0,
        };

        protect_private_file(&ca_key_path)?;

        let material = Self {
            identity_dir,
            cert_path,
            key_path,
            ca_cert_path,
            ca_fingerprint: certificate_fingerprint(&ca_pem)?,
            ca_pem,
        };
        material.regenerate_server_certificate(lan_ips, public_host)?;
        Ok(material)
    }

    pub fn regenerate_server_certificate(
        &self,
        lan_ips: &[IpAddr],
        public_host: Option<&str>,
    ) -> Result<()> {
        let ca_cert_pem = fs::read_to_string(&self.ca_cert_path)
            .with_context(|| format!("无法读取本地 CA 证书 {}", self.ca_cert_path.display()))?;
        let ca_key_pem = fs::read_to_string(self.identity_dir.join(CA_KEY_FILE))
            .context("无法读取本地 CA 私钥")?;
        let ca_params = CertificateParams::from_ca_cert_pem(&ca_cert_pem)
            .map_err(|error| anyhow!("本地 CA 证书无法解析：{error}"))?;
        let ca_key = KeyPair::from_pem(&ca_key_pem)
            .map_err(|error| anyhow!("本地 CA 私钥无法解析：{error}"))?;
        let ca_cert = ca_params
            .self_signed(&ca_key)
            .map_err(|error| anyhow!("无法加载本地 CA：{error}"))?;

        let now = OffsetDateTime::now_utc();
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params.distinguished_name = DistinguishedName::new();
        params
            .distinguished_name
            .push(DnType::CommonName, "myserver local HTTPS");
        params.not_before = now - TimeDuration::days(1);
        params.not_after = now + TimeDuration::days(365);
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        params.subject_alt_names = subject_alt_names(lan_ips, public_host)?;

        let server_key = KeyPair::generate().context("无法生成服务器证书私钥")?;
        let server_cert = params
            .signed_by(&server_key, &ca_cert, &ca_key)
            .map_err(|error| anyhow!("无法签发服务器证书：{error}"))?;

        write_private_file(&self.key_path, server_key.serialize_pem().as_bytes())?;
        write_public_file(&self.cert_path, server_cert.pem().as_bytes())?;
        Ok(())
    }
}

pub fn config_dir() -> Result<PathBuf> {
    if let Some(configured) = std::env::var_os("MYSERVER_CONFIG_DIR")
        && !configured.is_empty()
    {
        return Ok(PathBuf::from(configured));
    }

    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Ok(PathBuf::from(local).join("myserver"));
        }
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            return Ok(PathBuf::from(home)
                .join("AppData")
                .join("Local")
                .join("myserver"));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(home) = std::env::var_os("HOME") {
            return Ok(PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("myserver"));
        }
    } else {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return Ok(PathBuf::from(xdg).join("myserver"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            return Ok(PathBuf::from(home).join(".config").join("myserver"));
        }
    }

    Err(anyhow!("无法解析 myserver 配置目录"))
}

fn create_ca(cert_path: &Path, key_path: &Path) -> Result<(String, String)> {
    let now = OffsetDateTime::now_utc();
    let mut params = CertificateParams::new(Vec::<String>::new())?;
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, "myserver Local Root CA");
    params
        .distinguished_name
        .push(DnType::OrganizationName, "myserver");
    params.not_before = now - TimeDuration::days(1);
    params.not_after = now + TimeDuration::days(3650);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];

    let key = KeyPair::generate().context("无法生成本地 CA 私钥")?;
    let cert = params
        .self_signed(&key)
        .map_err(|error| anyhow!("无法生成本地 CA 证书：{error}"))?;
    let cert_pem = cert.pem();
    let key_pem = key.serialize_pem();

    write_private_file(key_path, key_pem.as_bytes())?;
    write_public_file(cert_path, cert_pem.as_bytes())?;
    Ok((cert_pem, key_pem))
}

fn subject_alt_names(lan_ips: &[IpAddr], public_host: Option<&str>) -> Result<Vec<SanType>> {
    let mut names = vec![
        SanType::DnsName(
            "localhost"
                .try_into()
                .map_err(|_| anyhow!("无法构造 localhost SAN"))?,
        ),
        SanType::IpAddress(IpAddr::from([127, 0, 0, 1])),
    ];
    for ip in lan_ips {
        push_ipv4_san(&mut names, *ip);
    }
    if let Some(host) = public_host {
        let host = host.trim().to_ascii_lowercase();
        if let Ok(address) = host.parse::<Ipv4Addr>() {
            push_ipv4_san(&mut names, IpAddr::V4(address));
        } else if !host.is_empty() {
            let dns_name = host
                .clone()
                .try_into()
                .map_err(|_| anyhow!("无法构造公网地址 SAN：{host}"))?;
            if !names
                .iter()
                .any(|name| matches!(name, SanType::DnsName(existing) if existing == &dns_name))
            {
                names.push(SanType::DnsName(dns_name));
            }
        }
    }
    Ok(names)
}

fn push_ipv4_san(names: &mut Vec<SanType>, ip: IpAddr) {
    if !matches!(ip, IpAddr::V4(_)) {
        return;
    }
    if !names
        .iter()
        .any(|name| matches!(name, SanType::IpAddress(existing) if existing == &ip))
    {
        names.push(SanType::IpAddress(ip));
    }
}

fn certificate_fingerprint(cert_pem: &str) -> Result<String> {
    let mut reader = Cursor::new(cert_pem.as_bytes());
    let der = rustls_pemfile::certs(&mut reader)
        .next()
        .transpose()
        .context("本地 CA 证书 PEM 无法解析")?
        .ok_or_else(|| anyhow!("本地 CA 证书 PEM 为空"))?;
    let digest = Sha256::digest(der.as_ref());
    Ok(digest
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":"))
}

fn create_private_dir(path: &Path) -> Result<()> {
    if !path.exists() {
        fs::create_dir_all(path).with_context(|| format!("无法创建配置目录 {}", path.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("无法设置目录权限 {}", path.display()))?;
    }
    #[cfg(windows)]
    protect_windows_acl(path, true)?;
    Ok(())
}

fn write_public_file(path: &Path, contents: &[u8]) -> Result<()> {
    write_file(path, contents, false)
}

fn write_private_file(path: &Path, contents: &[u8]) -> Result<()> {
    write_file(path, contents, true)
}

fn write_file(path: &Path, contents: &[u8], private: bool) -> Result<()> {
    let suffix = getrandom::u64().unwrap_or_else(|_| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64
    });
    let file_name = path
        .file_name()
        .ok_or_else(|| anyhow!("目标文件路径无效：{}", path.display()))?;
    let temporary = path.with_file_name(format!(
        ".{}.tmp-{}-{suffix:016x}",
        file_name.to_string_lossy(),
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .with_context(|| format!("无法创建临时证书文件 {}", temporary.display()))?;
    if let Err(error) = file.write_all(contents).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("无法写入 {}", temporary.display()));
    }
    drop(file);
    #[cfg(windows)]
    if private && let Err(error) = protect_windows_acl(&temporary, false) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("无法原子替换 {}", path.display()));
    }

    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn protect_private_file(path: &Path) -> Result<()> {
    #[cfg(windows)]
    protect_windows_acl(path, false)?;
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

#[cfg(windows)]
fn protect_windows_acl(path: &Path, directory: bool) -> Result<()> {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let system32 = system_root.join("System32");
    let whoami = Command::new(system32.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .context("无法读取当前 Windows 用户 SID")?;
    if !whoami.status.success() {
        anyhow::bail!("whoami.exe 无法读取当前 Windows 用户 SID");
    }
    let sid = String::from_utf8_lossy(&whoami.stdout)
        .trim()
        .rsplit(',')
        .next()
        .unwrap_or_default()
        .trim_matches('"')
        .to_string();
    if !sid.starts_with("S-1-") {
        anyhow::bail!("whoami.exe 未返回有效 Windows 用户 SID");
    }

    let permission = if directory { "(OI)(CI)F" } else { "(F)" };
    let grants = [
        format!("*{sid}:{permission}"),
        format!("*S-1-5-18:{permission}"),
        format!("*S-1-5-32-544:{permission}"),
    ];
    let icacls = system32.join("icacls.exe");
    let reset = Command::new(&icacls)
        .arg(path)
        .arg("/reset")
        .output()
        .with_context(|| format!("无法重置私有 Windows ACL：{}", path.display()))?;
    if !reset.status.success() {
        let detail = String::from_utf8_lossy(&reset.stderr).trim().to_string();
        anyhow::bail!(
            "无法重置私有 Windows ACL：{}，{}",
            path.display(),
            if detail.is_empty() {
                String::from_utf8_lossy(&reset.stdout).trim().to_string()
            } else {
                detail
            }
        );
    }

    let output = Command::new(icacls)
        .arg(path)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .args(grants)
        .output()
        .with_context(|| format!("无法设置私有 Windows ACL：{}", path.display()))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        anyhow::bail!(
            "无法设置私有 Windows ACL：{}，{}",
            path.display(),
            if detail.is_empty() {
                String::from_utf8_lossy(&output.stdout).trim().to_string()
            } else {
                detail
            }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_reusable_local_ca_and_leaf_with_lan_sans() {
        let root = std::env::temp_dir().join(format!("myserver-tls-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        let material =
            TlsMaterial::load_or_create(&root, &["192.168.1.25".parse().unwrap()], None).unwrap();
        let first_ca = fs::read_to_string(&material.ca_cert_path).unwrap();
        assert!(material.ca_fingerprint.split(':').count() == 32);
        assert!(material.cert_path.is_file());
        assert!(material.key_path.is_file());

        let second = TlsMaterial::load_or_create(
            &root,
            &["192.168.1.26".parse().unwrap()],
            Some("remote.example"),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&second.ca_cert_path).unwrap(), first_ca);
        assert!(second.ca_fingerprint == material.ca_fingerprint);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn server_san_filter_never_adds_ipv6_addresses() {
        let sans =
            subject_alt_names(&["fd00::12".parse().unwrap()], Some("remote.example")).unwrap();
        assert!(sans.iter().any(|name| matches!(
            name,
            SanType::IpAddress(IpAddr::V4(address)) if address.is_loopback()
        )));
        assert!(sans.iter().any(|name| matches!(
            name,
            SanType::DnsName(host) if host.as_ref() == "remote.example"
        )));
        assert!(
            !sans
                .iter()
                .any(|name| matches!(name, SanType::IpAddress(IpAddr::V6(_))))
        );
        let ip_sans = subject_alt_names(&[], Some("203.0.113.8")).unwrap();
        assert!(ip_sans.iter().any(|name| matches!(
            name,
            SanType::IpAddress(IpAddr::V4(address)) if *address == Ipv4Addr::new(203, 0, 113, 8)
        )));
    }
}
