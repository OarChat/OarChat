use crate::notebook_model::{FolderPlaintextPayload, NotePlaintextPayload};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use blake2::digest::consts::U32;
use blake2::{Blake2b, Blake2b512};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use oarchat_protocol::notebook::{
    NotebookFolderDto, NotebookMemberKeyDto, NotebookNoteDto, NotebookNoteEnvelopeDto,
    NotebookVaultDto, RotateNotebookPasswordRequest, SetupNotebookVaultRequest,
    UpdateNotebookRecoveryRequest,
};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const NOTEBOOK_KDF_ALG: &str = "argon2id-v1";
pub const NOTEBOOK_CIPHER_ALG_V1: &str = "xchacha20poly1305-v1";
pub const NOTEBOOK_CIPHER_ALG_V2: &str = "xchacha20poly1305-v2";
pub const NOTEBOOK_CIPHER_ALG: &str = NOTEBOOK_CIPHER_ALG_V2;
const RECOVERY_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const RECOVERY_CODE_LEN: usize = 24;
const DEK_HKDF_INFO: &[u8] = b"oarchat-notebook-dek-v1";
const RECOVERY_HKDF_INFO: &[u8] = b"oarchat-notebook-recovery-v1";
const FOLDER_HKDF_INFO: &[u8] = b"oarchat-notebook-folder-v1";

pub const MIN_KDF_MEM_KIB: u32 = 4_096;
pub const MIN_PROD_KDF_MEM_KIB: u32 = 16_384;
/// Unified upper bound across `wasm32`, native, and backend so a vault created
/// on Desktop or accepted by the server can never lock out Web clients (S4-4).
pub const MAX_KDF_MEM_KIB: u32 = 262_144;
pub const MIN_KDF_ITERS: u32 = 1;
pub const MIN_PROD_KDF_ITERS: u32 = 2;
pub const MAX_KDF_ITERS: u32 = 10;
pub const MIN_KDF_PARALLELISM: u32 = 1;
pub const MAX_KDF_PARALLELISM: u32 = 4;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum NotebookCryptoError {
    #[error("random generator error: {0}")]
    Random(String),
    #[error("key derivation failed: {0}")]
    Kdf(String),
    #[error("encryption failed")]
    Encrypt,
    #[error("authentication failed (wrong password, recovery code, or tampered ciphertext)")]
    Decrypt,
    #[error("invalid encoding: {0}")]
    Encoding(String),
    #[error("missing decryption envelope for current user")]
    MissingEnvelope,
    #[error("recovery code is not configured on this vault")]
    NoRecoveryCode,
    #[error("invalid recovery code format")]
    InvalidRecoveryCode,
    #[error("passphrase is too weak")]
    WeakPassphrase,
    #[error("invalid or low-order X25519 public key")]
    InvalidPublicKey,
    #[error("invalid KDF parameters: {0}")]
    InvalidKdfParams(String),
    #[error("unsupported cryptographic algorithm: {0}")]
    UnsupportedAlgorithm(String),
    #[error("envelope key_epoch does not match note key_epoch")]
    EpochMismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub mem_kib: u32,
    pub iters: u32,
    pub parallelism: u32,
}

impl KdfParams {
    /// Production Argon2id profile for native desktop & mobile (~300–550ms on
    /// a background worker thread; strong brute-force resistance).
    pub const NATIVE_DEFAULT: Self = Self {
        mem_kib: 65_536,
        iters: 3,
        parallelism: 1,
    };

    /// Responsive Argon2id profile for single-threaded WebAssembly clients.
    pub const WASM_DEFAULT: Self = Self {
        mem_kib: 16_384,
        iters: 2,
        parallelism: 1,
    };

    /// Fast profile for deterministic unit & headless tests.
    pub const TEST_FAST: Self = Self {
        mem_kib: 4_096,
        iters: 1,
        parallelism: 1,
    };

    pub fn platform_default() -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self::WASM_DEFAULT
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::NATIVE_DEFAULT
        }
    }

    pub fn validate(self) -> Result<(), NotebookCryptoError> {
        if !(MIN_KDF_MEM_KIB..=MAX_KDF_MEM_KIB).contains(&self.mem_kib) {
            return Err(NotebookCryptoError::InvalidKdfParams(format!(
                "kdf_mem_kib {} out of bounds [{MIN_KDF_MEM_KIB}, {MAX_KDF_MEM_KIB}]",
                self.mem_kib
            )));
        }
        if !(MIN_KDF_ITERS..=MAX_KDF_ITERS).contains(&self.iters) {
            return Err(NotebookCryptoError::InvalidKdfParams(format!(
                "kdf_iters {} out of bounds [{MIN_KDF_ITERS}, {MAX_KDF_ITERS}]",
                self.iters
            )));
        }
        if !(MIN_KDF_PARALLELISM..=MAX_KDF_PARALLELISM).contains(&self.parallelism) {
            return Err(NotebookCryptoError::InvalidKdfParams(format!(
                "kdf_parallelism {} out of bounds [{MIN_KDF_PARALLELISM}, {MAX_KDF_PARALLELISM}]",
                self.parallelism
            )));
        }
        Ok(())
    }

    /// Strict production KDF validation enforcing at least `WASM_DEFAULT`
    /// strength (`>= 16_384 KiB`, `>= 2` iterations) so live vaults cannot be
    /// initialized or downgraded to `TEST_FAST` parameters (S4-4).
    pub fn validate_production(self) -> Result<(), NotebookCryptoError> {
        self.validate()?;
        if self.mem_kib < MIN_PROD_KDF_MEM_KIB {
            return Err(NotebookCryptoError::InvalidKdfParams(format!(
                "production kdf_mem_kib {} below minimum {MIN_PROD_KDF_MEM_KIB}",
                self.mem_kib
            )));
        }
        if self.iters < MIN_PROD_KDF_ITERS {
            return Err(NotebookCryptoError::InvalidKdfParams(format!(
                "production kdf_iters {} below minimum {MIN_PROD_KDF_ITERS}",
                self.iters
            )));
        }
        Ok(())
    }

    /// Computes password-rotation KDF parameters that never downgrade an
    /// existing vault's Argon2id cost when rotating password on a weaker
    /// platform (e.g. rotating a Desktop-created vault from Web) (S4-4).
    pub fn for_password_rotation(old: Self, platform_default: Self) -> Self {
        Self {
            mem_kib: old
                .mem_kib
                .max(platform_default.mem_kib)
                .clamp(MIN_PROD_KDF_MEM_KIB, MAX_KDF_MEM_KIB),
            iters: old
                .iters
                .max(platform_default.iters)
                .clamp(MIN_PROD_KDF_ITERS, MAX_KDF_ITERS),
            parallelism: old
                .parallelism
                .max(platform_default.parallelism)
                .clamp(MIN_KDF_PARALLELISM, MAX_KDF_PARALLELISM),
        }
    }
}

/// Canonical context bound into XChaCha20-Poly1305 AAD for note envelopes and
/// note ciphertexts. Prevents cross-workspace, cross-note, cross-channel,
/// cross-epoch, and `is_locked` metadata tampering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteCryptoContext<'a> {
    pub workspace_id: Uuid,
    pub note_id: Uuid,
    pub owner_id: Uuid,
    pub scope: &'a str,
    pub channel_id: Option<Uuid>,
    pub key_epoch: i32,
    pub is_locked: bool,
}

impl<'a> NoteCryptoContext<'a> {
    pub fn from_dto(note: &'a NotebookNoteDto) -> Self {
        Self {
            workspace_id: note.workspace_id,
            note_id: note.id,
            owner_id: note.owner_id,
            scope: note.scope.as_str(),
            channel_id: note.channel_id,
            key_epoch: note.key_epoch,
            is_locked: note.is_locked,
        }
    }
}

/// Canonical context bound into XChaCha20-Poly1305 AAD for encrypted folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderCryptoContext {
    pub workspace_id: Uuid,
    pub owner_id: Uuid,
    pub folder_id: Uuid,
}

impl FolderCryptoContext {
    pub fn from_dto(dto: &NotebookFolderDto) -> Self {
        Self {
            workspace_id: dto.workspace_id,
            owner_id: dto.owner_id,
            folder_id: dto.id,
        }
    }
}

/// Canonical context bound into XChaCha20-Poly1305 AAD for encrypted image blobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobCryptoContext<'a> {
    pub workspace_id: Uuid,
    pub note_id: Uuid,
    pub blob_id: Uuid,
    pub kind: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassphraseStrength {
    Empty,
    Weak,
    Fair,
    Good,
    Strong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassphraseAssessment {
    pub strength: PassphraseStrength,
    pub acceptable: bool,
    pub bars: u8,
}

const COMMON_WEAK_PASSWORDS: &[&str] = &[
    "12345678",
    "123456789",
    "1234567890",
    "password",
    "password123",
    "qwertyui",
    "qwerty123",
    "oarchat123",
    "admin123",
    "00000000",
    "11111111",
    "aaaaaaaa",
];

/// Evaluates Notebook Password strength with full support for memorable CJK /
/// Unicode passphrases (recommended in the design proposal).
pub fn evaluate_passphrase_strength(pw: &str) -> PassphraseAssessment {
    let trimmed = pw.trim();
    if trimmed.is_empty() {
        return PassphraseAssessment {
            strength: PassphraseStrength::Empty,
            acceptable: false,
            bars: 0,
        };
    }
    let char_count = trimmed.chars().count();
    let lower = trimmed.to_ascii_lowercase();
    let is_common = COMMON_WEAK_PASSWORDS.contains(&lower.as_str());
    let unique_chars = {
        let mut set = std::collections::HashSet::new();
        for c in trimmed.chars() {
            set.insert(c);
        }
        set.len()
    };
    if char_count < 8 || is_common || unique_chars < 4 {
        return PassphraseAssessment {
            strength: PassphraseStrength::Weak,
            acceptable: false,
            bars: 1,
        };
    }
    let has_non_ascii = !trimmed.is_ascii();
    let has_lower = trimmed.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = trimmed.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
    let has_sym = trimmed
        .chars()
        .any(|c| c.is_ascii_punctuation() || c.is_whitespace());
    let classes = u8::from(has_non_ascii) * 2
        + u8::from(has_lower)
        + u8::from(has_upper)
        + u8::from(has_digit)
        + u8::from(has_sym);

    if (char_count >= 12 && (classes >= 3 || has_non_ascii)) || char_count >= 16 {
        PassphraseAssessment {
            strength: PassphraseStrength::Strong,
            acceptable: true,
            bars: 4,
        }
    } else if char_count >= 10 && classes >= 2 {
        PassphraseAssessment {
            strength: PassphraseStrength::Good,
            acceptable: true,
            bars: 3,
        }
    } else {
        PassphraseAssessment {
            strength: PassphraseStrength::Fair,
            acceptable: true,
            bars: 2,
        }
    }
}

/// Validates that a 32-byte X25519 public key is NOT the all-zero key or any
/// low-order torsion point on Curve25519 (which would yield an all-zero ECDH
/// shared secret).
pub fn is_valid_x25519_public_key(bytes: &[u8; 32]) -> bool {
    let probe = StaticSecret::from([0x42u8; 32]);
    let shared = probe.diffie_hellman(&PublicKey::from(*bytes));
    shared.was_contributory()
}

/// Decrypted in-memory vault keys. Automatically zeroed from RAM when dropped
/// (e.g., on manual lock, auto-lock timeout, or logout).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct VaultSecrets {
    pub master_key: [u8; 32],
    pub x25519_secret: [u8; 32],
    #[zeroize(skip)]
    pub x25519_public: [u8; 32],
    #[zeroize(skip)]
    pub key_fingerprint: String,
}

impl std::fmt::Debug for VaultSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultSecrets")
            .field("key_fingerprint", &self.key_fingerprint)
            .finish_non_exhaustive()
    }
}

impl VaultSecrets {
    pub fn x25519_public_b64(&self) -> String {
        B64.encode(self.x25519_public)
    }

    pub fn self_member_key(&self, user_id: Uuid, display_name: String) -> NotebookMemberKeyDto {
        NotebookMemberKeyDto {
            user_id,
            display_name,
            x25519_public_key_b64: self.x25519_public_b64(),
            key_fingerprint: self.key_fingerprint.clone(),
        }
    }

    /// Reconstructs `VaultSecrets` from a cached OS Keychain Master Key + the
    /// server/cached `NotebookVaultDto` (unlocking personal & channel notes via
    /// verified biometric authentication without re-entering the Notebook Password).
    pub fn from_master_key_and_vault(
        master_key: [u8; 32],
        vault: &NotebookVaultDto,
    ) -> Result<Self, NotebookCryptoError> {
        let master_key = Zeroizing::new(master_key);
        let expected_pub = decode_key32(&vault.x25519_public_key_b64)?;
        if !is_valid_x25519_public_key(&expected_pub) {
            return Err(NotebookCryptoError::InvalidPublicKey);
        }
        let expected_fp = compute_key_fingerprint(&expected_pub);
        if !vault.key_fingerprint.is_empty() && vault.key_fingerprint != expected_fp {
            return Err(NotebookCryptoError::Decrypt);
        }
        let priv_ct = decode_b64(&vault.wrapped_x25519_private_key_b64)?;
        let priv_nonce = decode_nonce(&vault.wrapped_x25519_private_key_nonce_b64)?;
        let aad = aad_vault_x25519_priv(vault.user_id, &expected_pub);
        let priv_plain = Zeroizing::new(aead_decrypt(&master_key, &priv_nonce, &priv_ct, &aad)?);
        let x25519_secret = Zeroizing::new(
            <[u8; 32]>::try_from(priv_plain.as_slice())
                .map_err(|_| NotebookCryptoError::Decrypt)?,
        );
        let secret_obj = StaticSecret::from(*x25519_secret);
        let derived_pub = PublicKey::from(&secret_obj).to_bytes();
        if derived_pub != expected_pub {
            return Err(NotebookCryptoError::Decrypt);
        }
        Ok(Self {
            master_key: *master_key,
            x25519_secret: *x25519_secret,
            x25519_public: derived_pub,
            key_fingerprint: expected_fp,
        })
    }
}

fn fill_random<const N: usize>() -> Result<[u8; N], NotebookCryptoError> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).map_err(|e| NotebookCryptoError::Random(e.to_string()))?;
    Ok(buf)
}

fn decode_b64(s: &str) -> Result<Vec<u8>, NotebookCryptoError> {
    B64.decode(s.trim())
        .map_err(|e| NotebookCryptoError::Encoding(e.to_string()))
}

fn decode_nonce(s: &str) -> Result<[u8; 24], NotebookCryptoError> {
    decode_b64(s)?
        .try_into()
        .map_err(|_| NotebookCryptoError::Encoding("nonce must be 24 bytes".into()))
}

fn decode_key32(s: &str) -> Result<[u8; 32], NotebookCryptoError> {
    decode_b64(s)?
        .try_into()
        .map_err(|_| NotebookCryptoError::Encoding("key must be 32 bytes".into()))
}

fn aad_vault_pw_mk(user_id: Uuid, kdf_alg: &str, params: KdfParams, salt: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + kdf_alg.len() + salt.len());
    out.extend_from_slice(b"oarchat-nb-v1:vault-pw-mk:");
    out.extend_from_slice(user_id.as_bytes());
    out.extend_from_slice(&(kdf_alg.len() as u32).to_be_bytes());
    out.extend_from_slice(kdf_alg.as_bytes());
    out.extend_from_slice(&params.mem_kib.to_be_bytes());
    out.extend_from_slice(&params.iters.to_be_bytes());
    out.extend_from_slice(&params.parallelism.to_be_bytes());
    out.extend_from_slice(&(salt.len() as u32).to_be_bytes());
    out.extend_from_slice(salt);
    out
}

fn aad_vault_rec_mk(user_id: Uuid) -> [u8; 43] {
    let mut out = [0u8; 43];
    out[..27].copy_from_slice(b"oarchat-nb-v1:vault-rec-mk:");
    out[27..].copy_from_slice(user_id.as_bytes());
    out
}

fn aad_vault_x25519_priv(user_id: Uuid, pub_key: &[u8; 32]) -> [u8; 77] {
    let mut out = [0u8; 77];
    out[..29].copy_from_slice(b"oarchat-nb-v1:vault-x25519pk:");
    out[29..45].copy_from_slice(user_id.as_bytes());
    out[45..77].copy_from_slice(pub_key);
    out
}

fn aad_note_envelope_v1(ctx: &NoteCryptoContext<'_>, recipient_user_id: Uuid) -> [u8; 86] {
    let mut out = [0u8; 86];
    out[..18].copy_from_slice(b"oarchat-nb-v1:env:");
    out[18..34].copy_from_slice(ctx.workspace_id.as_bytes());
    out[34..50].copy_from_slice(ctx.note_id.as_bytes());
    out[50..66].copy_from_slice(ctx.owner_id.as_bytes());
    out[66..82].copy_from_slice(recipient_user_id.as_bytes());
    out[82..86].copy_from_slice(&ctx.key_epoch.to_be_bytes());
    out
}

/// Version 2 envelope AAD (`xchacha20poly1305-v2`) binding `scope` and
/// `channel_id` into every recipient DEK wrap so a compromised server cannot
/// spoof a shared channel note envelope as private (S4-1).
fn aad_note_envelope_v2(ctx: &NoteCryptoContext<'_>, recipient_user_id: Uuid) -> Vec<u8> {
    let mut out = Vec::with_capacity(108 + ctx.scope.len());
    out.extend_from_slice(b"oarchat-nb-v2:env:");
    out.extend_from_slice(ctx.workspace_id.as_bytes());
    out.extend_from_slice(ctx.note_id.as_bytes());
    out.extend_from_slice(ctx.owner_id.as_bytes());
    out.extend_from_slice(&(ctx.scope.len() as u32).to_be_bytes());
    out.extend_from_slice(ctx.scope.as_bytes());
    match ctx.channel_id {
        Some(ch) => {
            out.push(1);
            out.extend_from_slice(ch.as_bytes());
        }
        None => out.push(0),
    }
    out.extend_from_slice(recipient_user_id.as_bytes());
    out.extend_from_slice(&ctx.key_epoch.to_be_bytes());
    out
}

fn aad_note_ciphertext(ctx: &NoteCryptoContext<'_>) -> Vec<u8> {
    let mut out = Vec::with_capacity(96 + ctx.scope.len());
    out.extend_from_slice(b"oarchat-nb-v1:note:");
    out.extend_from_slice(ctx.workspace_id.as_bytes());
    out.extend_from_slice(ctx.note_id.as_bytes());
    out.extend_from_slice(ctx.owner_id.as_bytes());
    out.extend_from_slice(&(ctx.scope.len() as u32).to_be_bytes());
    out.extend_from_slice(ctx.scope.as_bytes());
    match ctx.channel_id {
        Some(ch) => {
            out.push(1);
            out.extend_from_slice(ch.as_bytes());
        }
        None => out.push(0),
    }
    out.extend_from_slice(&ctx.key_epoch.to_be_bytes());
    out.push(u8::from(ctx.is_locked));
    out
}

fn aad_folder_ciphertext(ctx: &FolderCryptoContext) -> [u8; 69] {
    let mut out = [0u8; 69];
    out[..21].copy_from_slice(b"oarchat-nb-v1:folder:");
    out[21..37].copy_from_slice(ctx.workspace_id.as_bytes());
    out[37..53].copy_from_slice(ctx.owner_id.as_bytes());
    out[53..69].copy_from_slice(ctx.folder_id.as_bytes());
    out
}

fn aad_blob_ciphertext(ctx: &BlobCryptoContext<'_>) -> Vec<u8> {
    let mut out = Vec::with_capacity(72 + ctx.kind.len());
    out.extend_from_slice(b"oarchat-nb-v1:blob:");
    out.extend_from_slice(ctx.workspace_id.as_bytes());
    out.extend_from_slice(ctx.note_id.as_bytes());
    out.extend_from_slice(ctx.blob_id.as_bytes());
    out.extend_from_slice(&(ctx.kind.len() as u32).to_be_bytes());
    out.extend_from_slice(ctx.kind.as_bytes());
    out
}

fn aead_encrypt(
    key: &[u8; 32],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<(Vec<u8>, [u8; 24]), NotebookCryptoError> {
    let nonce_bytes = fill_random::<24>()?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| NotebookCryptoError::Encrypt)?;
    Ok((ct, nonce_bytes))
}

fn aead_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 24],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, NotebookCryptoError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| NotebookCryptoError::Decrypt)
}

pub fn derive_password_kek(
    password: &str,
    salt: &[u8],
    params: KdfParams,
) -> Result<[u8; 32], NotebookCryptoError> {
    params.validate()?;
    if !(16..=64).contains(&salt.len()) {
        return Err(NotebookCryptoError::InvalidKdfParams(format!(
            "salt length {} out of bounds [16, 64]",
            salt.len()
        )));
    }
    let p = Params::new(params.mem_kib, params.iters, params.parallelism, Some(32))
        .map_err(|e| NotebookCryptoError::Kdf(e.to_string()))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, p);
    let mut out = [0u8; 32];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|e| NotebookCryptoError::Kdf(e.to_string()))?;
    Ok(out)
}

pub fn generate_kdf_salt() -> Result<[u8; 16], NotebookCryptoError> {
    fill_random::<16>()
}

/// Resumable, pure-Rust RFC 9106 Argon2id (v0x13, 32-byte tag) state machine
/// enabling true `<= 3.5ms` cooperative preemption in single-threaded
/// WebAssembly without JS glue or Web Workers, with full RAM zeroization on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Argon2idStepper {
    memory: Vec<[u64; 128]>,
    #[zeroize(skip)]
    lanes: usize,
    #[zeroize(skip)]
    iters: usize,
    #[zeroize(skip)]
    lane_length: usize,
    #[zeroize(skip)]
    segment_length: usize,
    #[zeroize(skip)]
    pass: usize,
    #[zeroize(skip)]
    slice: usize,
    #[zeroize(skip)]
    lane: usize,
    #[zeroize(skip)]
    index: usize,
    addresses: [u64; 128],
    input_block: [u64; 128],
    #[zeroize(skip)]
    done: bool,
}

impl Argon2idStepper {
    const SYNC_POINTS: usize = 4;

    #[inline(always)]
    fn f_blamka(x: u64, y: u64) -> u64 {
        let m = (x as u32 as u64).wrapping_mul(y as u32 as u64);
        x.wrapping_add(y).wrapping_add(m.wrapping_shl(1))
    }

    #[inline(always)]
    fn gb(a: &mut u64, b: &mut u64, c: &mut u64, d: &mut u64) {
        *a = Self::f_blamka(*a, *b);
        *d = (*d ^ *a).rotate_right(32);
        *c = Self::f_blamka(*c, *d);
        *b = (*b ^ *c).rotate_right(24);
        *a = Self::f_blamka(*a, *b);
        *d = (*d ^ *a).rotate_right(16);
        *c = Self::f_blamka(*c, *d);
        *b = (*b ^ *c).rotate_right(63);
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn permute_p(
        v0: &mut u64,
        v1: &mut u64,
        v2: &mut u64,
        v3: &mut u64,
        v4: &mut u64,
        v5: &mut u64,
        v6: &mut u64,
        v7: &mut u64,
        v8: &mut u64,
        v9: &mut u64,
        v10: &mut u64,
        v11: &mut u64,
        v12: &mut u64,
        v13: &mut u64,
        v14: &mut u64,
        v15: &mut u64,
    ) {
        Self::gb(v0, v4, v8, v12);
        Self::gb(v1, v5, v9, v13);
        Self::gb(v2, v6, v10, v14);
        Self::gb(v3, v7, v11, v15);
        Self::gb(v0, v5, v10, v15);
        Self::gb(v1, v6, v11, v12);
        Self::gb(v2, v7, v8, v13);
        Self::gb(v3, v4, v9, v14);
    }

    fn compress(x: &[u64; 128], y: &[u64; 128]) -> [u64; 128] {
        let mut r = [0u64; 128];
        for i in 0..128 {
            r[i] = x[i] ^ y[i];
        }
        let mut z = r;
        // Row-wise P across 8 rows of 16 u64 words.
        for row in 0..8 {
            let b = row * 16;
            let (
                mut v0,
                mut v1,
                mut v2,
                mut v3,
                mut v4,
                mut v5,
                mut v6,
                mut v7,
                mut v8,
                mut v9,
                mut v10,
                mut v11,
                mut v12,
                mut v13,
                mut v14,
                mut v15,
            ) = (
                z[b],
                z[b + 1],
                z[b + 2],
                z[b + 3],
                z[b + 4],
                z[b + 5],
                z[b + 6],
                z[b + 7],
                z[b + 8],
                z[b + 9],
                z[b + 10],
                z[b + 11],
                z[b + 12],
                z[b + 13],
                z[b + 14],
                z[b + 15],
            );
            Self::permute_p(
                &mut v0, &mut v1, &mut v2, &mut v3, &mut v4, &mut v5, &mut v6, &mut v7, &mut v8,
                &mut v9, &mut v10, &mut v11, &mut v12, &mut v13, &mut v14, &mut v15,
            );
            z[b] = v0;
            z[b + 1] = v1;
            z[b + 2] = v2;
            z[b + 3] = v3;
            z[b + 4] = v4;
            z[b + 5] = v5;
            z[b + 6] = v6;
            z[b + 7] = v7;
            z[b + 8] = v8;
            z[b + 9] = v9;
            z[b + 10] = v10;
            z[b + 11] = v11;
            z[b + 12] = v12;
            z[b + 13] = v13;
            z[b + 14] = v14;
            z[b + 15] = v15;
        }
        // Column-wise P across 8 columns of 8 pairs of u64 words.
        for col in 0..8 {
            let c = col * 2;
            let (
                mut v0,
                mut v1,
                mut v2,
                mut v3,
                mut v4,
                mut v5,
                mut v6,
                mut v7,
                mut v8,
                mut v9,
                mut v10,
                mut v11,
                mut v12,
                mut v13,
                mut v14,
                mut v15,
            ) = (
                z[c],
                z[c + 1],
                z[16 + c],
                z[16 + c + 1],
                z[32 + c],
                z[32 + c + 1],
                z[48 + c],
                z[48 + c + 1],
                z[64 + c],
                z[64 + c + 1],
                z[80 + c],
                z[80 + c + 1],
                z[96 + c],
                z[96 + c + 1],
                z[112 + c],
                z[112 + c + 1],
            );
            Self::permute_p(
                &mut v0, &mut v1, &mut v2, &mut v3, &mut v4, &mut v5, &mut v6, &mut v7, &mut v8,
                &mut v9, &mut v10, &mut v11, &mut v12, &mut v13, &mut v14, &mut v15,
            );
            z[c] = v0;
            z[c + 1] = v1;
            z[16 + c] = v2;
            z[16 + c + 1] = v3;
            z[32 + c] = v4;
            z[32 + c + 1] = v5;
            z[48 + c] = v6;
            z[48 + c + 1] = v7;
            z[64 + c] = v8;
            z[64 + c + 1] = v9;
            z[80 + c] = v10;
            z[80 + c + 1] = v11;
            z[96 + c] = v12;
            z[96 + c + 1] = v13;
            z[112 + c] = v14;
            z[112 + c + 1] = v15;
        }
        for i in 0..128 {
            z[i] ^= r[i];
        }
        z
    }

    /// RFC 9106 `H'(X, 1024)` returning a 128-word little-endian block.
    fn h_prime_1024(h0: &[u8; 64], block_idx: u32, lane_idx: u32) -> [u64; 128] {
        let mut out_bytes = [0u8; 1024];
        let mut h = Blake2b512::new();
        h.update(1024u32.to_le_bytes());
        h.update(h0);
        h.update(block_idx.to_le_bytes());
        h.update(lane_idx.to_le_bytes());
        let mut v: [u8; 64] = h.finalize().into();
        out_bytes[0..32].copy_from_slice(&v[0..32]);
        for k in 1..30 {
            let mut hk = Blake2b512::new();
            hk.update(v);
            v = hk.finalize().into();
            out_bytes[k * 32..(k + 1) * 32].copy_from_slice(&v[0..32]);
        }
        let mut h_last = Blake2b512::new();
        h_last.update(v);
        v = h_last.finalize().into();
        out_bytes[960..1024].copy_from_slice(&v);
        v.zeroize();

        let mut block = [0u64; 128];
        let (chunks, _) = out_bytes.as_chunks::<8>();
        for (w, &chunk) in block.iter_mut().zip(chunks) {
            *w = u64::from_le_bytes(chunk);
        }
        out_bytes.zeroize();
        block
    }

    pub fn new(
        password: &str,
        salt: &[u8],
        params: KdfParams,
    ) -> Result<Self, NotebookCryptoError> {
        params.validate()?;
        if !(16..=64).contains(&salt.len()) {
            return Err(NotebookCryptoError::InvalidKdfParams(format!(
                "salt length {} out of bounds [16, 64]",
                salt.len()
            )));
        }
        let lanes = params.parallelism as usize;
        let iters = params.iters as usize;
        let mut memory_blocks = (params.mem_kib as usize).max(2 * Self::SYNC_POINTS * lanes);
        let segment_length = memory_blocks / (lanes * Self::SYNC_POINTS);
        let lane_length = segment_length * Self::SYNC_POINTS;
        memory_blocks = lane_length * lanes;

        // Compute initial 64-byte H_0 per RFC 9106 Section 3.2.
        let mut h0_hasher = Blake2b512::new();
        h0_hasher.update(params.parallelism.to_le_bytes());
        h0_hasher.update(32u32.to_le_bytes()); // tag length
        h0_hasher.update(params.mem_kib.to_le_bytes()); // original m_cost
        h0_hasher.update(params.iters.to_le_bytes());
        h0_hasher.update(0x13u32.to_le_bytes()); // version 1.3
        h0_hasher.update(2u32.to_le_bytes()); // Argon2id
        h0_hasher.update((password.len() as u32).to_le_bytes());
        h0_hasher.update(password.as_bytes());
        h0_hasher.update((salt.len() as u32).to_le_bytes());
        h0_hasher.update(salt);
        h0_hasher.update(0u32.to_le_bytes()); // secret length
        h0_hasher.update(0u32.to_le_bytes()); // associated data length
        let mut h0: [u8; 64] = h0_hasher.finalize().into();

        let mut memory = vec![[0u64; 128]; memory_blocks];
        for lane in 0..lanes {
            memory[lane * lane_length] = Self::h_prime_1024(&h0, 0, lane as u32);
            memory[lane * lane_length + 1] = Self::h_prime_1024(&h0, 1, lane as u32);
        }
        h0.zeroize();

        let mut stepper = Self {
            memory,
            lanes,
            iters,
            lane_length,
            segment_length,
            pass: 0,
            slice: 0,
            lane: 0,
            index: 2,
            addresses: [0u64; 128],
            input_block: [0u64; 128],
            done: false,
        };
        stepper.init_segment_addresses();
        Ok(stepper)
    }

    fn init_segment_addresses(&mut self) {
        if self.pass == 0 && self.slice < 2 {
            self.input_block = [0u64; 128];
            self.input_block[0] = self.pass as u64;
            self.input_block[1] = self.lane as u64;
            self.input_block[2] = self.slice as u64;
            self.input_block[3] = self.memory.len() as u64;
            self.input_block[4] = self.iters as u64;
            self.input_block[5] = 2; // Argon2id
            self.next_address_block();
        }
    }

    fn next_address_block(&mut self) {
        let zero = [0u64; 128];
        self.input_block[6] = self.input_block[6].wrapping_add(1);
        let first = Self::compress(&zero, &self.input_block);
        self.addresses = Self::compress(&zero, &first);
    }

    fn index_alpha(&self, j1: u32, same_lane: bool) -> usize {
        let ref_area_size = if self.pass == 0 {
            if self.slice == 0 {
                self.index - 1
            } else if same_lane {
                self.slice * self.segment_length + self.index - 1
            } else {
                self.slice * self.segment_length - usize::from(self.index == 0)
            }
        } else if same_lane {
            self.lane_length - self.segment_length + self.index - 1
        } else {
            self.lane_length - self.segment_length - usize::from(self.index == 0)
        };
        let mut rel_pos = (j1 as u64).wrapping_mul(j1 as u64) >> 32;
        rel_pos = (ref_area_size as u64) - 1 - (((ref_area_size as u64) * rel_pos) >> 32);
        let start_pos = if self.pass != 0 && self.slice != Self::SYNC_POINTS - 1 {
            (self.slice + 1) * self.segment_length
        } else {
            0
        };
        (start_pos + rel_pos as usize) % self.lane_length
    }

    /// Executes up to `max_blocks` Argon2id block compressions.
    /// Returns `true` once all passes are complete and `finish()` may be called.
    pub fn step(&mut self, max_blocks: usize) -> bool {
        if self.done {
            return true;
        }
        let budget = max_blocks.max(1);
        let mut done_in_slice = 0usize;
        while done_in_slice < budget && !self.done {
            let data_independent = self.pass == 0 && self.slice < 2;
            if data_independent && self.index > 0 && self.index.is_multiple_of(128) {
                self.next_address_block();
            }

            let curr_offset =
                self.lane * self.lane_length + self.slice * self.segment_length + self.index;
            let prev_offset = if curr_offset.is_multiple_of(self.lane_length) {
                curr_offset + self.lane_length - 1
            } else {
                curr_offset - 1
            };

            let pseudo_rand = if data_independent {
                self.addresses[self.index % 128]
            } else {
                self.memory[prev_offset][0]
            };
            let j1 = (pseudo_rand & 0xffff_ffff) as u32;
            let j2 = (pseudo_rand >> 32) as u32;
            let ref_lane = if self.pass == 0 && self.slice == 0 {
                self.lane
            } else {
                (j2 as usize) % self.lanes
            };
            let ref_index = self.index_alpha(j1, ref_lane == self.lane);
            let ref_offset = ref_lane * self.lane_length + ref_index;

            let block = Self::compress(&self.memory[prev_offset], &self.memory[ref_offset]);
            if self.pass == 0 {
                self.memory[curr_offset] = block;
            } else {
                let dst = &mut self.memory[curr_offset];
                for i in 0..128 {
                    dst[i] ^= block[i];
                }
            }

            done_in_slice += 1;
            self.index += 1;
            if self.index >= self.segment_length {
                self.lane += 1;
                if self.lane >= self.lanes {
                    self.lane = 0;
                    self.slice += 1;
                    if self.slice >= Self::SYNC_POINTS {
                        self.slice = 0;
                        self.pass += 1;
                        if self.pass >= self.iters {
                            self.done = true;
                            break;
                        }
                    }
                }
                self.index = if self.pass == 0 && self.slice == 0 {
                    2
                } else {
                    0
                };
                self.init_segment_addresses();
            }
        }
        self.done
    }

    /// Finalizes the 32-byte derived key and zeroizes the memory arena on drop.
    pub fn finish(mut self) -> [u8; 32] {
        while !self.done {
            self.step(usize::MAX);
        }
        let mut final_block = self.memory[self.lane_length - 1];
        for lane in 1..self.lanes {
            let last = &self.memory[(lane + 1) * self.lane_length - 1];
            for i in 0..128 {
                final_block[i] ^= last[i];
            }
        }
        let mut block_bytes = [0u8; 1024];
        for (i, &w) in final_block.iter().enumerate() {
            block_bytes[i * 8..(i + 1) * 8].copy_from_slice(&w.to_le_bytes());
        }
        let mut h = Blake2b::<U32>::new();
        h.update(32u32.to_le_bytes());
        h.update(block_bytes);
        let out: [u8; 32] = h.finalize().into();
        final_block.zeroize();
        block_bytes.zeroize();
        out
    }
}

pub fn validate_vault_kdf_params(
    vault: &NotebookVaultDto,
) -> Result<(Vec<u8>, KdfParams), NotebookCryptoError> {
    validate_vault_kdf(vault)
}

pub fn validate_vault_kdf_params_production(
    vault: &NotebookVaultDto,
) -> Result<(Vec<u8>, KdfParams), NotebookCryptoError> {
    let (salt, params) = validate_vault_kdf(vault)?;
    params.validate_production()?;
    Ok((salt, params))
}

fn validate_vault_kdf(
    vault: &NotebookVaultDto,
) -> Result<(Vec<u8>, KdfParams), NotebookCryptoError> {
    if vault.kdf_algorithm != NOTEBOOK_KDF_ALG {
        return Err(NotebookCryptoError::UnsupportedAlgorithm(
            vault.kdf_algorithm.clone(),
        ));
    }
    let salt = decode_b64(&vault.kdf_salt_b64)?;
    if !(16..=64).contains(&salt.len()) {
        return Err(NotebookCryptoError::InvalidKdfParams(format!(
            "salt length {} out of bounds [16, 64]",
            salt.len()
        )));
    }
    let params = KdfParams {
        mem_kib: vault.kdf_mem_kib,
        iters: vault.kdf_iters,
        parallelism: vault.kdf_parallelism,
    };
    params.validate()?;
    Ok((salt, params))
}

pub fn generate_recovery_code() -> Result<String, NotebookCryptoError> {
    let mut raw = fill_random::<RECOVERY_CODE_LEN>()?;
    let mut chars = String::with_capacity(RECOVERY_CODE_LEN + 5);
    for (i, b) in raw.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            chars.push('-');
        }
        chars.push(RECOVERY_ALPHABET[(*b as usize) % RECOVERY_ALPHABET.len()] as char);
    }
    raw.zeroize();
    Ok(chars)
}

pub fn normalize_recovery_code(input: &str) -> Result<String, NotebookCryptoError> {
    let cleaned: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if cleaned.len() != RECOVERY_CODE_LEN {
        return Err(NotebookCryptoError::InvalidRecoveryCode);
    }
    Ok(cleaned)
}

fn derive_recovery_kek(code: &str) -> Result<[u8; 32], NotebookCryptoError> {
    let mut normalized = normalize_recovery_code(code)?;
    let hk = Hkdf::<Sha256>::new(Some(b"oarchat-recovery-salt-v1"), normalized.as_bytes());
    normalized.zeroize();
    let mut kek = [0u8; 32];
    hk.expand(RECOVERY_HKDF_INFO, &mut kek)
        .map_err(|_| NotebookCryptoError::Kdf("hkdf expand".into()))?;
    Ok(kek)
}

pub fn compute_key_fingerprint(public_key: &[u8; 32]) -> String {
    let digest = Sha256::digest(public_key);
    format!(
        "{:02X}{:02X} · {:02X}{:02X} · {:02X}{:02X} · {:02X}{:02X}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]
    )
}

/// Initializes a new zero-knowledge Notebook Vault with a memorable Notebook
/// Password and an OPTIONAL recovery code (`generate_recovery == false` skips
/// recovery code creation entirely).
pub fn setup_vault(
    user_id: Uuid,
    password: &str,
    generate_recovery: bool,
    params: KdfParams,
) -> Result<(VaultSecrets, SetupNotebookVaultRequest, Option<String>), NotebookCryptoError> {
    if !evaluate_passphrase_strength(password).acceptable {
        return Err(NotebookCryptoError::WeakPassphrase);
    }
    params.validate()?;
    let salt = fill_random::<16>()?;
    let pw_kek = derive_password_kek(password, &salt, params)?;
    setup_vault_with_kek(user_id, salt, params, pw_kek, generate_recovery)
}

pub fn setup_vault_with_kek(
    user_id: Uuid,
    salt: [u8; 16],
    params: KdfParams,
    pw_kek: [u8; 32],
    generate_recovery: bool,
) -> Result<(VaultSecrets, SetupNotebookVaultRequest, Option<String>), NotebookCryptoError> {
    let pw_kek = Zeroizing::new(pw_kek);
    params.validate()?;
    let master_key = Zeroizing::new(fill_random::<32>()?);
    let pw_aad = aad_vault_pw_mk(user_id, NOTEBOOK_KDF_ALG, params, &salt);
    let (wrapped_mk, mk_nonce) = aead_encrypt(&pw_kek, master_key.as_slice(), &pw_aad)?;

    let (recovery_code, rec_wrap_b64, rec_nonce_b64) = if generate_recovery {
        let code = generate_recovery_code()?;
        let rec_kek = Zeroizing::new(derive_recovery_kek(&code)?);
        let rec_aad = aad_vault_rec_mk(user_id);
        let (rec_ct, rec_nonce) = aead_encrypt(&rec_kek, master_key.as_slice(), &rec_aad)?;
        (
            Some(code),
            Some(B64.encode(rec_ct)),
            Some(B64.encode(rec_nonce)),
        )
    } else {
        (None, None, None)
    };

    let x25519_secret = Zeroizing::new(fill_random::<32>()?);
    let static_sec = StaticSecret::from(*x25519_secret);
    let x25519_public = PublicKey::from(&static_sec).to_bytes();
    let priv_aad = aad_vault_x25519_priv(user_id, &x25519_public);
    let (wrapped_x25519_priv, x25519_nonce) =
        aead_encrypt(&master_key, x25519_secret.as_slice(), &priv_aad)?;
    let key_fingerprint = compute_key_fingerprint(&x25519_public);

    let req = SetupNotebookVaultRequest {
        kdf_algorithm: NOTEBOOK_KDF_ALG.to_string(),
        kdf_salt_b64: B64.encode(salt),
        kdf_mem_kib: params.mem_kib,
        kdf_iters: params.iters,
        kdf_parallelism: params.parallelism,
        wrapped_master_key_b64: B64.encode(wrapped_mk),
        wrapped_master_key_nonce_b64: B64.encode(mk_nonce),
        recovery_wrapped_master_key_b64: rec_wrap_b64,
        recovery_wrapped_master_key_nonce_b64: rec_nonce_b64,
        x25519_public_key_b64: B64.encode(x25519_public),
        wrapped_x25519_private_key_b64: B64.encode(wrapped_x25519_priv),
        wrapped_x25519_private_key_nonce_b64: B64.encode(x25519_nonce),
        key_fingerprint: key_fingerprint.clone(),
    };

    let secrets = VaultSecrets {
        master_key: *master_key,
        x25519_secret: *x25519_secret,
        x25519_public,
        key_fingerprint,
    };

    Ok((secrets, req, recovery_code))
}

pub fn unlock_vault_with_password(
    password: &str,
    vault: &NotebookVaultDto,
) -> Result<VaultSecrets, NotebookCryptoError> {
    let (salt, params) = validate_vault_kdf(vault)?;
    let kek = derive_password_kek(password, &salt, params)?;
    unlock_vault_with_kek(vault, &salt, params, kek)
}

pub fn unlock_vault_with_kek(
    vault: &NotebookVaultDto,
    salt: &[u8],
    params: KdfParams,
    kek: [u8; 32],
) -> Result<VaultSecrets, NotebookCryptoError> {
    let kek = Zeroizing::new(kek);
    let mk_ct = decode_b64(&vault.wrapped_master_key_b64)?;
    let mk_nonce = decode_nonce(&vault.wrapped_master_key_nonce_b64)?;
    let pw_aad = aad_vault_pw_mk(vault.user_id, &vault.kdf_algorithm, params, salt);
    let mk_plain = Zeroizing::new(aead_decrypt(&kek, &mk_nonce, &mk_ct, &pw_aad)?);
    let master_key = Zeroizing::new(
        <[u8; 32]>::try_from(mk_plain.as_slice()).map_err(|_| NotebookCryptoError::Decrypt)?,
    );
    VaultSecrets::from_master_key_and_vault(*master_key, vault)
}

pub fn verify_vault_password(password: &str, vault: &NotebookVaultDto) -> bool {
    unlock_vault_with_password(password, vault).is_ok()
}

pub fn unlock_vault_with_recovery_code(
    recovery_code: &str,
    vault: &NotebookVaultDto,
) -> Result<VaultSecrets, NotebookCryptoError> {
    let (Some(wrap_b64), Some(nonce_b64)) = (
        vault.recovery_wrapped_master_key_b64.as_deref(),
        vault.recovery_wrapped_master_key_nonce_b64.as_deref(),
    ) else {
        return Err(NotebookCryptoError::NoRecoveryCode);
    };
    let mk_ct = decode_b64(wrap_b64)?;
    let mk_nonce = decode_nonce(nonce_b64)?;
    let rec_kek = Zeroizing::new(derive_recovery_kek(recovery_code)?);
    let rec_aad = aad_vault_rec_mk(vault.user_id);
    let mk_plain = Zeroizing::new(aead_decrypt(&rec_kek, &mk_nonce, &mk_ct, &rec_aad)?);
    let master_key = Zeroizing::new(
        <[u8; 32]>::try_from(mk_plain.as_slice()).map_err(|_| NotebookCryptoError::Decrypt)?,
    );
    VaultSecrets::from_master_key_and_vault(*master_key, vault)
}

/// Rotates the Notebook Password by re-wrapping the existing 256-bit Master Key
/// under a fresh salt + Argon2id KEK (no note re-encryption needed).
pub fn rotate_vault_password(
    user_id: Uuid,
    new_password: &str,
    secrets: &VaultSecrets,
    expected_vault_version: i64,
    params: KdfParams,
) -> Result<RotateNotebookPasswordRequest, NotebookCryptoError> {
    if !evaluate_passphrase_strength(new_password).acceptable {
        return Err(NotebookCryptoError::WeakPassphrase);
    }
    params.validate()?;
    let salt = fill_random::<16>()?;
    let new_kek = derive_password_kek(new_password, &salt, params)?;
    rotate_vault_password_with_kek(
        user_id,
        salt,
        params,
        new_kek,
        secrets,
        expected_vault_version,
    )
}

pub fn rotate_vault_password_with_kek(
    user_id: Uuid,
    salt: [u8; 16],
    params: KdfParams,
    new_kek: [u8; 32],
    secrets: &VaultSecrets,
    expected_vault_version: i64,
) -> Result<RotateNotebookPasswordRequest, NotebookCryptoError> {
    let new_kek = Zeroizing::new(new_kek);
    params.validate()?;
    let pw_aad = aad_vault_pw_mk(user_id, NOTEBOOK_KDF_ALG, params, &salt);
    let (wrapped_mk, mk_nonce) = aead_encrypt(&new_kek, &secrets.master_key, &pw_aad)?;
    Ok(RotateNotebookPasswordRequest {
        expected_vault_version,
        kdf_algorithm: NOTEBOOK_KDF_ALG.to_string(),
        kdf_salt_b64: B64.encode(salt),
        kdf_mem_kib: params.mem_kib,
        kdf_iters: params.iters,
        kdf_parallelism: params.parallelism,
        wrapped_master_key_b64: B64.encode(wrapped_mk),
        wrapped_master_key_nonce_b64: B64.encode(mk_nonce),
    })
}

pub fn generate_recovery_update(
    user_id: Uuid,
    secrets: &VaultSecrets,
    expected_vault_version: i64,
) -> Result<(String, UpdateNotebookRecoveryRequest), NotebookCryptoError> {
    let code = generate_recovery_code()?;
    let rec_kek = Zeroizing::new(derive_recovery_kek(&code)?);
    let rec_aad = aad_vault_rec_mk(user_id);
    let (rec_ct, rec_nonce) = aead_encrypt(&rec_kek, &secrets.master_key, &rec_aad)?;
    Ok((
        code,
        UpdateNotebookRecoveryRequest {
            expected_vault_version,
            recovery_wrapped_master_key_b64: Some(B64.encode(rec_ct)),
            recovery_wrapped_master_key_nonce_b64: Some(B64.encode(rec_nonce)),
        },
    ))
}

pub fn clear_recovery_update(expected_vault_version: i64) -> UpdateNotebookRecoveryRequest {
    UpdateNotebookRecoveryRequest {
        expected_vault_version,
        recovery_wrapped_master_key_b64: None,
        recovery_wrapped_master_key_nonce_b64: None,
    }
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct EncryptedNoteMaterials {
    #[zeroize(skip)]
    pub ciphertext_b64: String,
    #[zeroize(skip)]
    pub ciphertext_nonce_b64: String,
    #[zeroize(skip)]
    pub envelopes: Vec<NotebookNoteEnvelopeDto>,
    pub dek: [u8; 32],
}

impl std::fmt::Debug for EncryptedNoteMaterials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedNoteMaterials")
            .field("ciphertext_len", &self.ciphertext_b64.len())
            .field("envelopes_len", &self.envelopes.len())
            .field("dek", &"[REDACTED]")
            .finish()
    }
}

fn wrap_dek_for_recipient(
    dek: &[u8; 32],
    ctx: &NoteCryptoContext<'_>,
    recipient_user_id: Uuid,
    recipient_pub_bytes: &[u8; 32],
) -> Result<NotebookNoteEnvelopeDto, NotebookCryptoError> {
    if !is_valid_x25519_public_key(recipient_pub_bytes) {
        return Err(NotebookCryptoError::InvalidPublicKey);
    }
    let eph_secret_bytes = Zeroizing::new(fill_random::<32>()?);
    let eph_secret = StaticSecret::from(*eph_secret_bytes);
    let eph_pub = PublicKey::from(&eph_secret).to_bytes();
    let recipient_pub = PublicKey::from(*recipient_pub_bytes);
    let shared = eph_secret.diffie_hellman(&recipient_pub);
    if !shared.was_contributory() {
        return Err(NotebookCryptoError::InvalidPublicKey);
    }

    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(&eph_pub);
    salt[32..].copy_from_slice(recipient_pub_bytes);
    let hk = Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes());
    let mut wrap_key = Zeroizing::new([0u8; 32]);
    hk.expand(DEK_HKDF_INFO, wrap_key.as_mut())
        .map_err(|_| NotebookCryptoError::Kdf("dek wrap hkdf".into()))?;
    let env_aad = aad_note_envelope_v2(ctx, recipient_user_id);
    let (wrapped_dek, nonce) = aead_encrypt(&wrap_key, dek, &env_aad)?;

    Ok(NotebookNoteEnvelopeDto {
        recipient_user_id,
        ephemeral_public_key_b64: B64.encode(eph_pub),
        wrapped_dek_b64: B64.encode(wrapped_dek),
        wrapped_dek_nonce_b64: B64.encode(nonce),
        key_epoch: ctx.key_epoch,
    })
}

fn unwrap_dek_from_envelope_with_aad(
    envelope: &NotebookNoteEnvelopeDto,
    env_aad: &[u8],
    secrets: &VaultSecrets,
) -> Result<[u8; 32], NotebookCryptoError> {
    let eph_pub_bytes = decode_key32(&envelope.ephemeral_public_key_b64)?;
    if !is_valid_x25519_public_key(&eph_pub_bytes) {
        return Err(NotebookCryptoError::InvalidPublicKey);
    }
    let ct = decode_b64(&envelope.wrapped_dek_b64)?;
    let nonce = decode_nonce(&envelope.wrapped_dek_nonce_b64)?;

    let eph_pub = PublicKey::from(eph_pub_bytes);
    let my_secret = StaticSecret::from(secrets.x25519_secret);
    let shared = my_secret.diffie_hellman(&eph_pub);
    if !shared.was_contributory() {
        return Err(NotebookCryptoError::InvalidPublicKey);
    }

    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(&eph_pub_bytes);
    salt[32..].copy_from_slice(&secrets.x25519_public);
    let hk = Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes());
    let mut wrap_key = Zeroizing::new([0u8; 32]);
    hk.expand(DEK_HKDF_INFO, wrap_key.as_mut())
        .map_err(|_| NotebookCryptoError::Kdf("dek unwrap hkdf".into()))?;
    let dek_vec = Zeroizing::new(aead_decrypt(&wrap_key, &nonce, &ct, env_aad)?);
    <[u8; 32]>::try_from(dek_vec.as_slice()).map_err(|_| NotebookCryptoError::Decrypt)
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct DecryptedNoteOutcome {
    #[zeroize(skip)]
    pub payload: NotePlaintextPayload,
    pub dek: [u8; 32],
    /// `true` when the note was decrypted via the channel-to-private demotion
    /// fallback or still carries `archived_channel_id` on a `"private"` note.
    /// Callers MUST NOT reuse `dek` for subsequent private edits and MUST rotate
    /// to a fresh random DEK (`key_epoch + 1`, owner-only envelope) on save (S4-1).
    #[zeroize(skip)]
    pub needs_dek_rotation: bool,
}

impl std::fmt::Debug for DecryptedNoteOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecryptedNoteOutcome")
            .field("needs_dek_rotation", &self.needs_dek_rotation)
            .field("dek", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

pub fn generate_note_dek() -> Result<[u8; 32], NotebookCryptoError> {
    fill_random::<32>()
}

/// Encrypts a note payload with a caller-provided 256-bit DEK and wraps that
/// exact DEK individually for the owner + every valid channel recipient via
/// ephemeral `X25519` ECDH + `HKDF-SHA256` with context-bound AEAD AAD.
pub fn encrypt_note_payload_with_dek(
    payload: &NotePlaintextPayload,
    dek: [u8; 32],
    ctx: &NoteCryptoContext<'_>,
    secrets: &VaultSecrets,
    recipients: &[NotebookMemberKeyDto],
) -> Result<EncryptedNoteMaterials, NotebookCryptoError> {
    let dek = Zeroizing::new(dek);
    if ctx.key_epoch < 1 {
        return Err(NotebookCryptoError::EpochMismatch);
    }
    let json_bytes = Zeroizing::new(
        serde_json::to_vec(payload).map_err(|e| NotebookCryptoError::Encoding(e.to_string()))?,
    );
    let note_aad = aad_note_ciphertext(ctx);
    let (ct, nonce) = aead_encrypt(&dek, &json_bytes, &note_aad)?;

    let mut envelopes = Vec::with_capacity(recipients.len().max(1));
    envelopes.push(wrap_dek_for_recipient(
        &dek,
        ctx,
        ctx.owner_id,
        &secrets.x25519_public,
    )?);
    let mut seen = std::collections::HashSet::new();
    seen.insert(ctx.owner_id);
    for m in recipients {
        if m.x25519_public_key_b64.trim().is_empty() {
            continue;
        }
        if seen.insert(m.user_id) {
            let pub_bytes = decode_key32(&m.x25519_public_key_b64)?;
            // Security (S4-3): Verify that the recipient's X25519 public key
            // matches the displayed SHA-256 fingerprint before wrapping DEK.
            let expected_fp = compute_key_fingerprint(&pub_bytes);
            if m.key_fingerprint.trim() != expected_fp {
                return Err(NotebookCryptoError::InvalidPublicKey);
            }
            envelopes.push(wrap_dek_for_recipient(&dek, ctx, m.user_id, &pub_bytes)?);
        }
    }

    Ok(EncryptedNoteMaterials {
        ciphertext_b64: B64.encode(ct),
        ciphertext_nonce_b64: B64.encode(nonce),
        envelopes,
        dek: *dek,
    })
}

/// Encrypts a note payload with a fresh 256-bit per-note DEK (`XChaCha20-Poly1305`)
/// and wraps that DEK individually for the owner + every channel member via
/// ephemeral `X25519` ECDH + `HKDF-SHA256`.
pub fn encrypt_note_payload(
    payload: &NotePlaintextPayload,
    ctx: &NoteCryptoContext<'_>,
    secrets: &VaultSecrets,
    recipients: &[NotebookMemberKeyDto],
) -> Result<EncryptedNoteMaterials, NotebookCryptoError> {
    let dek = generate_note_dek()?;
    encrypt_note_payload_with_dek(payload, dek, ctx, secrets, recipients)
}

/// Re-encrypts an existing note payload using its existing DEK (for fast edits
/// without re-wrapping all channel member envelopes).
pub fn encrypt_note_with_existing_dek(
    payload: &NotePlaintextPayload,
    dek: &[u8; 32],
    ctx: &NoteCryptoContext<'_>,
) -> Result<(String, String), NotebookCryptoError> {
    if ctx.key_epoch < 1 {
        return Err(NotebookCryptoError::EpochMismatch);
    }
    let mut json_bytes =
        serde_json::to_vec(payload).map_err(|e| NotebookCryptoError::Encoding(e.to_string()))?;
    let note_aad = aad_note_ciphertext(ctx);
    let enc_res = aead_encrypt(dek, &json_bytes, &note_aad);
    json_bytes.zeroize();
    let (ct, nonce) = enc_res?;
    Ok((B64.encode(ct), B64.encode(nonce)))
}

pub fn decrypt_note_payload(
    note: &NotebookNoteDto,
    secrets: &VaultSecrets,
    current_user_id: Uuid,
) -> Result<(NotePlaintextPayload, [u8; 32]), NotebookCryptoError> {
    let out = decrypt_note_payload_checked(note, secrets, current_user_id)?;
    Ok((out.payload.clone(), out.dek))
}

pub fn decrypt_note_payload_checked(
    note: &NotebookNoteDto,
    secrets: &VaultSecrets,
    current_user_id: Uuid,
) -> Result<DecryptedNoteOutcome, NotebookCryptoError> {
    let is_v2 = match note.cipher_alg.as_str() {
        NOTEBOOK_CIPHER_ALG_V2 => true,
        NOTEBOOK_CIPHER_ALG_V1 => false,
        _ => {
            return Err(NotebookCryptoError::UnsupportedAlgorithm(
                note.cipher_alg.clone(),
            ));
        }
    };
    if note.key_epoch < 1 {
        return Err(NotebookCryptoError::EpochMismatch);
    }
    let env = note
        .envelope
        .as_ref()
        .ok_or(NotebookCryptoError::MissingEnvelope)?;
    if env.key_epoch != note.key_epoch {
        return Err(NotebookCryptoError::EpochMismatch);
    }
    if env.recipient_user_id != current_user_id {
        return Err(NotebookCryptoError::Decrypt);
    }
    let ct = decode_b64(&note.ciphertext_b64)?;
    let nonce = decode_nonce(&note.ciphertext_nonce_b64)?;
    let ctx = NoteCryptoContext::from_dto(note);
    let can_demoted_fallback = note.scope == "private"
        && note.channel_id.is_none()
        && note.owner_id == current_user_id
        && note.archived_channel_id.is_some();

    let (dek, plain, used_archived_fallback) = if is_v2 {
        let primary_env_aad = aad_note_envelope_v2(&ctx, env.recipient_user_id);
        let primary_res = unwrap_dek_from_envelope_with_aad(env, &primary_env_aad, secrets)
            .and_then(|dek_raw| {
                let dek = Zeroizing::new(dek_raw);
                let primary_aad = aad_note_ciphertext(&ctx);
                let plain = Zeroizing::new(aead_decrypt(&dek, &nonce, &ct, &primary_aad)?);
                Ok((dek, plain))
            });
        match primary_res {
            Ok((dek, plain)) => (dek, plain, false),
            Err(_err) if can_demoted_fallback => {
                // Safe owner-only fallback for v2 notes auto-demoted from a deleted
                // channel (`scope == "private"`, `channel_id == None`,
                // `archived_channel_id == Some(old_ch)`). Always flags
                // `needs_dek_rotation = true` so the old shared DEK is NEVER reused (S4-1).
                let old_ch = note.archived_channel_id.unwrap();
                let archived_ctx = NoteCryptoContext {
                    scope: "channel",
                    channel_id: Some(old_ch),
                    ..ctx
                };
                let archived_env_aad = aad_note_envelope_v2(&archived_ctx, env.recipient_user_id);
                let dek = Zeroizing::new(unwrap_dek_from_envelope_with_aad(
                    env,
                    &archived_env_aad,
                    secrets,
                )?);
                let archived_aad = aad_note_ciphertext(&archived_ctx);
                let plain = Zeroizing::new(aead_decrypt(&dek, &nonce, &ct, &archived_aad)?);
                (dek, plain, true)
            }
            Err(err) => return Err(err),
        }
    } else {
        // Legacy v1 read compatibility: envelope AAD did not bind `(scope, channel_id)`,
        // while `aad_note_ciphertext` still binds both. Any private note carrying
        // `archived_channel_id` (or decrypted via the archived fallback) forces
        // `needs_dek_rotation = true` so a spoofed demotion can never induce reuse
        // of a shared channel DEK (S4-1).
        let env_aad = aad_note_envelope_v1(&ctx, env.recipient_user_id);
        let dek = Zeroizing::new(unwrap_dek_from_envelope_with_aad(env, &env_aad, secrets)?);
        let primary_aad = aad_note_ciphertext(&ctx);
        match aead_decrypt(&dek, &nonce, &ct, &primary_aad) {
            Ok(p) => (dek, Zeroizing::new(p), false),
            Err(_err) if can_demoted_fallback => {
                let old_ch = note.archived_channel_id.unwrap();
                let archived_ctx = NoteCryptoContext {
                    scope: "channel",
                    channel_id: Some(old_ch),
                    ..ctx
                };
                let archived_aad = aad_note_ciphertext(&archived_ctx);
                let p = aead_decrypt(&dek, &nonce, &ct, &archived_aad)?;
                (dek, Zeroizing::new(p), true)
            }
            Err(err) => return Err(err),
        }
    };

    let payload = serde_json::from_slice::<NotePlaintextPayload>(&plain)
        .map_err(|e| NotebookCryptoError::Encoding(e.to_string()))?;
    let needs_dek_rotation =
        used_archived_fallback || (note.scope == "private" && note.archived_channel_id.is_some());
    Ok(DecryptedNoteOutcome {
        payload,
        dek: *dek,
        needs_dek_rotation,
    })
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct EncryptedBlobPayload {
    #[zeroize(skip)]
    pub ciphertext: Vec<u8>,
    #[zeroize(skip)]
    pub nonce_b64: String,
    #[zeroize(skip)]
    pub sha256_hex: String,
    pub dek_b64: String,
}

impl std::fmt::Debug for EncryptedBlobPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedBlobPayload")
            .field("ciphertext_len", &self.ciphertext.len())
            .field("sha256_hex", &self.sha256_hex)
            .field("dek_b64", &"[REDACTED]")
            .finish()
    }
}

pub fn generate_blob_dek() -> Result<[u8; 32], NotebookCryptoError> {
    fill_random::<32>()
}

pub fn encrypt_blob_bytes(
    plaintext: &[u8],
    dek: &[u8; 32],
    ctx: &BlobCryptoContext<'_>,
) -> Result<EncryptedBlobPayload, NotebookCryptoError> {
    let aad = aad_blob_ciphertext(ctx);
    let (ciphertext, nonce) = aead_encrypt(dek, plaintext, &aad)?;
    let digest = Sha256::digest(&ciphertext);
    let mut sha256_hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut sha256_hex, "{b:02x}");
    }
    Ok(EncryptedBlobPayload {
        ciphertext,
        nonce_b64: B64.encode(nonce),
        sha256_hex,
        dek_b64: B64.encode(dek),
    })
}

pub fn decrypt_blob_bytes(
    ciphertext: &[u8],
    nonce_b64: &str,
    dek_b64: &str,
    ctx: &BlobCryptoContext<'_>,
) -> Result<Vec<u8>, NotebookCryptoError> {
    let nonce = decode_nonce(nonce_b64)?;
    let dek = Zeroizing::new(decode_key32(dek_b64)?);
    let aad = aad_blob_ciphertext(ctx);
    aead_decrypt(&dek, &nonce, ciphertext, &aad)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedFolderMaterials {
    pub cipher_alg: String,
    pub ciphertext_b64: String,
    pub ciphertext_nonce_b64: String,
}

fn derive_folder_key(master_key: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>, NotebookCryptoError> {
    let hk = Hkdf::<Sha256>::new(None, master_key);
    let mut subkey = Zeroizing::new([0u8; 32]);
    hk.expand(FOLDER_HKDF_INFO, subkey.as_mut())
        .map_err(|_| NotebookCryptoError::Encrypt)?;
    Ok(subkey)
}

/// Encrypts a personal folder's name and mineral color using an HKDF
/// domain-separated subkey derived from the user's 256-bit Notebook Master Key,
/// with `(workspace_id, owner_id, folder_id)` bound in AAD.
pub fn encrypt_folder_payload(
    payload: &FolderPlaintextPayload,
    ctx: &FolderCryptoContext,
    secrets: &VaultSecrets,
) -> Result<EncryptedFolderMaterials, NotebookCryptoError> {
    let plain =
        Zeroizing::new(serde_json::to_vec(payload).map_err(|_| NotebookCryptoError::Encrypt)?);
    let key = derive_folder_key(&secrets.master_key)?;
    let aad = aad_folder_ciphertext(ctx);
    let (ct, nonce) = aead_encrypt(&key, &plain, &aad)?;
    Ok(EncryptedFolderMaterials {
        cipher_alg: NOTEBOOK_CIPHER_ALG.to_string(),
        ciphertext_b64: B64.encode(ct),
        ciphertext_nonce_b64: B64.encode(nonce),
    })
}

/// Decrypts a `NotebookFolderDto` in memory using the unlocked `VaultSecrets`.
pub fn decrypt_folder_payload(
    dto: &NotebookFolderDto,
    secrets: &VaultSecrets,
) -> Result<FolderPlaintextPayload, NotebookCryptoError> {
    if !matches!(
        dto.cipher_alg.as_str(),
        NOTEBOOK_CIPHER_ALG_V1 | NOTEBOOK_CIPHER_ALG_V2
    ) {
        return Err(NotebookCryptoError::UnsupportedAlgorithm(
            dto.cipher_alg.clone(),
        ));
    }
    let ct = decode_b64(&dto.ciphertext_b64)?;
    let nonce = decode_nonce(&dto.ciphertext_nonce_b64)?;
    let key = derive_folder_key(&secrets.master_key)?;
    let ctx = FolderCryptoContext::from_dto(dto);
    let aad = aad_folder_ciphertext(&ctx);
    let plain = Zeroizing::new(aead_decrypt(&key, &nonce, &ct, &aad)?);
    serde_json::from_slice(&plain).map_err(|_| NotebookCryptoError::Decrypt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook_model::NoteBlock;
    use chrono::Utc;

    fn dto_from_setup(
        user_id: Uuid,
        req: &SetupNotebookVaultRequest,
        ver: i64,
    ) -> NotebookVaultDto {
        NotebookVaultDto {
            user_id,
            kdf_algorithm: req.kdf_algorithm.clone(),
            kdf_salt_b64: req.kdf_salt_b64.clone(),
            kdf_mem_kib: req.kdf_mem_kib,
            kdf_iters: req.kdf_iters,
            kdf_parallelism: req.kdf_parallelism,
            wrapped_master_key_b64: req.wrapped_master_key_b64.clone(),
            wrapped_master_key_nonce_b64: req.wrapped_master_key_nonce_b64.clone(),
            recovery_wrapped_master_key_b64: req.recovery_wrapped_master_key_b64.clone(),
            recovery_wrapped_master_key_nonce_b64: req
                .recovery_wrapped_master_key_nonce_b64
                .clone(),
            has_recovery_code: req.recovery_wrapped_master_key_b64.is_some(),
            x25519_public_key_b64: req.x25519_public_key_b64.clone(),
            wrapped_x25519_private_key_b64: req.wrapped_x25519_private_key_b64.clone(),
            wrapped_x25519_private_key_nonce_b64: req.wrapped_x25519_private_key_nonce_b64.clone(),
            key_fingerprint: req.key_fingerprint.clone(),
            vault_version: ver,
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn passphrase_strength_accepts_memorable_cjk_sentences_and_rejects_weak() {
        assert!(!evaluate_passphrase_strength("12345678").acceptable);
        assert!(!evaluate_passphrase_strength("password123").acceptable);
        assert!(!evaluate_passphrase_strength("short").acceptable);
        let strong = evaluate_passphrase_strength("豆包是2019年冬天来我家的");
        assert!(strong.acceptable);
        assert_eq!(strong.strength, PassphraseStrength::Strong);
    }

    #[test]
    fn vault_setup_skip_recovery_unlock_rotate_and_late_recovery() {
        let uid = Uuid::new_v4();
        let pw1 = "豆包是2019年冬天来我家的";
        let (secrets, setup_req, rec_opt) =
            setup_vault(uid, pw1, false, KdfParams::TEST_FAST).expect("setup without recovery");
        assert!(rec_opt.is_none());
        assert!(setup_req.recovery_wrapped_master_key_b64.is_none());

        let mut vault_dto = dto_from_setup(uid, &setup_req, 1);
        assert!(!vault_dto.has_recovery_code);
        assert!(unlock_vault_with_password("wrong password 123", &vault_dto).is_err());
        let unlocked = unlock_vault_with_password(pw1, &vault_dto).expect("unlock with password");
        assert_eq!(unlocked.master_key, secrets.master_key);
        assert_eq!(unlocked.x25519_public, secrets.x25519_public);

        // Keychain master key reconstructs full X25519 identity keypair directly.
        let bio_unlocked = VaultSecrets::from_master_key_and_vault(secrets.master_key, &vault_dto)
            .expect("biometric keychain unlock");
        assert_eq!(bio_unlocked.x25519_secret, secrets.x25519_secret);

        // Tampered user_id / KDF params / unsupported alg MUST fail AAD or validation!
        let mut wrong_user = vault_dto.clone();
        wrong_user.user_id = Uuid::new_v4();
        assert!(unlock_vault_with_password(pw1, &wrong_user).is_err());

        let mut huge_kdf = vault_dto.clone();
        huge_kdf.kdf_mem_kib = u32::MAX;
        assert!(matches!(
            unlock_vault_with_password(pw1, &huge_kdf),
            Err(NotebookCryptoError::InvalidKdfParams(_))
        ));

        let mut bad_alg = vault_dto.clone();
        bad_alg.kdf_algorithm = "pbkdf2-sha1".into();
        assert!(matches!(
            unlock_vault_with_password(pw1, &bad_alg),
            Err(NotebookCryptoError::UnsupportedAlgorithm(_))
        ));

        // Rotate password without changing master_key or notes!
        let pw2 = "我家猫叫豆包今年七岁了";
        let rot = rotate_vault_password(uid, pw2, &secrets, 1, KdfParams::TEST_FAST).unwrap();
        vault_dto.kdf_salt_b64 = rot.kdf_salt_b64;
        vault_dto.wrapped_master_key_b64 = rot.wrapped_master_key_b64;
        vault_dto.wrapped_master_key_nonce_b64 = rot.wrapped_master_key_nonce_b64;
        vault_dto.vault_version = 2;
        assert!(unlock_vault_with_password(pw1, &vault_dto).is_err());
        let unlocked2 = unlock_vault_with_password(pw2, &vault_dto).unwrap();
        assert_eq!(unlocked2.master_key, secrets.master_key);

        // Generate optional recovery code later from security settings.
        let (code, rec_upd) = generate_recovery_update(uid, &secrets, 2).unwrap();
        vault_dto.recovery_wrapped_master_key_b64 = rec_upd.recovery_wrapped_master_key_b64;
        vault_dto.recovery_wrapped_master_key_nonce_b64 =
            rec_upd.recovery_wrapped_master_key_nonce_b64;
        vault_dto.has_recovery_code = true;
        let rec_unlocked = unlock_vault_with_recovery_code(&code, &vault_dto).unwrap();
        assert_eq!(rec_unlocked.master_key, secrets.master_key);
    }

    #[test]
    fn multi_member_x25519_note_and_image_blob_roundtrip_aad_and_low_order_rejection() {
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let note_id = Uuid::new_v4();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let (alice_sec, _, _) = setup_vault(
            alice,
            "AliceMemorablePass2026!",
            false,
            KdfParams::TEST_FAST,
        )
        .unwrap();
        let (bob_sec, _, _) =
            setup_vault(bob, "BobMemorablePass2026!", false, KdfParams::TEST_FAST).unwrap();

        let payload = NotePlaintextPayload {
            title: "Quiet Precision v5.0 走查纪要".to_string(),
            tags: vec!["#设计规范".to_string()],
            blocks: vec![NoteBlock::Todo {
                id: "t1".into(),
                done: false,
                text: "Verify 240Hz E2EE image decryption".into(),
            }],
        };

        let ctx = NoteCryptoContext {
            workspace_id: ws,
            note_id,
            owner_id: alice,
            scope: "channel",
            channel_id: Some(ch),
            key_epoch: 1,
            is_locked: true,
        };

        // Low-order (all-zero) X25519 public key MUST be rejected during wrapping!
        let bad_member = NotebookMemberKeyDto {
            user_id: bob,
            display_name: "Evil".into(),
            x25519_public_key_b64: B64.encode([0u8; 32]),
            key_fingerprint: "0000".into(),
        };
        assert!(matches!(
            encrypt_note_payload(&payload, &ctx, &alice_sec, &[bad_member]),
            Err(NotebookCryptoError::InvalidPublicKey)
        ));
        assert!(!is_valid_x25519_public_key(&[0u8; 32]));
        assert!(is_valid_x25519_public_key(&alice_sec.x25519_public));

        let members = vec![
            alice_sec.self_member_key(alice, "Alice".into()),
            bob_sec.self_member_key(bob, "Bob".into()),
        ];
        let enc = encrypt_note_payload(&payload, &ctx, &alice_sec, &members).unwrap();
        assert_eq!(enc.envelopes.len(), 2);
        // Debug formatting MUST redact DEK
        assert!(format!("{enc:?}").contains("[REDACTED]"));

        let bob_env = enc
            .envelopes
            .iter()
            .find(|e| e.recipient_user_id == bob)
            .cloned()
            .unwrap();
        let note_dto = NotebookNoteDto {
            id: note_id,
            workspace_id: ws,
            owner_id: alice,
            scope: "channel".into(),
            channel_id: Some(ch),
            archived_channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: true,
            key_epoch: 1,
            cipher_alg: NOTEBOOK_CIPHER_ALG.into(),
            ciphertext_b64: enc.ciphertext_b64.clone(),
            ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
            content_size_bytes: enc.ciphertext_b64.len() as i64,
            version: 1,
            trashed_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            envelope: Some(bob_env),
            member_count: 2,
        };

        // Bob decrypts Alice's shared channel note cleanly.
        let (dec_payload, _) = decrypt_note_payload(&note_dto, &bob_sec, bob).unwrap();
        assert_eq!(dec_payload, payload);

        // Tampering ANY AAD-bound metadata MUST fail decryption!
        let mut flipped_lock = note_dto.clone();
        flipped_lock.is_locked = false;
        assert!(decrypt_note_payload(&flipped_lock, &bob_sec, bob).is_err());

        let mut swapped_ch = note_dto.clone();
        swapped_ch.channel_id = Some(Uuid::new_v4());
        assert!(decrypt_note_payload(&swapped_ch, &bob_sec, bob).is_err());

        let mut swapped_note_id = note_dto.clone();
        swapped_note_id.id = Uuid::new_v4();
        assert!(decrypt_note_payload(&swapped_note_id, &bob_sec, bob).is_err());

        let mut swapped_ws = note_dto.clone();
        swapped_ws.workspace_id = Uuid::new_v4();
        assert!(decrypt_note_payload(&swapped_ws, &bob_sec, bob).is_err());

        let mut epoch_mismatch = note_dto.clone();
        epoch_mismatch.key_epoch = 2;
        assert!(matches!(
            decrypt_note_payload(&epoch_mismatch, &bob_sec, bob),
            Err(NotebookCryptoError::EpochMismatch)
        ));

        // Low-order ephemeral key in envelope MUST fail during unwrap!
        let mut low_order_env = note_dto.clone();
        low_order_env
            .envelope
            .as_mut()
            .unwrap()
            .ephemeral_public_key_b64 = B64.encode([0u8; 32]);
        assert!(matches!(
            decrypt_note_payload(&low_order_env, &bob_sec, bob),
            Err(NotebookCryptoError::InvalidPublicKey)
        ));

        // Channel deletion demotes note to owner's private scope with archived_channel_id:
        // Owner can still decrypt, while Bob (non-owner) cannot.
        let alice_env = enc
            .envelopes
            .iter()
            .find(|e| e.recipient_user_id == alice)
            .cloned()
            .unwrap();
        let mut demoted = note_dto.clone();
        demoted.scope = "private".into();
        demoted.channel_id = None;
        demoted.archived_channel_id = Some(ch);
        demoted.envelope = Some(alice_env);
        assert_eq!(
            decrypt_note_payload(&demoted, &alice_sec, alice).unwrap().0,
            payload
        );

        // Encrypted image blob roundtrip + AAD binding
        let blob_id = Uuid::new_v4();
        let bctx = BlobCryptoContext {
            workspace_id: ws,
            note_id,
            blob_id,
            kind: "original",
        };
        let img_dek = generate_blob_dek().unwrap();
        let img_bytes = b"\x89PNG\r\n\x1a\nFAKE_ENCRYPTED_PNG_BYTES";
        let blob = encrypt_blob_bytes(img_bytes, &img_dek, &bctx).unwrap();
        assert_ne!(blob.ciphertext, img_bytes);
        assert!(format!("{blob:?}").contains("[REDACTED]"));
        let plain =
            decrypt_blob_bytes(&blob.ciphertext, &blob.nonce_b64, &blob.dek_b64, &bctx).unwrap();
        assert_eq!(plain, img_bytes);
        // Swapping blob kind or note_id fails AAD!
        let wrong_bctx = BlobCryptoContext {
            kind: "thumbnail",
            ..bctx
        };
        assert!(
            decrypt_blob_bytes(
                &blob.ciphertext,
                &blob.nonce_b64,
                &blob.dek_b64,
                &wrong_bctx
            )
            .is_err()
        );
    }

    #[test]
    fn folder_payload_e2ee_roundtrip_rejects_wrong_key_aad_swap_and_tampering() {
        use crate::notebook_model::NotebookFolderColor;
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let ws = Uuid::new_v4();
        let fid = Uuid::new_v4();
        let (alice_sec, _, _) =
            setup_vault(alice, "AliceFolderPass2026!", false, KdfParams::TEST_FAST).unwrap();
        let (bob_sec, _, _) =
            setup_vault(bob, "BobFolderPass2026!", false, KdfParams::TEST_FAST).unwrap();
        let plain = FolderPlaintextPayload {
            name: "Q4 安全审计".to_string(),
            color: NotebookFolderColor::Emerald,
        };
        let fctx = FolderCryptoContext {
            workspace_id: ws,
            owner_id: alice,
            folder_id: fid,
        };
        let enc = encrypt_folder_payload(&plain, &fctx, &alice_sec).expect("encrypt folder");
        assert!(!enc.ciphertext_b64.contains("安全审计"));
        let dto = NotebookFolderDto {
            id: fid,
            workspace_id: ws,
            owner_id: alice,
            parent_folder_id: None,
            sort_order: 0,
            cipher_alg: enc.cipher_alg,
            ciphertext_b64: enc.ciphertext_b64.clone(),
            ciphertext_nonce_b64: enc.ciphertext_nonce_b64,
            version: 1,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let dec = decrypt_folder_payload(&dto, &alice_sec).expect("decrypt folder");
        assert_eq!(dec, plain);
        assert!(decrypt_folder_payload(&dto, &bob_sec).is_err());

        // Swapping folder_id or workspace_id MUST fail AAD!
        let mut swapped_id = dto.clone();
        swapped_id.id = Uuid::new_v4();
        assert!(decrypt_folder_payload(&swapped_id, &alice_sec).is_err());

        let mut tampered = dto.clone();
        let mut raw = B64.decode(&tampered.ciphertext_b64).unwrap();
        raw[0] ^= 0xFF;
        tampered.ciphertext_b64 = B64.encode(raw);
        assert!(decrypt_folder_payload(&tampered, &alice_sec).is_err());
    }

    #[test]
    fn resumable_argon2id_stepper_matches_reference_crate_bit_for_bit() {
        let cases = [
            (
                "correct-horse-battery-staple",
                [0x11u8; 16].as_slice(),
                KdfParams::TEST_FAST,
                64usize,
            ),
            (
                "中文密码测试-2026!@#",
                [0x22u8; 24].as_slice(),
                KdfParams {
                    mem_kib: 4_096,
                    iters: 3,
                    parallelism: 1,
                },
                17usize,
            ),
            (
                "multi-lane-p2-check",
                [0x33u8; 16].as_slice(),
                KdfParams {
                    mem_kib: 4_096,
                    iters: 2,
                    parallelism: 2,
                },
                131usize,
            ),
            (
                "multi-lane-p4-check",
                [0x44u8; 32].as_slice(),
                KdfParams {
                    mem_kib: 4_096,
                    iters: 2,
                    parallelism: 4,
                },
                19usize,
            ),
            (
                "wasm-default-profile-parity",
                [0x55u8; 16].as_slice(),
                KdfParams::WASM_DEFAULT,
                256usize,
            ),
        ];

        for (pw, salt, params, step_size) in cases {
            let expected = derive_password_kek(pw, salt, params).expect("reference argon2id");
            let mut stepper = Argon2idStepper::new(pw, salt, params).expect("stepper init");
            let mut slices = 0usize;
            while !stepper.step(step_size) {
                slices += 1;
            }
            assert!(slices > 1, "stepper must yield across multiple slices");
            let actual = stepper.finish();
            assert_eq!(
                actual, expected,
                "Argon2idStepper must match reference argon2 crate bit-for-bit for {params:?}"
            );
        }
    }

    #[test]
    fn s4_1_v2_envelope_binds_scope_and_flags_demoted_rotation_and_keeps_v1_compat() {
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let note_id = Uuid::new_v4();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let (alice_sec, _, _) =
            setup_vault(alice, "AliceV2Envelope2026!", false, KdfParams::TEST_FAST).unwrap();
        let (bob_sec, _, _) =
            setup_vault(bob, "BobV2Envelope2026!", false, KdfParams::TEST_FAST).unwrap();

        let payload = NotePlaintextPayload {
            title: "Shared Channel Secret".into(),
            tags: vec![],
            blocks: vec![NoteBlock::Paragraph {
                id: "p1".into(),
                text: "v2 scope-bound envelope".into(),
            }],
        };
        let ctx = NoteCryptoContext {
            workspace_id: ws,
            note_id,
            owner_id: alice,
            scope: "channel",
            channel_id: Some(ch),
            key_epoch: 1,
            is_locked: false,
        };
        let members = vec![
            alice_sec.self_member_key(alice, "Alice".into()),
            bob_sec.self_member_key(bob, "Bob".into()),
        ];
        let enc = encrypt_note_payload(&payload, &ctx, &alice_sec, &members).unwrap();
        let alice_env = enc
            .envelopes
            .iter()
            .find(|e| e.recipient_user_id == alice)
            .cloned()
            .unwrap();
        let bob_env = enc
            .envelopes
            .iter()
            .find(|e| e.recipient_user_id == bob)
            .cloned()
            .unwrap();

        let channel_dto = NotebookNoteDto {
            id: note_id,
            workspace_id: ws,
            owner_id: alice,
            scope: "channel".into(),
            channel_id: Some(ch),
            archived_channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: NOTEBOOK_CIPHER_ALG_V2.into(),
            ciphertext_b64: enc.ciphertext_b64.clone(),
            ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
            content_size_bytes: enc.ciphertext_b64.len() as i64,
            version: 1,
            trashed_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            envelope: Some(alice_env.clone()),
            member_count: 2,
        };
        let ok = decrypt_note_payload_checked(&channel_dto, &alice_sec, alice).unwrap();
        assert!(!ok.needs_dek_rotation);

        // Spoofing channel -> private WITHOUT archived_channel_id fails v2 envelope AAD!
        let mut spoofed_private = channel_dto.clone();
        spoofed_private.scope = "private".into();
        spoofed_private.channel_id = None;
        assert!(decrypt_note_payload_checked(&spoofed_private, &alice_sec, alice).is_err());

        // Demoted channel note (`archived_channel_id = Some(ch)`) decrypts for owner
        // and MUST force `needs_dek_rotation = true`; non-owner Bob cannot decrypt it.
        let mut demoted = spoofed_private.clone();
        demoted.archived_channel_id = Some(ch);
        let demoted_out = decrypt_note_payload_checked(&demoted, &alice_sec, alice).unwrap();
        assert_eq!(demoted_out.payload, payload);
        assert!(demoted_out.needs_dek_rotation);

        let mut demoted_bob = demoted.clone();
        demoted_bob.envelope = Some(bob_env);
        assert!(decrypt_note_payload_checked(&demoted_bob, &bob_sec, bob).is_err());

        // Legacy v1 compatibility: v1 envelope (without scope in envelope AAD) still
        // decrypts cleanly for legitimate v1 channel & demoted notes, while flagging
        // `needs_dek_rotation = true` whenever `scope == "private"` has `archived_channel_id`.
        let v1_dek = generate_note_dek().unwrap();
        let eph_sec_bytes = fill_random::<32>().unwrap();
        let eph_sec = StaticSecret::from(eph_sec_bytes);
        let eph_pub = PublicKey::from(&eph_sec).to_bytes();
        let shared = eph_sec.diffie_hellman(&PublicKey::from(alice_sec.x25519_public));
        let mut salt = [0u8; 64];
        salt[..32].copy_from_slice(&eph_pub);
        salt[32..].copy_from_slice(&alice_sec.x25519_public);
        let hk = Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes());
        let mut wrap_key = [0u8; 32];
        hk.expand(DEK_HKDF_INFO, &mut wrap_key).unwrap();
        let v1_env_aad = aad_note_envelope_v1(&ctx, alice);
        let (wrapped_v1, nonce_v1) = aead_encrypt(&wrap_key, &v1_dek, &v1_env_aad).unwrap();
        let (ct_v1, ct_nonce_v1) = encrypt_note_with_existing_dek(&payload, &v1_dek, &ctx).unwrap();
        let v1_demoted = NotebookNoteDto {
            cipher_alg: NOTEBOOK_CIPHER_ALG_V1.into(),
            scope: "private".into(),
            channel_id: None,
            archived_channel_id: Some(ch),
            ciphertext_b64: ct_v1,
            ciphertext_nonce_b64: ct_nonce_v1,
            envelope: Some(NotebookNoteEnvelopeDto {
                recipient_user_id: alice,
                ephemeral_public_key_b64: B64.encode(eph_pub),
                wrapped_dek_b64: B64.encode(wrapped_v1),
                wrapped_dek_nonce_b64: B64.encode(nonce_v1),
                key_epoch: 1,
            }),
            ..channel_dto
        };
        let v1_out = decrypt_note_payload_checked(&v1_demoted, &alice_sec, alice).unwrap();
        assert_eq!(v1_out.payload, payload);
        assert!(v1_out.needs_dek_rotation);
    }

    #[test]
    fn s4_3_encrypt_note_rejects_mismatched_or_empty_recipient_fingerprint() {
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let note_id = Uuid::new_v4();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let (alice_sec, _, _) =
            setup_vault(alice, "AliceFpCheck2026!", false, KdfParams::TEST_FAST).unwrap();
        let (bob_sec, _, _) =
            setup_vault(bob, "BobFpCheck2026!", false, KdfParams::TEST_FAST).unwrap();
        let payload = NotePlaintextPayload::default();
        let ctx = NoteCryptoContext {
            workspace_id: ws,
            note_id,
            owner_id: alice,
            scope: "channel",
            channel_id: Some(ch),
            key_epoch: 1,
            is_locked: false,
        };

        let mut wrong_fp = bob_sec.self_member_key(bob, "Bob".into());
        wrong_fp.key_fingerprint = "DEAD · BEEF · 0000 · 1111".into();
        assert!(matches!(
            encrypt_note_payload(&payload, &ctx, &alice_sec, &[wrong_fp]),
            Err(NotebookCryptoError::InvalidPublicKey)
        ));

        let mut empty_fp = bob_sec.self_member_key(bob, "Bob".into());
        empty_fp.key_fingerprint.clear();
        assert!(matches!(
            encrypt_note_payload(&payload, &ctx, &alice_sec, &[empty_fp]),
            Err(NotebookCryptoError::InvalidPublicKey)
        ));
    }

    #[test]
    fn s4_4_kdf_unified_bounds_production_floor_and_non_downgrade_rotation() {
        assert_eq!(MAX_KDF_MEM_KIB, 262_144);
        assert!(KdfParams::TEST_FAST.validate().is_ok());
        assert!(matches!(
            KdfParams::TEST_FAST.validate_production(),
            Err(NotebookCryptoError::InvalidKdfParams(_))
        ));
        assert!(KdfParams::WASM_DEFAULT.validate_production().is_ok());
        assert!(KdfParams::NATIVE_DEFAULT.validate_production().is_ok());
        assert!(
            (KdfParams {
                mem_kib: 262_144,
                iters: 3,
                parallelism: 1,
            })
            .validate_production()
            .is_ok()
        );

        // Rotating a Desktop-created vault on Web must NOT downgrade KDF cost!
        let rotated_on_web =
            KdfParams::for_password_rotation(KdfParams::NATIVE_DEFAULT, KdfParams::WASM_DEFAULT);
        assert_eq!(rotated_on_web.mem_kib, KdfParams::NATIVE_DEFAULT.mem_kib);
        assert_eq!(rotated_on_web.iters, KdfParams::NATIVE_DEFAULT.iters);

        // Rotating a Web-created vault on Desktop upgrades to Desktop default!
        let rotated_on_desktop =
            KdfParams::for_password_rotation(KdfParams::WASM_DEFAULT, KdfParams::NATIVE_DEFAULT);
        assert_eq!(
            rotated_on_desktop.mem_kib,
            KdfParams::NATIVE_DEFAULT.mem_kib
        );
        assert_eq!(rotated_on_desktop.iters, KdfParams::NATIVE_DEFAULT.iters);
    }
}
