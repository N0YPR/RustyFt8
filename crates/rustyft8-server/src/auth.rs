// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Who may use the web UI: one password for the station, and signed session cookies.
//!
//! The password is kept only as an Argon2 hash ([`hash_password`]), in the settings file. A
//! browser that gives it gets a session token, `expiry.signature`, where the signature is an
//! HMAC-SHA256 of the expiry under a random secret also kept in the settings file
//! ([`new_secret`]). Tokens are checked by recomputing the signature, so sessions survive a
//! restart and need no store; a new secret (when the password changes) ends every session.
//!
//! [`Throttle`] slows down guessing: five wrong passwords from one address within a minute and
//! that address waits half a minute before trying again.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// The shortest password accepted.
pub const MIN_PASSWORD: usize = 8;

/// How long a session lasts, seconds.
pub const SESSION_SECS: u64 = 30 * 24 * 3600;

/// The cookie holding the session token.
pub const COOKIE: &str = "rustyft8_session";

/// Whether `password` is acceptable as the station's password; why not, if not.
pub fn check_new_password(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!("the password must be at least {MIN_PASSWORD} characters"));
    }
    Ok(())
}

/// The hash kept for `password` (PHC string format, Argon2id with a random salt).
pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default().hash_password(password.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| e.to_string())
}

/// Whether `password` is the one `hash` was made from.
pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// Whether `hash` looks like something [`hash_password`] made.
pub fn is_password_hash(hash: &str) -> bool {
    PasswordHash::new(hash).is_ok()
}

/// A new random secret for signing session tokens: 64 hex digits.
pub fn new_secret() -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn signature(secret: &str, expiry: u64) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    mac.update(expiry.to_string().as_bytes());
    mac
}

/// A session token valid until `expiry` (Unix seconds).
pub fn make_token(secret: &str, expiry: u64) -> String {
    let sig = signature(secret, expiry).finalize().into_bytes();
    format!("{expiry}.{}", sig.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// Whether `token` was made with `secret` and has not expired at `now` (Unix seconds).
pub fn check_token(secret: &str, token: &str, now: u64) -> bool {
    let Some((expiry, sig)) = token.split_once('.') else { return false };
    let (Ok(expiry), Some(sig)) = (expiry.parse::<u64>(), from_hex(sig)) else { return false };
    !secret.is_empty() && expiry > now && signature(secret, expiry).verify_slice(&sig).is_ok()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// The session token in a `Cookie:` header, if there is one.
pub fn token_from_cookies(header: &str) -> Option<&str> {
    header.split(';').filter_map(|c| c.trim().split_once('=')).find(|(k, _)| *k == COOKIE).map(|(_, v)| v)
}

/// Failed logins, by address.
#[derive(Default)]
pub struct Throttle {
    failures: HashMap<IpAddr, Vec<Instant>>,
    blocked: HashMap<IpAddr, Instant>,
}

impl Throttle {
    /// Wrong passwords allowed from one address in [`Throttle::WINDOW`].
    pub const LIMIT: usize = 5;
    pub const WINDOW: Duration = Duration::from_secs(60);
    /// How long an address that reached the limit waits.
    pub const PENALTY: Duration = Duration::from_secs(30);

    /// How long `ip` must still wait before trying again, if it must.
    pub fn wait(&mut self, ip: IpAddr, now: Instant) -> Option<Duration> {
        let until = *self.blocked.get(&ip)?;
        if until <= now {
            self.blocked.remove(&ip);
            return None;
        }
        Some(until - now)
    }

    /// `ip` gave a wrong password.
    pub fn failed(&mut self, ip: IpAddr, now: Instant) {
        let f = self.failures.entry(ip).or_default();
        f.retain(|t| now.duration_since(*t) < Self::WINDOW);
        f.push(now);
        if f.len() >= Self::LIMIT {
            f.clear();
            self.blocked.insert(ip, now + Self::PENALTY);
        }
        // Forget addresses that have gone quiet, so this stays small.
        self.failures.retain(|_, f| f.iter().any(|t| now.duration_since(*t) < Self::WINDOW));
    }

    /// `ip` logged in: its failures are forgotten.
    pub fn succeeded(&mut self, ip: IpAddr) {
        self.failures.remove(&ip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_hashed_and_checked() {
        let h = hash_password("correct horse").unwrap();
        assert!(h.starts_with("$argon2id$"), "{h}");
        assert!(!h.contains("correct horse"));
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("correct hors", &h));
        assert!(!verify_password("correct horse", "not a hash"));
        assert_ne!(hash_password("correct horse").unwrap(), h, "salted");
        assert!(is_password_hash(&h) && !is_password_hash("hunter22"));
        assert!(check_new_password("short").is_err() && check_new_password("long enough").is_ok());
    }

    #[test]
    fn tokens_are_signed_and_expire() {
        let (secret, now) = (new_secret(), 1_800_000_000);
        assert_eq!(secret.len(), 64);
        assert_ne!(secret, new_secret());
        let t = make_token(&secret, now + 60);
        assert!(check_token(&secret, &t, now));
        assert!(!check_token(&secret, &t, now + 60), "expired");
        assert!(!check_token(&new_secret(), &t, now), "another secret: every session ends");
        assert!(!check_token("", &t, now));
        // Tampering with the expiry breaks the signature.
        let (_, sig) = t.split_once('.').unwrap();
        assert!(!check_token(&secret, &format!("{}.{sig}", now + 999_999), now));
        for bad in ["", ".", "x.y", "123", "123.zz", "123.abc"] {
            assert!(!check_token(&secret, bad, now), "{bad:?}");
        }
    }

    #[test]
    fn the_token_is_found_among_cookies() {
        assert_eq!(token_from_cookies("a=1; rustyft8_session=123.ab; b=2"), Some("123.ab"));
        assert_eq!(token_from_cookies("rustyft8_session=9.cd"), Some("9.cd"));
        assert_eq!(token_from_cookies("other=1"), None);
    }

    #[test]
    fn guessing_is_slowed_down_per_address() {
        let mut t = Throttle::default();
        let (a, b): (IpAddr, IpAddr) = ("192.168.1.9".parse().unwrap(), "192.168.1.10".parse().unwrap());
        let now = Instant::now();
        for i in 0..Throttle::LIMIT - 1 {
            t.failed(a, now + Duration::from_secs(i as u64));
            assert_eq!(t.wait(a, now + Duration::from_secs(i as u64)), None);
        }
        t.failed(a, now + Duration::from_secs(10));
        assert_eq!(t.wait(a, now + Duration::from_secs(10)), Some(Throttle::PENALTY));
        assert_eq!(t.wait(b, now + Duration::from_secs(10)), None, "other addresses are not held up");
        assert_eq!(t.wait(a, now + Duration::from_secs(40)), None, "the wait is over");
        // Failures spread out over more than the window never add up.
        let mut t = Throttle::default();
        for i in 0..20 {
            t.failed(b, now + Duration::from_secs(i * 20));
        }
        assert_eq!(t.wait(b, now + Duration::from_secs(400)), None);
        t.succeeded(b);
    }
}
