use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::Utc;
use oarchat_protocol::{PilotSignedApprovalDto, pilot_approval_signing_bytes};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};

pub const PILOT_E2EE_HKDF_SALT: &[u8] = b"oarchat.pilot.e2ee.v1";

struct RawKey32;
impl KeyType for RawKey32 {
    fn len(&self) -> usize {
        32
    }
}

/// Computes lowercase hex SHA-256 of an arbitrary command/payload string.
pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

/// Runner-side X25519 static identity used to establish workspace-scoped ChaCha20-Poly1305
/// E2EE channels (`kind = "e2ee_frame"`) with paired Desktop/Mobile OarChat clients.
/// Wire-identical to `oarchat-core`'s `PilotDeviceIdentity` + `PilotE2eeChannel`.
pub struct RunnerE2eeIdentity {
    secret: X25519StaticSecret,
    rng: SystemRandom,
}

impl RunnerE2eeIdentity {
    pub fn generate() -> Result<Self> {
        let rng = SystemRandom::new();
        let mut seed = [0u8; 32];
        rng.fill(&mut seed)
            .map_err(|_| anyhow!("CSPRNG failed generating X25519 seed"))?;
        Ok(Self {
            secret: X25519StaticSecret::from(seed),
            rng,
        })
    }

    pub fn from_secret_bytes(seed: [u8; 32]) -> Self {
        Self {
            secret: X25519StaticSecret::from(seed),
            rng: SystemRandom::new(),
        }
    }

    /// Loads a persisted 32-byte X25519 secret key from `path` (or creates one with
    /// mode `0600` on Unix) so the runner keeps a stable E2EE identity across daemon restarts.
    pub fn load_or_create(path: &std::path::Path) -> Result<Self> {
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(bytes) = B64.decode(raw.trim())
            && let Ok(arr) = <[u8; 32]>::try_from(bytes)
        {
            return Ok(Self::from_secret_bytes(arr));
        }

        let rng = SystemRandom::new();
        let mut seed = [0u8; 32];
        rng.fill(&mut seed)
            .map_err(|_| anyhow!("CSPRNG failed generating X25519 seed"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let encoded = B64.encode(seed);
        let tmp = path.with_extension("key.tmp");
        std::fs::write(&tmp, encoded.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, path)?;
        Ok(Self {
            secret: X25519StaticSecret::from(seed),
            rng,
        })
    }

    pub fn pubkey_b64(&self) -> String {
        let pk = X25519PublicKey::from(&self.secret);
        B64.encode(pk.as_bytes())
    }

    pub fn derive_channel(
        &self,
        peer_x25519_pubkey_b64: &str,
        pilot_workspace_id: &str,
    ) -> Result<RunnerE2eeChannel> {
        let raw = B64
            .decode(peer_x25519_pubkey_b64.trim())
            .map_err(|e| anyhow!("invalid peer X25519 pubkey base64: {e}"))?;
        let arr: [u8; 32] = raw
            .try_into()
            .map_err(|_| anyhow!("peer X25519 public key must be 32 bytes"))?;
        let peer_pub = X25519PublicKey::from(arr);
        let shared = self.secret.diffie_hellman(&peer_pub);

        let salt = Salt::new(HKDF_SHA256, PILOT_E2EE_HKDF_SALT);
        let prk = salt.extract(shared.as_bytes());
        let info = [pilot_workspace_id.as_bytes()];
        let okm = prk
            .expand(&info, RawKey32)
            .map_err(|_| anyhow!("HKDF expand failed"))?;
        let mut key_bytes = [0u8; 32];
        okm.fill(&mut key_bytes)
            .map_err(|_| anyhow!("HKDF fill failed"))?;
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, &key_bytes)
            .map_err(|_| anyhow!("ChaCha20-Poly1305 key init failed"))?;
        Ok(RunnerE2eeChannel {
            pilot_workspace_id: pilot_workspace_id.to_string(),
            key: LessSafeKey::new(unbound),
            rng: self.rng.clone(),
        })
    }
}

pub struct RunnerE2eeChannel {
    pilot_workspace_id: String,
    key: LessSafeKey,
    rng: SystemRandom,
}

impl RunnerE2eeChannel {
    pub fn encrypt_json(&self, value: &serde_json::Value) -> Result<(String, String)> {
        let mut in_out = serde_json::to_vec(value)?;
        let mut nonce_bytes = [0u8; 12];
        self.rng
            .fill(&mut nonce_bytes)
            .map_err(|_| anyhow!("CSPRNG failed generating nonce"))?;
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);
        self.key
            .seal_in_place_append_tag(
                nonce,
                Aad::from(self.pilot_workspace_id.as_bytes()),
                &mut in_out,
            )
            .map_err(|_| anyhow!("ChaCha20-Poly1305 seal failed"))?;
        Ok((B64.encode(in_out), B64.encode(nonce_bytes)))
    }

    pub fn decrypt_json(&self, ciphertext_b64: &str, nonce_b64: &str) -> Result<serde_json::Value> {
        let mut buf = B64
            .decode(ciphertext_b64.trim())
            .map_err(|e| anyhow!("invalid ciphertext_b64: {e}"))?;
        let nonce_raw = B64
            .decode(nonce_b64.trim())
            .map_err(|e| anyhow!("invalid nonce_b64: {e}"))?;
        let nonce_arr: [u8; 12] = nonce_raw
            .try_into()
            .map_err(|_| anyhow!("nonce must be 12 bytes"))?;
        let nonce = Nonce::assume_unique_for_key(nonce_arr);
        let pt = self
            .key
            .open_in_place(
                nonce,
                Aad::from(self.pilot_workspace_id.as_bytes()),
                &mut buf,
            )
            .map_err(|_| anyhow!("ChaCha20-Poly1305 auth tag verification failed"))?;
        let val = serde_json::from_slice(pt)?;
        Ok(val)
    }
}

/// Device-side Ed25519 signer (used by tests and local trusted tools).
pub struct DeviceApprovalSigner {
    pub device_id: String,
    keypair: Ed25519KeyPair,
}

impl DeviceApprovalSigner {
    pub fn generate(device_id: impl Into<String>) -> Result<Self> {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| anyhow!("failed to generate Ed25519 keypair"))?;
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| anyhow!("failed to load generated Ed25519 pkcs8"))?;
        Ok(Self {
            device_id: device_id.into(),
            keypair,
        })
    }

    pub fn pubkey_b64(&self) -> String {
        B64.encode(self.keypair.public_key().as_ref())
    }

    pub fn sign_approval(
        &self,
        permission_id: &str,
        decision: &str,
        command: &str,
        cwd: &str,
        nonce: &str,
        expires_at_unix: i64,
    ) -> PilotSignedApprovalDto {
        let command_sha256 = sha256_hex(command);
        let msg = pilot_approval_signing_bytes(
            permission_id,
            decision,
            &command_sha256,
            cwd,
            nonce,
            expires_at_unix,
        );
        let sig = self.keypair.sign(&msg);
        PilotSignedApprovalDto {
            permission_id: permission_id.to_string(),
            decision: decision.to_string(),
            command_sha256,
            cwd: cwd.to_string(),
            nonce: nonce.to_string(),
            expires_at_unix,
            signer_device_id: self.device_id.clone(),
            signer_pubkey_b64: self.pubkey_b64(),
            signature_b64: B64.encode(sig.as_ref()),
        }
    }
}

/// Runner-side Zero-Trust Ed25519 permission verification gate & paired X25519 registry.
#[derive(Default)]
pub struct PermissionGate {
    trusted_devices: HashMap<String, Vec<u8>>,
    trusted_x25519: HashMap<String, String>,
    consumed_nonces: HashSet<String>,
    max_nonces: usize,
}

impl PermissionGate {
    pub fn new() -> Self {
        Self {
            trusted_devices: HashMap::new(),
            trusted_x25519: HashMap::new(),
            consumed_nonces: HashSet::new(),
            max_nonces: 4096,
        }
    }

    pub fn register_trusted_device(
        &mut self,
        device_id: impl Into<String>,
        pubkey_b64: &str,
    ) -> Result<()> {
        let bytes = B64
            .decode(pubkey_b64.trim())
            .map_err(|e| anyhow!("invalid base64 Ed25519 pubkey: {e}"))?;
        if bytes.len() != 32 {
            bail!("Ed25519 public key must be 32 bytes, got {}", bytes.len());
        }
        self.trusted_devices.insert(device_id.into(), bytes);
        Ok(())
    }

    pub fn register_device_x25519(&mut self, device_id: impl Into<String>, x25519_b64: &str) {
        if let Ok(bytes) = B64.decode(x25519_b64.trim())
            && bytes.len() == 32
        {
            self.trusted_x25519
                .insert(device_id.into(), x25519_b64.trim().to_string());
        }
    }

    pub fn device_x25519(&self, device_id: &str) -> Option<&str> {
        self.trusted_x25519.get(device_id).map(String::as_str)
    }

    pub fn all_x25519_peers(&self) -> Vec<(String, String)> {
        self.trusted_x25519
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Verifies a signed approval against the pending command, working directory,
    /// expected nonce, clock, and trusted Ed25519 device registry.
    pub fn verify_and_consume(
        &mut self,
        approval: &PilotSignedApprovalDto,
        expected_permission_id: &str,
        expected_command: &str,
        expected_cwd: &str,
        expected_nonce: &str,
        now_unix: i64,
    ) -> Result<()> {
        if approval.permission_id != expected_permission_id {
            bail!("permission_id mismatch");
        }
        if !matches!(
            approval.decision.as_str(),
            "allow" | "allow_session" | "deny"
        ) {
            bail!("invalid approval decision: {}", approval.decision);
        }
        if approval.nonce != expected_nonce {
            bail!("nonce mismatch");
        }
        if now_unix > approval.expires_at_unix {
            bail!("signed approval expired");
        }
        if self.consumed_nonces.contains(&approval.nonce) {
            bail!("replayed approval nonce");
        }
        let actual_cmd_hash = sha256_hex(expected_command);
        if approval.command_sha256 != actual_cmd_hash {
            bail!("command SHA-256 mismatch (command altered after signing)");
        }
        if approval.cwd != expected_cwd {
            bail!("working directory mismatch");
        }

        let trusted_pub = self
            .trusted_devices
            .get(&approval.signer_device_id)
            .ok_or_else(|| anyhow!("untrusted signer device: {}", approval.signer_device_id))?;

        let claimed_pub = B64
            .decode(approval.signer_pubkey_b64.trim())
            .map_err(|_| anyhow!("invalid signer_pubkey_b64"))?;
        if claimed_pub.as_slice() != trusted_pub.as_slice() {
            bail!("signer public key does not match registered device key");
        }

        let sig_bytes = B64
            .decode(approval.signature_b64.trim())
            .map_err(|_| anyhow!("invalid signature_b64"))?;

        let payload = approval.signing_bytes();
        let verifier = UnparsedPublicKey::new(&ED25519, trusted_pub);
        verifier
            .verify(&payload, &sig_bytes)
            .map_err(|_| anyhow!("Ed25519 signature verification failed"))?;

        if self.consumed_nonces.len() >= self.max_nonces {
            self.consumed_nonces.clear();
        }
        self.consumed_nonces.insert(approval.nonce.clone());
        Ok(())
    }

    pub fn verify_now(
        &mut self,
        approval: &PilotSignedApprovalDto,
        expected_permission_id: &str,
        expected_command: &str,
        expected_cwd: &str,
        expected_nonce: &str,
    ) -> Result<()> {
        self.verify_and_consume(
            approval,
            expected_permission_id,
            expected_command,
            expected_cwd,
            expected_nonce,
            Utc::now().timestamp(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verifies_valid_ed25519_approval_and_blocks_replay_tamper_and_expiry() {
        let signer = DeviceApprovalSigner::generate("dev_iphone").unwrap();
        let mut gate = PermissionGate::new();
        gate.register_trusted_device("dev_iphone", &signer.pubkey_b64())
            .unwrap();

        let now = 1_798_600_000;
        let cmd = "git push -u origin fix/ws-reconnect";
        let cwd = "/worktrees/oarchat/fix-ws-reconnect";
        let approval = signer.sign_approval("perm_42", "allow", cmd, cwd, "n-1", now + 120);

        gate.verify_and_consume(&approval, "perm_42", cmd, cwd, "n-1", now)
            .unwrap();

        let replay_err = gate
            .verify_and_consume(&approval, "perm_42", cmd, cwd, "n-1", now)
            .unwrap_err();
        assert!(replay_err.to_string().contains("replayed"));

        let approval2 = signer.sign_approval("perm_43", "allow", cmd, cwd, "n-2", now + 120);
        let tamper_err = gate
            .verify_and_consume(&approval2, "perm_43", "rm -rf /", cwd, "n-2", now)
            .unwrap_err();
        assert!(tamper_err.to_string().contains("SHA-256 mismatch"));

        let expired_err = gate
            .verify_and_consume(&approval2, "perm_43", cmd, cwd, "n-2", now + 500)
            .unwrap_err();
        assert!(expired_err.to_string().contains("expired"));

        let rogue = DeviceApprovalSigner::generate("dev_rogue").unwrap();
        let rogue_approval = rogue.sign_approval("perm_44", "allow", cmd, cwd, "n-3", now + 120);
        let untrusted_err = gate
            .verify_and_consume(&rogue_approval, "perm_44", cmd, cwd, "n-3", now)
            .unwrap_err();
        assert!(untrusted_err.to_string().contains("untrusted"));
    }

    #[test]
    fn runner_x25519_chacha20_e2ee_channel_roundtrips_and_enforces_aad() {
        let runner = RunnerE2eeIdentity::from_secret_bytes([33u8; 32]);
        let client = RunnerE2eeIdentity::from_secret_bytes([44u8; 32]);

        let ch_r = runner
            .derive_channel(&client.pubkey_b64(), "pws_42")
            .unwrap();
        let ch_c = client
            .derive_channel(&runner.pubkey_b64(), "pws_42")
            .unwrap();
        let ch_bad = client
            .derive_channel(&runner.pubkey_b64(), "pws_other")
            .unwrap();

        let payload = json!({ "inner_kind": "terminal_out", "data": "secret pty line" });
        let (ct, nonce) = ch_r.encrypt_json(&payload).unwrap();
        assert_eq!(ch_c.decrypt_json(&ct, &nonce).unwrap(), payload);
        assert!(ch_bad.decrypt_json(&ct, &nonce).is_err());
    }

    #[test]
    fn runner_x25519_identity_persists_with_0600_across_restarts() {
        let tmp = tempfile::tempdir().unwrap();
        let key_path = tmp.path().join("runner_x25519.key");

        let id1 = RunnerE2eeIdentity::load_or_create(&key_path).unwrap();
        let id2 = RunnerE2eeIdentity::load_or_create(&key_path).unwrap();
        assert_eq!(id1.pubkey_b64(), id2.pubkey_b64());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "runner X25519 key must be 0600");
        }
    }
}
