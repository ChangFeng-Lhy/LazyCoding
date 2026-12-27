use std::{
    collections::HashMap,
    fmt,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};

const PIN_LENGTH: usize = 5;
const MAX_FAILURES_PER_IP: u32 = 5;
const MAX_GLOBAL_FAILURES: u32 = 50;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const LOCK_DURATION: Duration = Duration::from_secs(60);
const TOKEN_BYTES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientRole {
    Local,
    Remote,
}

impl ClientRole {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Local => "本机工作台",
            Self::Remote => "远程设备",
        }
    }
}

#[derive(Debug)]
pub struct TokenRecord {
    pub role: ClientRole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairError {
    InvalidPin,
    Locked { retry_after_secs: u64 },
    Internal,
}

impl fmt::Display for PairError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPin => formatter.write_str("PIN 不正确"),
            Self::Locked { retry_after_secs } => {
                write!(formatter, "尝试次数过多，请在 {retry_after_secs} 秒后重试")
            }
            Self::Internal => formatter.write_str("无法创建会话令牌"),
        }
    }
}

impl std::error::Error for PairError {}

#[derive(Clone)]
pub struct PairingManager {
    inner: Arc<Inner>,
}

struct Inner {
    pin: String,
    tokens: Mutex<HashMap<String, TokenRecord>>,
    limits: Mutex<PairingLimits>,
}

#[derive(Default)]
struct PairingLimits {
    by_ip: HashMap<IpAddr, FailureState>,
    global: FailureState,
}

#[derive(Default)]
struct FailureState {
    window_started: Option<Instant>,
    failures: u32,
    blocked_until: Option<Instant>,
}

impl PairingManager {
    pub fn new(pin: String) -> Self {
        debug_assert_eq!(pin.len(), PIN_LENGTH);
        Self {
            inner: Arc::new(Inner {
                pin,
                tokens: Mutex::new(HashMap::new()),
                limits: Mutex::new(PairingLimits::default()),
            }),
        }
    }

    pub fn issue_token(&self, role: ClientRole) -> Result<String> {
        let mut tokens = lock(&self.inner.tokens);
        for _ in 0..8 {
            let token = random_hex(TOKEN_BYTES)?;
            if !tokens.contains_key(&token) {
                tokens.insert(token.clone(), TokenRecord { role });
                return Ok(token);
            }
        }
        anyhow::bail!("无法生成唯一的会话令牌")
    }

    pub fn authorize(&self, token: &str) -> Option<ClientRole> {
        lock(&self.inner.tokens)
            .get(token)
            .map(|record| record.role)
    }

    pub fn verify_pin(
        &self,
        supplied_pin: &str,
        role: ClientRole,
        peer_ip: IpAddr,
    ) -> Result<String, PairError> {
        self.verify_pin_at(supplied_pin, role, peer_ip, Instant::now())
    }

    fn verify_pin_at(
        &self,
        supplied_pin: &str,
        role: ClientRole,
        peer_ip: IpAddr,
        now: Instant,
    ) -> Result<String, PairError> {
        if let Some(retry_after_secs) = lock(&self.inner.limits).retry_after(peer_ip, now) {
            return Err(PairError::Locked { retry_after_secs });
        }

        let normalized = normalize_pin(supplied_pin);
        let matches = normalized
            .as_deref()
            .is_some_and(|pin| constant_time_eq(pin.as_bytes(), self.inner.pin.as_bytes()));
        if !matches {
            let retry_after = lock(&self.inner.limits).record_failure(
                peer_ip,
                now,
                MAX_FAILURES_PER_IP,
                MAX_GLOBAL_FAILURES,
            );
            return Err(match retry_after {
                Some(retry_after_secs) => PairError::Locked { retry_after_secs },
                None => PairError::InvalidPin,
            });
        }

        lock(&self.inner.limits).clear_success(peer_ip);
        self.issue_token(role).map_err(|_| PairError::Internal)
    }

    pub fn revoke_remote_tokens(&self) {
        lock(&self.inner.tokens).retain(|_, record| record.role == ClientRole::Local);
    }
}

impl PairingLimits {
    fn retry_after(&mut self, peer_ip: IpAddr, now: Instant) -> Option<u64> {
        self.cleanup(now);
        let ip_block = self
            .by_ip
            .get(&peer_ip)
            .and_then(|state| state.blocked_until);
        let blocked_until = match (ip_block, self.global.blocked_until) {
            (Some(left), Some(right)) => Some(left.max(right)),
            (Some(value), None) | (None, Some(value)) => Some(value),
            (None, None) => None,
        };
        blocked_until.map(|until| ceil_seconds(until.saturating_duration_since(now)))
    }

    fn record_failure(
        &mut self,
        peer_ip: IpAddr,
        now: Instant,
        per_ip_limit: u32,
        global_limit: u32,
    ) -> Option<u64> {
        self.cleanup(now);
        let ip_block = self
            .by_ip
            .entry(peer_ip)
            .or_default()
            .record_failure(now, per_ip_limit);
        let global_block = self.global.record_failure(now, global_limit);
        ip_block.or(global_block)
    }

    fn clear_success(&mut self, peer_ip: IpAddr) {
        self.by_ip.remove(&peer_ip);
        self.global = FailureState::default();
    }

    fn cleanup(&mut self, now: Instant) {
        self.global.expire(now);
        self.by_ip.retain(|_, state| {
            state.expire(now);
            state.window_started.is_some() || state.blocked_until.is_some()
        });
    }
}

impl FailureState {
    fn expire(&mut self, now: Instant) {
        if self.blocked_until.is_some_and(|until| until <= now) {
            self.blocked_until = None;
        }
        if self
            .window_started
            .is_some_and(|started| now.saturating_duration_since(started) >= FAILURE_WINDOW)
        {
            self.window_started = None;
            self.failures = 0;
        }
    }

    fn record_failure(&mut self, now: Instant, limit: u32) -> Option<u64> {
        self.expire(now);
        if self.window_started.is_none() {
            self.window_started = Some(now);
        }
        self.failures = self.failures.saturating_add(1);
        if self.failures < limit {
            return None;
        }
        self.failures = 0;
        self.window_started = None;
        let until = now + LOCK_DURATION;
        self.blocked_until = Some(until);
        Some(ceil_seconds(LOCK_DURATION))
    }
}

pub fn generate_pin() -> Result<String> {
    const RANGE: u32 = 100_000;
    let limit = u32::MAX - (u32::MAX % RANGE);
    loop {
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes).context("无法生成配对 PIN")?;
        let value = u32::from_le_bytes(bytes);
        if value < limit {
            return Ok(format!("{:05}", value % RANGE));
        }
    }
}

pub fn normalize_pin(input: &str) -> Option<String> {
    let digits: String = input
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    (digits.len() == PIN_LENGTH && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(digits)
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).context("无法生成安全随机数")?;
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let length = left.len().max(right.len());
    let mut difference = left.len() ^ right.len();
    for index in 0..length {
        let left_byte = left.get(index).copied().unwrap_or(0);
        let right_byte = right.get(index).copied().unwrap_or(0);
        difference |= usize::from(left_byte ^ right_byte);
    }
    difference == 0
}

fn ceil_seconds(duration: Duration) -> u64 {
    let seconds = duration.as_secs();
    if duration.subsec_nanos() == 0 {
        seconds.max(1)
    } else {
        seconds.saturating_add(1)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_pin_is_always_five_digits() {
        for _ in 0..100 {
            let pin = generate_pin().unwrap();
            assert_eq!(pin.len(), 5);
            assert!(pin.bytes().all(|byte| byte.is_ascii_digit()));
        }
    }

    #[test]
    fn pin_normalization_accepts_spaces_but_rejects_other_input() {
        assert_eq!(normalize_pin(" 04 217 "), Some("04217".to_string()));
        assert_eq!(normalize_pin("0421a"), None);
        assert_eq!(normalize_pin("0421"), None);
    }

    #[test]
    fn successful_pairing_issues_a_role_bound_token() {
        let manager = PairingManager::new("04217".to_string());
        let peer = "192.168.1.20".parse().unwrap();
        let token = manager
            .verify_pin("04 217", ClientRole::Remote, peer)
            .unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(manager.authorize(&token), Some(ClientRole::Remote));
        assert_eq!(manager.authorize("not-a-token"), None);
    }

    #[test]
    fn repeated_failures_lock_the_peer_and_block_valid_pins_until_cooldown() {
        let manager = PairingManager::new("12345".to_string());
        let peer = "192.168.1.21".parse().unwrap();
        let now = Instant::now();
        for _ in 0..4 {
            assert_eq!(
                manager.verify_pin_at("99999", ClientRole::Remote, peer, now),
                Err(PairError::InvalidPin)
            );
        }
        assert!(matches!(
            manager.verify_pin_at("99999", ClientRole::Remote, peer, now),
            Err(PairError::Locked { .. })
        ));
        assert!(matches!(
            manager.verify_pin_at(
                "12345",
                ClientRole::Remote,
                peer,
                now + Duration::from_secs(30)
            ),
            Err(PairError::Locked { .. })
        ));
        assert!(
            manager
                .verify_pin_at(
                    "12345",
                    ClientRole::Remote,
                    peer,
                    now + Duration::from_secs(61)
                )
                .is_ok()
        );
    }

    #[test]
    fn revoking_remote_tokens_keeps_the_local_desktop_token() {
        let manager = PairingManager::new("12345".to_string());
        let local = manager.issue_token(ClientRole::Local).unwrap();
        let remote = manager.issue_token(ClientRole::Remote).unwrap();
        manager.revoke_remote_tokens();
        assert_eq!(manager.authorize(&local), Some(ClientRole::Local));
        assert_eq!(manager.authorize(&remote), None);
    }
}
