use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Session ticket lifetime (ms). Tickets are only needed to open a WebSocket.
pub const TICKET_TTL_MS: u64 = 10 * 60 * 1000;
const PREFIX: &str = "hd1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// Account UUID, or `guest:<uuid>`.
    pub sub: String,
    pub name: String,
    pub guest: bool,
    /// Issued-at and expiry, Unix milliseconds.
    pub iat: u64,
    pub exp: u64,
    /// Unique ticket id.
    pub jti: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TicketError {
    #[error("malformed ticket")]
    Malformed,
    #[error("bad ticket signature")]
    BadSignature,
    #[error("ticket expired")]
    Expired,
}

/// HMAC-SHA256 signing key for session tickets.
pub struct TicketKey {
    secret: Vec<u8>,
}

impl TicketKey {
    pub fn new(secret: &[u8]) -> Self {
        Self { secret: secret.to_vec() }
    }

    /// A random 256-bit key (development: tickets do not survive restarts).
    pub fn random() -> Self {
        let mut s = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut s);
        Self::new(&s)
    }

    fn mac(&self, data: &[u8]) -> [u8; 32] {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&self.secret).expect("HMAC accepts any key length");
        m.update(data);
        m.finalize().into_bytes().into()
    }

    pub fn issue(&self, sub: &str, name: &str, guest: bool, now_ms: u64) -> (String, Claims) {
        let claims = Claims {
            sub: sub.into(),
            name: name.into(),
            guest,
            iat: now_ms,
            exp: now_ms + TICKET_TTL_MS,
            jti: uuid::Uuid::new_v4().to_string(),
        };
        let payload = B64.encode(serde_json::to_vec(&claims).expect("claims serialise"));
        let signed = format!("{PREFIX}.{payload}");
        let sig = B64.encode(self.mac(signed.as_bytes()));
        (format!("{signed}.{sig}"), claims)
    }

    pub fn verify(&self, ticket: &str, now_ms: u64) -> Result<Claims, TicketError> {
        if ticket.len() > 2048 {
            return Err(TicketError::Malformed);
        }
        let mut parts = ticket.split('.');
        let (Some(prefix), Some(payload), Some(sig), None) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(TicketError::Malformed);
        };
        if prefix != PREFIX {
            return Err(TicketError::Malformed);
        }
        let sig = B64.decode(sig).map_err(|_| TicketError::Malformed)?;
        let expected = self.mac(format!("{prefix}.{payload}").as_bytes());
        if sig.len() != expected.len() || !bool::from(sig.as_slice().ct_eq(&expected)) {
            return Err(TicketError::BadSignature);
        }
        let claims: Claims =
            B64.decode(payload).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or(TicketError::Malformed)?;
        if now_ms >= claims.exp {
            return Err(TicketError::Expired);
        }
        Ok(claims)
    }
}

/// New refresh token (sent to the browser) and its SHA-256 (stored).
pub fn new_refresh_token() -> (String, [u8; 32]) {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = B64.encode(raw);
    let hash = refresh_hash(&token);
    (token, hash)
}

pub fn refresh_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_expiry() {
        let k = TicketKey::new(b"0123456789abcdef0123456789abcdef");
        let (t, c) = k.issue("8b0c…", "rahim", false, 1_000);
        assert!(t.starts_with("hd1."));
        assert_eq!(k.verify(&t, 1_000 + TICKET_TTL_MS - 1), Ok(c));
        assert_eq!(k.verify(&t, 1_000 + TICKET_TTL_MS), Err(TicketError::Expired));
    }

    #[test]
    fn rejects_tampering_and_wrong_keys() {
        let k = TicketKey::new(b"0123456789abcdef0123456789abcdef");
        let (t, _) = k.issue("user", "rahim", false, 0);
        let other = TicketKey::new(b"another-secret-another-secret-xx");
        assert_eq!(other.verify(&t, 1), Err(TicketError::BadSignature));
        // Swap in a forged payload (guest → user, longer expiry): signature breaks.
        let parts: Vec<&str> = t.split('.').collect();
        let forged = B64.encode(br#"{"sub":"admin","name":"x","guest":false,"iat":0,"exp":99999999999999,"jti":"j"}"#);
        assert_eq!(k.verify(&format!("hd1.{forged}.{}", parts[2]), 1), Err(TicketError::BadSignature));
        for bad in ["", "hd1", "hd1.a", "hd2.a.b", "hd1.a.b.c", "hd1.!!!.###"] {
            assert!(k.verify(bad, 1).is_err(), "{bad:?}");
        }
        assert_eq!(k.verify(&"x".repeat(5000), 1), Err(TicketError::Malformed));
    }

    #[test]
    fn refresh_tokens_are_random_and_hashed() {
        let (a, ha) = new_refresh_token();
        let (b, _) = new_refresh_token();
        assert_ne!(a, b);
        assert_eq!(a.len(), 43, "256 bits in base64url");
        assert_eq!(refresh_hash(&a), ha);
    }
}
