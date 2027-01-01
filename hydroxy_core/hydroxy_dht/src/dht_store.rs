//! BEP 0044: Storing Arbitrary Data in the DHT (`get` / `put`).
//!
//! Supports both:
//! - **Immutable items**: keyed by `SHA-1(bencode(v))` (max 1000 bytes).
//! - **Mutable items**: keyed by `SHA-1(public_key || salt)` and authenticated
//!   with Ed25519 signatures over `4:salt<len>:<salt>3:seqi<seq>e1:v<bencode(v)>`
//!   (or `3:seqi<seq>e1:v<bencode(v)>` when `salt` is empty), with monotonic `seq`
//!   ordering and optional Compare-And-Swap (`cas`).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use hydroxy_bencode::{decode::BencodedValue, encode::encode};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use sha1::{Digest, Sha1};

use crate::{errors::DHTError, id::NodeId};

// Maximum Bencoded Bytes length for stored arbitary data (Value `v`).
pub const MAX_DHT_STORE_VALUE_SIZE: usize = 1_000;

// Maximum Bytes length for Salt.
// Salt is used while mutatable DHT item/data...
// Salt is Optional, and without Salt a mutable item's DHT address is just SHA-1 Public Key which
// means only one Ed25519 keypair could only ever hold one value in entire DHT.
pub const MAX_SALT_SIZE: usize = 64;

// Stored items expires after 2 hours unless unless republished.
pub const ITEM_EXPIRY: Duration = Duration::from_hours(2);

// Maximum numbers of items to hold in memory to prevent unbounded growth.
const MAX_STORED_ITEMS_LIMIT: usize = 4 * 1_024; // 4 MB

// KRPC Error Codes for DHT Store.
pub const ERROR_VALUE_TOO_BIG: i64 = 205;
pub const ERROR_INVALID_SIGNATURE: i64 = 206;
pub const ERROR_SALT_TOO_BIG: i64 = 207;
// Compare & Swap (CAS) :
// "Someone else updated it before you (Compare-And-Swap failed)"
// CAS (Compare-And-Swap) is an optional expected sequence number sent in a put request meaning:
// "Only store my update if the node's current seq is still cas."
pub const ERROR_CAS_MISMATCH: i64 = 301;
// "Your update is older than what I already have"
// Every mutable item carries a sequence number (seq) that increases with each new revision (1 → 2 → 3 → ...).
pub const ERROR_SEQ_TOO_LOW: i64 = 302;

/// Calculates 20-Bytes DHT Target Key for immutable item (`SHA-1(bencode(v))`).
pub fn immutable_target(value: &BencodedValue) -> NodeId {
    let encoded = encode(value);
    Sha1::digest(&encoded).into()
}

/// Calculates 20-Bytes DHT Target Key for mutable item (`SHA-1(k + salt)`).
pub fn mutable_target(public_key: &[u8; 32], salt: &[u8]) -> NodeId {
    let mut hasher = Sha1::new();
    hasher.update(public_key);
    hasher.update(salt);
    hasher.finalize().into()
}

/// Signable Byte Fuffer for Ed25519 Signing/Verification:
/// - Empty salt: `3:seqi<seq>e1:v<bencode(v)>`
/// - Non-empty salt: `4:salt<len>:<salt>3:seqi<seq>e1:v<bencode(v)>`
pub fn mutable_signable_buffer(salt: &[u8], seq: i64, value: &BencodedValue) -> Vec<u8> {
    let encoded_v = encode(value);
    let mut buf = Vec::with_capacity(salt.len() + encoded_v.len() + 48);
    if !salt.is_empty() {
        buf.extend_from_slice(b"4:salt");
        buf.extend_from_slice(salt.len().to_string().as_bytes());
        buf.push(b':');
        buf.extend_from_slice(salt);
    }
    buf.extend_from_slice(b"3:seqi");
    buf.extend_from_slice(seq.to_string().as_bytes());
    buf.extend_from_slice(b"e1:v");
    buf.extend_from_slice(&encoded_v);
    buf
}

/// Verifies a Signature over `(salt, swq, value)`.
pub fn verify_mutable_signature(
    public_key: &[u8; 32],
    signature: &[u8; 64],
    salt: &[u8],
    seq: i64,
    value: &BencodedValue,
) -> bool {
    if salt.len() > MAX_SALT_SIZE || encode(value).len() > MAX_DHT_STORE_VALUE_SIZE {
        return false;
    }

    let msg = mutable_signable_buffer(salt, seq, value);
    let verifier = UnparsedPublicKey::new(&ED25519, public_key);
    verifier.verify(&msg, signature).is_ok()
}

/// A Signed mutable DHT Item...
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutableItem {
    pub public_key: [u8; 32],
    pub signature: [u8; 64],
    pub seq: i64,
    pub salt: Vec<u8>,
    pub value: BencodedValue,
}

impl MutableItem {
    /// Creates & Signs a mutable item using a 32-byte Ed25519 private seed.
    pub fn sign(
        seed: &[u8; 32],
        value: BencodedValue,
        seq: i64,
        salt: Vec<u8>,
    ) -> Result<Self, DHTError> {
        if salt.len() > MAX_SALT_SIZE {
            return Err(DHTError::KrpcError {
                code: ERROR_SALT_TOO_BIG,
                message: "salt too big".to_string(),
            });
        }

        if encode(&value).len() > MAX_DHT_STORE_VALUE_SIZE {
            return Err(DHTError::KrpcError {
                code: ERROR_VALUE_TOO_BIG,
                message: "message (v field) too big".to_string(),
            });
        }

        let key_pair = Ed25519KeyPair::from_seed_unchecked(seed)
            .map_err(|_| DHTError::Protocol("Invalid Ed2551 seed".into()))?;
        let mut public_key = [0u8; 32];
        public_key.copy_from_slice(key_pair.public_key().as_ref());

        let signable = mutable_signable_buffer(&salt, seq, &value);
        let sig = key_pair.sign(&signable);
        let mut signature = [0u8; 64];
        signature.copy_from_slice(sig.as_ref());

        Ok(Self {
            public_key,
            signature,
            seq,
            salt,
            value,
        })
    }

    /// Computes this mutable item's 20-byte DHT target (`SHA-1(k || salt)`).
    pub fn target(&self) -> NodeId {
        mutable_target(&self.public_key, &self.salt)
    }

    /// Verifies the Ed25519 signature and BEP 0044 size constraints.
    pub fn verify(&self) -> bool {
        verify_mutable_signature(
            &self.public_key,
            &self.signature,
            &self.salt,
            self.seq,
            &self.value,
        )
    }
}

/// Stored Item in the local DHT Item Table.
#[derive(Debug, Clone)]
pub enum StoredItem {
    Immutable {
        value: BencodedValue,
        updated_at: Instant,
    },
    Mutable {
        item: MutableItem,
        updated_at: Instant,
    },
}

/// Error returned when validating/storing a `put` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutError {
    pub code: i64,
    pub message: &'static str,
}

/// In-memory storage for immutable and mutable DHT items with 2-hour TTL.
pub struct ItemStorage {
    items: HashMap<NodeId, StoredItem>,
}

impl Default for ItemStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl ItemStorage {
    pub fn new() -> Self {
        Self {
            items: HashMap::new(),
        }
    }

    /// Retrieves a non-expired stored item by its 20-byte target key.
    pub fn get(&self, target: &NodeId) -> Option<&StoredItem> {
        let item = self.items.get(target)?;
        let ts = match item {
            StoredItem::Immutable { updated_at, .. } => *updated_at,
            StoredItem::Mutable { updated_at, .. } => *updated_at,
        };
        if ts.elapsed() <= ITEM_EXPIRY {
            Some(item)
        } else {
            None
        }
    }

    /// Stores a immutable item, enforcing the 1000-byte value cap.
    pub fn put_immutable(&mut self, value: BencodedValue) -> Result<NodeId, PutError> {
        let encoded = encode(&value);
        if encoded.len() > MAX_DHT_STORE_VALUE_SIZE {
            return Err(PutError {
                code: ERROR_VALUE_TOO_BIG,
                message: "message (v field) too big",
            });
        }
        let target: NodeId = Sha1::digest(&encoded).into();
        if self.items.len() >= MAX_STORED_ITEMS_LIMIT && !self.items.contains_key(&target) {
            self.prune_expired(ITEM_EXPIRY);
        }
        self.items.insert(
            target,
            StoredItem::Immutable {
                value,
                updated_at: Instant::now(),
            },
        );
        Ok(target)
    }

    /// Validates and stores a mutable item, enforcing salt/value limits,
    /// Ed25519 signature verification, monotonic `seq`, and optional `cas`.
    pub fn put_mutable(&mut self, item: MutableItem, cas: Option<i64>) -> Result<NodeId, PutError> {
        if item.salt.len() > MAX_SALT_SIZE {
            return Err(PutError {
                code: ERROR_SALT_TOO_BIG,
                message: "salt too big",
            });
        }
        if encode(&item.value).len() > MAX_DHT_STORE_VALUE_SIZE {
            return Err(PutError {
                code: ERROR_VALUE_TOO_BIG,
                message: "message (v field) too big",
            });
        }
        if !item.verify() {
            return Err(PutError {
                code: ERROR_INVALID_SIGNATURE,
                message: "invalid signature",
            });
        }

        let target = item.target();
        if let Some(StoredItem::Mutable {
            item: existing,
            updated_at,
        }) = self.items.get(&target)
        {
            if updated_at.elapsed() <= ITEM_EXPIRY {
                if item.seq < existing.seq {
                    return Err(PutError {
                        code: ERROR_SEQ_TOO_LOW,
                        message: "sequence number less than current",
                    });
                }
                if let Some(expected_cas) = cas {
                    if existing.seq != expected_cas {
                        return Err(PutError {
                            code: ERROR_CAS_MISMATCH,
                            message: "CAS hash mismatched, re-read value and try again",
                        });
                    }
                }
            }
        }

        if self.items.len() >= MAX_STORED_ITEMS_LIMIT && !self.items.contains_key(&target) {
            self.prune_expired(ITEM_EXPIRY);
        }
        self.items.insert(
            target,
            StoredItem::Mutable {
                item,
                updated_at: Instant::now(),
            },
        );
        Ok(target)
    }

    /// Prunes items older than `max_age`.
    pub fn prune_expired(&mut self, max_age: Duration) {
        let now = Instant::now();
        self.items.retain(|_, v| {
            let ts = match v {
                StoredItem::Immutable { updated_at, .. } => *updated_at,
                StoredItem::Mutable { updated_at, .. } => *updated_at,
            };
            now.duration_since(ts) <= max_age
        });
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bep0044_signable_buffer_and_ed25519_verification() {
        let val = BencodedValue::String(b"Hello World!".to_vec());

        // Exact signable buffers (without and with salt)
        assert_eq!(
            mutable_signable_buffer(b"", 1, &val),
            b"3:seqi1e1:v12:Hello World!"
        );
        assert_eq!(
            mutable_signable_buffer(b"foobar", 1, &val),
            b"4:salt6:foobar3:seqi1e1:v12:Hello World!"
        );

        // Sign and verify with Ed25519
        let seed = [0x42u8; 32];
        let mut item = MutableItem::sign(&seed, val.clone(), 1, b"foobar".to_vec()).unwrap();
        assert!(item.verify());

        // Official BEP 0044 immutable target for "Hello World!" -> SHA-1("12:Hello World!")
        let imm_target = immutable_target(&val);
        let expected_imm: [u8; 20] = Sha1::digest(b"12:Hello World!").into();
        assert_eq!(imm_target, expected_imm);

        // Tampering with seq or value invalidates signature
        item.seq = 2;
        assert!(!item.verify());
    }

    #[test]
    fn test_bep0044_storage_cas_seq_and_limits() {
        let mut store = ItemStorage::new();

        // Reject > 1000 byte value
        let huge = BencodedValue::String(vec![b'x'; 1000]); // bencode is 1005 bytes > 1000
        assert_eq!(
            store.put_immutable(huge).unwrap_err().code,
            ERROR_VALUE_TOO_BIG
        );

        // Reject > 64 byte salt
        let seed = [0x11u8; 32];
        let mut bad_salt =
            MutableItem::sign(&seed, BencodedValue::String(b"ok".to_vec()), 1, vec![]).unwrap();
        bad_salt.salt = vec![b's'; 65];
        assert_eq!(
            store.put_mutable(bad_salt, None).unwrap_err().code,
            ERROR_SALT_TOO_BIG
        );

        // Store seq=1, reject seq=0 (302), reject wrong CAS (301), accept matching CAS seq=2
        let v1 =
            MutableItem::sign(&seed, BencodedValue::String(b"v1".to_vec()), 1, vec![]).unwrap();
        let target = store.put_mutable(v1, None).unwrap();

        let v0 =
            MutableItem::sign(&seed, BencodedValue::String(b"v0".to_vec()), 0, vec![]).unwrap();
        assert_eq!(
            store.put_mutable(v0, None).unwrap_err().code,
            ERROR_SEQ_TOO_LOW
        );

        let v2 =
            MutableItem::sign(&seed, BencodedValue::String(b"v2".to_vec()), 2, vec![]).unwrap();
        assert_eq!(
            store.put_mutable(v2.clone(), Some(99)).unwrap_err().code,
            ERROR_CAS_MISMATCH
        );
        assert_eq!(store.put_mutable(v2.clone(), Some(1)).unwrap(), target);

        match store.get(&target).unwrap() {
            StoredItem::Mutable { item, .. } => assert_eq!(item.seq, 2),
            _ => panic!("Expected mutable item"),
        }
    }
}
