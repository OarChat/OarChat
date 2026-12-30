//! Client-side Ed25519 device signing & X25519 + ChaCha20-Poly1305 E2EE payload encryption
//! for OarChat Pilot Zero-Trust command approvals and blind relay streaming.
//!
//! Runs identically across macOS, Windows, Linux, iOS, Android, and WebAssembly (`wasm32`).
//! Wire format is byte-for-byte compatible with `oarchat-runner`'s `ring` + `x25519-dalek`
//! implementation (`HKDF-SHA256` salt `"oarchat.pilot.e2ee.v1"`, info `pilot_workspace_id`,
//! `ChaCha20-Poly1305` with AAD = `pilot_workspace_id`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hkdf::Hkdf;
use oarchat_protocol::{
    PilotPermissionRequestDto, PilotSignedApprovalDto, pilot_approval_signing_bytes,
};
use sha2::Sha256;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroize;

pub const PILOT_E2EE_HKDF_SALT: &[u8] = b"oarchat.pilot.e2ee.v1";
const PILOT_ED25519_DERIVE_INFO: &[u8] = b"oarchat.pilot.device.ed25519.v1";
const PILOT_X25519_DERIVE_INFO: &[u8] = b"oarchat.pilot.device.x25519.v1";

/// Generates a fresh 32-byte CSPRNG master seed suitable for OS Keychain persistence.
pub fn generate_pilot_master_seed() -> [u8; 32] {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).expect("OS CSPRNG unavailable");
    seed
}

pub struct PilotDeviceIdentity {
    signing_key: SigningKey,
    x25519_secret: X25519StaticSecret,
}

impl PilotDeviceIdentity {
    /// Deterministically derives both Ed25519 (signing) and X25519 (ECDH) keys from a
    /// single 32-byte Keychain-persisted master device seed via HKDF-SHA256.
    pub fn from_master_seed(mut master_seed: [u8; 32]) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(PILOT_E2EE_HKDF_SALT), &master_seed);
        let mut ed_seed = [0u8; 32];
        let mut x_seed = [0u8; 32];
        hk.expand(PILOT_ED25519_DERIVE_INFO, &mut ed_seed)
            .expect("valid HKDF output len");
        hk.expand(PILOT_X25519_DERIVE_INFO, &mut x_seed)
            .expect("valid HKDF output len");
        master_seed.zeroize();

        let signing_key = SigningKey::from_bytes(&ed_seed);
        let x25519_secret = X25519StaticSecret::from(x_seed);
        ed_seed.zeroize();
        x_seed.zeroize();

        Self {
            signing_key,
            x25519_secret,
        }
    }

    /// Generates a fresh CSPRNG Ed25519 + X25519 device identity using `getrandom`.
    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).expect("OS CSPRNG unavailable");
        Self::from_master_seed(seed)
    }

    /// Standard Base64 encoding of the 32-byte raw Ed25519 public key.
    pub fn pubkey_b64(&self) -> String {
        B64.encode(self.signing_key.verifying_key().to_bytes())
    }

    /// Standard Base64 encoding of the 32-byte raw X25519 public key.
    pub fn x25519_pubkey_b64(&self) -> String {
        let pub_key = X25519PublicKey::from(&self.x25519_secret);
        B64.encode(pub_key.as_bytes())
    }

    /// Derives a bidirectional E2EE ChaCha20-Poly1305 channel scoped to `pilot_workspace_id`
    /// with a connected `oarchat-runner` advertising `peer_x25519_pubkey_b64`.
    pub fn derive_e2ee_channel(
        &self,
        peer_x25519_pubkey_b64: &str,
        pilot_workspace_id: &str,
    ) -> Result<PilotE2eeChannel, String> {
        let peer_raw = B64
            .decode(peer_x25519_pubkey_b64.trim())
            .map_err(|e| format!("invalid peer X25519 base64: {e}"))?;
        let peer_arr: [u8; 32] = peer_raw
            .try_into()
            .map_err(|_| "peer X25519 public key must be 32 bytes".to_string())?;
        let peer_pub = X25519PublicKey::from(peer_arr);
        let shared = self.x25519_secret.diffie_hellman(&peer_pub);

        let hk = Hkdf::<Sha256>::new(Some(PILOT_E2EE_HKDF_SALT), shared.as_bytes());
        let mut aead_key = [0u8; 32];
        hk.expand(pilot_workspace_id.as_bytes(), &mut aead_key)
            .map_err(|_| "HKDF expand failed".to_string())?;
        let cipher = ChaCha20Poly1305::new((&aead_key).into());
        aead_key.zeroize();

        Ok(PilotE2eeChannel {
            pilot_workspace_id: pilot_workspace_id.to_string(),
            cipher,
        })
    }

    /// Signs a pending Pilot permission request with this device's Ed25519 private key.
    pub fn sign_approval(
        &self,
        device_id: &str,
        perm: &PilotPermissionRequestDto,
        decision: &str,
    ) -> PilotSignedApprovalDto {
        let expires_at_unix = perm.expires_at.timestamp();
        let payload = pilot_approval_signing_bytes(
            &perm.id,
            decision,
            &perm.command_sha256,
            &perm.cwd,
            &perm.nonce,
            expires_at_unix,
        );
        let sig: Signature = self.signing_key.sign(&payload);
        PilotSignedApprovalDto {
            permission_id: perm.id.clone(),
            decision: decision.to_string(),
            command_sha256: perm.command_sha256.clone(),
            cwd: perm.cwd.clone(),
            nonce: perm.nonce.clone(),
            expires_at_unix,
            signer_device_id: device_id.to_string(),
            signer_pubkey_b64: self.pubkey_b64(),
            signature_b64: B64.encode(sig.to_bytes()),
        }
    }

    /// Verifies a signed approval against its embedded Ed25519 public key and canonical payload.
    pub fn verify_approval(approval: &PilotSignedApprovalDto) -> bool {
        let Ok(pk_bytes) = B64.decode(approval.signer_pubkey_b64.trim()) else {
            return false;
        };
        let Ok(pk_arr): Result<[u8; 32], _> = pk_bytes.try_into() else {
            return false;
        };
        let Ok(vk) = VerifyingKey::from_bytes(&pk_arr) else {
            return false;
        };
        let Ok(sig_bytes) = B64.decode(approval.signature_b64.trim()) else {
            return false;
        };
        let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.try_into() else {
            return false;
        };
        let sig = Signature::from_bytes(&sig_arr);
        vk.verify(&approval.signing_bytes(), &sig).is_ok()
    }
}

/// Workspace-scoped ChaCha20-Poly1305 channel for blind E2EE relay frames (`kind = "e2ee_frame"`).
pub struct PilotE2eeChannel {
    pilot_workspace_id: String,
    cipher: ChaCha20Poly1305,
}

impl PilotE2eeChannel {
    /// Encrypts an arbitrary JSON payload with a fresh CSPRNG 12-byte nonce and
    /// AAD bound to `pilot_workspace_id`, returning `(ciphertext_b64, nonce_b64)`.
    pub fn encrypt_json(&self, value: &serde_json::Value) -> Result<(String, String), String> {
        let plaintext = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        let mut nonce_bytes = [0u8; 12];
        getrandom::getrandom(&mut nonce_bytes).map_err(|e| e.to_string())?;
        let ct = self
            .cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &plaintext,
                    aad: self.pilot_workspace_id.as_bytes(),
                },
            )
            .map_err(|_| "ChaCha20-Poly1305 encryption failed".to_string())?;
        Ok((B64.encode(ct), B64.encode(nonce_bytes)))
    }

    /// Decrypts a blind E2EE relay frame payload verifying AAD == `pilot_workspace_id`.
    pub fn decrypt_json(
        &self,
        ciphertext_b64: &str,
        nonce_b64: &str,
    ) -> Result<serde_json::Value, String> {
        let ct = B64
            .decode(ciphertext_b64.trim())
            .map_err(|e| format!("invalid ciphertext_b64: {e}"))?;
        let nonce_raw = B64
            .decode(nonce_b64.trim())
            .map_err(|e| format!("invalid nonce_b64: {e}"))?;
        let nonce_arr: [u8; 12] = nonce_raw
            .try_into()
            .map_err(|_| "nonce must be 12 bytes".to_string())?;
        let pt = self
            .cipher
            .decrypt(
                Nonce::from_slice(&nonce_arr),
                Payload {
                    msg: &ct,
                    aad: self.pilot_workspace_id.as_bytes(),
                },
            )
            .map_err(|_| "ChaCha20-Poly1305 decryption failed (auth tag mismatch)".to_string())?;
        serde_json::from_slice(&pt).map_err(|e| format!("invalid decrypted JSON: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use serde_json::json;

    #[test]
    fn ed25519_client_signature_verifies_and_detects_tampering() {
        let identity = PilotDeviceIdentity::from_master_seed([7u8; 32]);
        let perm = PilotPermissionRequestDto {
            id: "perm_1".into(),
            pilot_workspace_id: "pws_1".into(),
            agent_id: None,
            tool_name: "Shell".into(),
            command_preview: "git push -u origin feat/pilot".into(),
            command_sha256: "abc123deadbeef".into(),
            cwd: "/repos/oarchat".into(),
            risk_level: "high".into(),
            status: "pending".into(),
            nonce: "nonce-1".into(),
            expires_at: Utc::now() + Duration::minutes(10),
            created_at: Utc::now(),
            resolved_at: None,
            resolved_by_device: None,
        };

        let mut signed = identity.sign_approval("pdev-mbp", &perm, "allow");
        assert!(PilotDeviceIdentity::verify_approval(&signed));

        // Deterministic master seed reproduces identical pubkeys across app restarts
        let reloaded = PilotDeviceIdentity::from_master_seed([7u8; 32]);
        assert_eq!(reloaded.pubkey_b64(), identity.pubkey_b64());
        assert_eq!(reloaded.x25519_pubkey_b64(), identity.x25519_pubkey_b64());

        signed.command_sha256 = "tampered".into();
        assert!(!PilotDeviceIdentity::verify_approval(&signed));
    }

    #[test]
    fn x25519_chacha20_e2ee_channel_roundtrips_and_enforces_workspace_aad() {
        let client = PilotDeviceIdentity::from_master_seed([11u8; 32]);
        let runner = PilotDeviceIdentity::from_master_seed([22u8; 32]);

        let ch_client = client
            .derive_e2ee_channel(&runner.x25519_pubkey_b64(), "pws_e2ee_1")
            .unwrap();
        let ch_runner = runner
            .derive_e2ee_channel(&client.x25519_pubkey_b64(), "pws_e2ee_1")
            .unwrap();
        let ch_wrong_ws = runner
            .derive_e2ee_channel(&client.x25519_pubkey_b64(), "pws_other")
            .unwrap();

        let payload = json!({
            "inner_kind": "assistant_delta",
            "content": "secret diff plaintext never visible to relay"
        });
        let (ct, nonce) = ch_client.encrypt_json(&payload).unwrap();
        assert!(!ct.contains("secret"));

        let decrypted = ch_runner.decrypt_json(&ct, &nonce).unwrap();
        assert_eq!(decrypted, payload);

        // Cross-workspace replay MUST fail AAD + HKDF separation
        assert!(ch_wrong_ws.decrypt_json(&ct, &nonce).is_err());
    }
}
