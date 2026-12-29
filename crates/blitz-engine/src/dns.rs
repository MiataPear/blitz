//! Memory-bounded DNS resolver with TTL caching and pluggable transport (OS DNS / future DoH).

use std::net::{IpAddr, ToSocketAddrs};

use blitz_core::{BoundedCache, MemoryFootprint};
use thiserror::Error;

/// Cap IPs stored per hostname so oversized DNS responses cannot inflate cache RAM.
const MAX_IPS_PER_HOST: usize = 8;
/// Default hard byte ceiling for the in-memory DNS cache (64 KiB).
const DEFAULT_DNS_CACHE_BYTES: usize = 64 * 1024;
/// Minimum TTL applied to resolved records to prevent thrashing.
const MIN_TTL_SECS: u64 = 30;

/// Errors returned during DNS resolution.
#[derive(Debug, Error)]
pub enum DnsError {
    #[error("empty or invalid hostname '{0}'")]
    InvalidHost(String),
    #[error("DNS lookup failed for '{host}': {source}")]
    LookupFailed {
        host: String,
        #[source]
        source: std::io::Error,
    },
    #[error("DNS lookup returned no IP addresses for '{0}'")]
    NoRecords(String),
}

/// A compact, heap-minimal cached DNS entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsRecord {
    /// Deduplicated IPv4/IPv6 addresses (boxed slice avoids unused `Vec` capacity).
    pub addresses: Box<[IpAddr]>,
    /// Unix timestamp (seconds) after which this entry must be refreshed.
    pub expires_at_secs: u64,
}

impl MemoryFootprint for DnsRecord {
    fn memory_bytes(&self) -> usize {
        size_of::<Self>() + self.addresses.len() * size_of::<IpAddr>()
    }
}

/// Result returned from [`DnsResolver::resolve`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsLookup {
    pub addresses: Box<[IpAddr]>,
    pub cache_hit: bool,
}

/// Pluggable DNS resolution transport (OS resolver today; DNS-over-HTTPS `1.1.1.1`/`8.8.8.8` next).
pub trait DnsTransport {
    /// Resolve `host` into `(addresses, ttl_secs)`.
    fn lookup(&self, host: &str) -> Result<(Vec<IpAddr>, u64), DnsError>;
}

/// Zero-dependency system resolver using `std::net::ToSocketAddrs`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDnsTransport {
    default_ttl_secs: u64,
}

impl SystemDnsTransport {
    #[must_use]
    pub const fn new(default_ttl_secs: u64) -> Self {
        Self { default_ttl_secs }
    }
}

impl DnsTransport for SystemDnsTransport {
    fn lookup(&self, host: &str) -> Result<(Vec<IpAddr>, u64), DnsError> {
        let iter = (host, 443)
            .to_socket_addrs()
            .map_err(|source| DnsError::LookupFailed {
                host: host.to_string(),
                source,
            })?;
        let mut addrs = Vec::new();
        for sock in iter {
            let ip = sock.ip();
            if !addrs.contains(&ip) {
                addrs.push(ip);
                if addrs.len() >= MAX_IPS_PER_HOST {
                    break;
                }
            }
        }
        if addrs.is_empty() {
            return Err(DnsError::NoRecords(host.to_string()));
        }
        Ok((addrs, self.default_ttl_secs))
    }
}

/// Bounded LRU DNS cache with strict entry-count, byte-budget, and TTL limits.
#[derive(Debug)]
pub struct DnsResolver<T: DnsTransport = SystemDnsTransport> {
    transport: T,
    cache: BoundedCache<Box<str>, DnsRecord>,
    max_ttl_secs: u64,
}

impl DnsResolver<SystemDnsTransport> {
    /// Construct a system-backed bounded DNS resolver.
    #[must_use]
    pub fn system(max_entries: usize, max_ttl_secs: u64) -> Self {
        let clamped_ttl = max_ttl_secs.max(MIN_TTL_SECS);
        Self::with_transport(
            SystemDnsTransport::new(clamped_ttl.min(300)),
            max_entries,
            DEFAULT_DNS_CACHE_BYTES,
            clamped_ttl,
        )
    }
}

impl<T: DnsTransport> DnsResolver<T> {
    /// Construct a bounded DNS resolver over a custom [`DnsTransport`].
    #[must_use]
    pub fn with_transport(
        transport: T,
        max_entries: usize,
        max_bytes: usize,
        max_ttl_secs: u64,
    ) -> Self {
        Self {
            transport,
            cache: BoundedCache::new(max_entries, max_bytes),
            max_ttl_secs: max_ttl_secs.max(MIN_TTL_SECS),
        }
    }

    /// Resolve a hostname (or IP literal directly without touching the cache or network).
    pub fn resolve(&mut self, host: &str, now_secs: u64) -> Result<DnsLookup, DnsError> {
        let normalized = normalize_host(host)?;
        if let Ok(ip) = normalized.parse::<IpAddr>() {
            return Ok(DnsLookup {
                addresses: vec![ip].into_boxed_slice(),
                cache_hit: true,
            });
        }

        let key: Box<str> = normalized.into_boxed_str();
        if let Some(entry) = self.cache.get(&key) {
            if entry.expires_at_secs > now_secs {
                return Ok(DnsLookup {
                    addresses: entry.addresses.clone(),
                    cache_hit: true,
                });
            }
            let _ = self.cache.remove(&key);
        }

        let (mut raw_addrs, raw_ttl) = self.transport.lookup(&key)?;
        raw_addrs.truncate(MAX_IPS_PER_HOST);
        if raw_addrs.is_empty() {
            return Err(DnsError::NoRecords(key.to_string()));
        }

        let ttl = raw_ttl.clamp(MIN_TTL_SECS, self.max_ttl_secs);
        let addresses = raw_addrs.into_boxed_slice();
        let record = DnsRecord {
            addresses: addresses.clone(),
            expires_at_secs: now_secs.saturating_add(ttl),
        };
        let _ = self.cache.insert(key, record);

        Ok(DnsLookup {
            addresses,
            cache_hit: false,
        })
    }

    /// Drop all cached DNS records to reclaim memory (e.g. on network change or hibernation).
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    /// Number of hostnames currently cached.
    #[must_use]
    pub fn cached_hosts(&self) -> usize {
        self.cache.len()
    }

    /// Approximate heap bytes currently occupied by cached DNS records.
    #[must_use]
    pub const fn cached_bytes(&self) -> usize {
        self.cache.total_bytes()
    }
}

fn normalize_host(host: &str) -> Result<String, DnsError> {
    let trimmed = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 || trimmed.contains(char::is_whitespace) {
        return Err(DnsError::InvalidHost(host.to_string()));
    }
    Ok(trimmed.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::net::{Ipv4Addr, Ipv6Addr};

    use super::*;

    struct MockTransport {
        calls: Cell<usize>,
    }

    impl DnsTransport for MockTransport {
        fn lookup(&self, host: &str) -> Result<(Vec<IpAddr>, u64), DnsError> {
            self.calls.set(self.calls.get() + 1);
            if host == "www.google.com" {
                Ok((
                    vec![
                        IpAddr::V4(Ipv4Addr::new(142, 250, 190, 68)),
                        IpAddr::V6(Ipv6Addr::LOCALHOST),
                    ],
                    120,
                ))
            } else {
                Err(DnsError::NoRecords(host.to_string()))
            }
        }
    }

    #[test]
    fn caches_dns_records_and_refreshes_after_ttl_expiry() {
        let transport = MockTransport {
            calls: Cell::new(0),
        };
        let mut resolver = DnsResolver::with_transport(transport, 16, 4096, 300);

        let first = resolver
            .resolve("WWW.GOOGLE.COM.", 1_000)
            .expect("first lookup");
        assert!(!first.cache_hit);
        assert_eq!(first.addresses.len(), 2);
        assert_eq!(resolver.cached_hosts(), 1);

        // Second lookup within TTL hits cache without calling transport.
        let second = resolver
            .resolve("www.google.com", 1_060)
            .expect("cached lookup");
        assert!(second.cache_hit);
        assert_eq!(resolver.transport.calls.get(), 1);

        // Lookup past TTL (1000 + 120 = 1120) refreshes from transport.
        let third = resolver
            .resolve("www.google.com", 1_200)
            .expect("expired lookup");
        assert!(!third.cache_hit);
        assert_eq!(resolver.transport.calls.get(), 2);
    }

    #[test]
    fn resolves_ip_literals_without_network_or_cache() {
        let transport = MockTransport {
            calls: Cell::new(0),
        };
        let mut resolver = DnsResolver::with_transport(transport, 16, 4096, 300);
        let res = resolver.resolve("127.0.0.1", 10).expect("ip literal");
        assert!(res.cache_hit);
        assert_eq!(res.addresses.as_ref(), &[IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        assert_eq!(resolver.cached_hosts(), 0);
        assert_eq!(resolver.transport.calls.get(), 0);
    }
}
