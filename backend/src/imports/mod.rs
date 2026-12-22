//! Multi-platform workspace data imports (Slack, Mattermost, Zulip, Rocket.Chat,
//! Discord, and OarChat native packages).

pub mod engine;
pub mod parsers;

pub use engine::*;
pub use parsers::*;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::exports::{
        ExportManifest, ExportedChannel, ExportedFile, ExportedMessage, ExportedUser, TarGzWriter,
        ZipWriter, encrypt_archive,
    };
    use chrono::{TimeZone, Utc};
    use serde_json::json;
    use sha2::Digest;
    use std::collections::BTreeMap;
    use uuid::Uuid;

    pub fn build_fixture_slack_zip() -> Vec<u8> {
        let mut z = ZipWriter::new();
        let users = json!([
            {
                "id": "U_ALICE",
                "name": "alice",
                "real_name": "Alice Chen",
                "is_owner": true,
                "deleted": false,
                "profile": { "display_name": "Alice", "email": "alice@acme.io", "title": "CTO" }
            },
            {
                "id": "U_BOB",
                "name": "bob",
                "real_name": "Bob Lin",
                "is_admin": true,
                "deleted": false,
                "profile": { "display_name": "Bob", "email": "bob@acme.io" }
            },
            {
                "id": "U_DAVE",
                "name": "dave",
                "real_name": "Dave Former",
                "deleted": true,
                "profile": { "display_name": "Dave", "email": "dave@acme.io" }
            }
        ]);
        let channels = json!([
            { "id": "C_GEN", "name": "general", "created": 1700000000, "creator": "U_ALICE", "is_archived": false, "members": ["U_ALICE", "U_BOB"], "topic": { "value": "Company HQ" } },
            { "id": "C_RUST", "name": "backend-rust", "created": 1700000100, "creator": "U_BOB", "is_archived": false, "members": ["U_ALICE", "U_BOB"], "purpose": { "value": "Rust architecture" } },
            { "id": "C_OLD", "name": "archived-noise", "created": 1700000200, "creator": "U_ALICE", "is_archived": true, "members": ["U_ALICE"] }
        ]);
        let dms = json!([
            { "id": "D_AB", "created": 1700000300, "members": ["U_ALICE", "U_BOB"] }
        ]);
        let gen_day = json!([
            {
                "type": "message",
                "user": "U_ALICE",
                "ts": "1734500000.000100",
                "thread_ts": "1734500000.000100",
                "text": "Hi <@U_BOB> &amp; <!here> check <#C_RUST|backend-rust> and <https://oarchat.com|OarChat Docs>",
                "reactions": [{ "name": "+1", "users": ["U_BOB"] }],
                "pinned_to": ["C_GEN"],
                "files": [{ "id": "F_SPEC", "name": "spec.txt", "mimetype": "text/plain", "size": 24, "url_private_download": "https://files.slack.com/files-pri/T1-F_SPEC/download/spec.txt" }]
            },
            {
                "type": "message",
                "user": "U_BOB",
                "ts": "1734500060.000200",
                "thread_ts": "1734500000.000100",
                "text": "Thread reply on Slack!"
            },
            {
                "type": "message",
                "user": "U_DAVE",
                "ts": "1734500120.000300",
                "text": "Message from departed Dave"
            }
        ]);
        let rust_day = json!([
            { "type": "message", "user": "U_BOB", "ts": "1734500200.000100", "text": "Pure Rust NSH rocks" }
        ]);
        let dm_day = json!([
            { "type": "message", "user": "U_ALICE", "ts": "1734500300.000100", "text": "SLACK_PRIVATE_DM_SECRET" }
        ]);

        z.add_bytes("users.json", serde_json::to_vec(&users).unwrap().as_slice())
            .unwrap();
        z.add_bytes(
            "channels.json",
            serde_json::to_vec(&channels).unwrap().as_slice(),
        )
        .unwrap();
        z.add_bytes("dms.json", serde_json::to_vec(&dms).unwrap().as_slice())
            .unwrap();
        z.add_bytes(
            "general/2026-12-18.json",
            serde_json::to_vec(&gen_day).unwrap().as_slice(),
        )
        .unwrap();
        z.add_bytes(
            "general/attachments/F_SPEC-spec.txt",
            b"Slack bundled spec bytes",
        )
        .unwrap();
        z.add_bytes(
            "backend-rust/2026-12-18.json",
            serde_json::to_vec(&rust_day).unwrap().as_slice(),
        )
        .unwrap();
        z.add_bytes(
            "D_AB/2026-12-18.json",
            serde_json::to_vec(&dm_day).unwrap().as_slice(),
        )
        .unwrap();
        z.finish().unwrap()
    }

    pub fn build_fixture_mattermost_zip() -> Vec<u8> {
        let mut z = ZipWriter::new();
        let lines = [
            json!({ "type": "version", "version": 1 }),
            json!({ "type": "team", "team": { "name": "eng", "display_name": "Engineering" } }),
            json!({ "type": "team", "team": { "name": "sales", "display_name": "Sales" } }),
            json!({ "type": "user", "user": { "username": "alice", "email": "alice@acme.io", "first_name": "Alice", "last_name": "Chen", "roles": "system_user system_admin" } }),
            json!({ "type": "user", "user": { "username": "carol", "email": "carol@acme.io", "nickname": "Carol", "roles": "system_user" } }),
            json!({ "type": "channel", "channel": { "team": "eng", "name": "mm-core", "type": "O", "header": "MM Engineering" } }),
            json!({ "type": "channel", "channel": { "team": "sales", "name": "deals", "type": "O" } }),
            json!({
                "type": "post",
                "post": {
                    "team": "eng",
                    "channel": "mm-core",
                    "user": "alice",
                    "message": "Mattermost root post",
                    "create_at": 1734510000000i64,
                    "is_pinned": true,
                    "reactions": [{ "user": "carol", "emoji_name": "rocket", "create_at": 1734510005000i64 }],
                    "attachments": [{ "path": "bulk/mm-doc.txt" }],
                    "replies": [{ "user": "carol", "message": "Mattermost reply", "create_at": 1734510060000i64 }]
                }
            }),
            json!({
                "type": "direct_post",
                "direct_post": {
                    "channel_members": ["alice", "carol"],
                    "user": "carol",
                    "message": "MM_PRIVATE_DM_SECRET",
                    "create_at": 1734510100000i64
                }
            }),
        ];
        let body = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        z.add_bytes("import.jsonl", body.as_bytes()).unwrap();
        z.add_bytes("data/bulk/mm-doc.txt", b"Mattermost offline attachment!")
            .unwrap();
        z.finish().unwrap()
    }

    pub fn build_fixture_zulip_targz() -> Vec<u8> {
        let mut tar = TarGzWriter::new();
        let realm = json!({
            "zerver_userprofile": [
                { "id": 10, "full_name": "Alice Chen", "delivery_email": "alice@acme.io", "role": 100, "is_active": true },
                { "id": 11, "full_name": "Zulip Dev", "delivery_email": "zdev@acme.io", "role": 400, "is_active": true }
            ],
            "zerver_stream": [
                { "id": 20, "name": "zulip-design", "description": "Zulip design stream", "invite_only": false, "deactivated": false, "date_created": 1700000000.0 }
            ],
            "zerver_recipient": [
                { "id": 30, "type": 2, "type_id": 20 },
                { "id": 31, "type": 1, "type_id": 11 }
            ],
            "zerver_subscription": [
                { "recipient": 30, "user_profile": 10, "active": true },
                { "recipient": 30, "user_profile": 11, "active": true },
                { "recipient": 31, "user_profile": 10, "active": true },
                { "recipient": 31, "user_profile": 11, "active": true }
            ]
        });
        let msgs = json!({
            "zerver_message": [
                { "id": 100, "sender": 10, "recipient": 30, "subject": "Q1 Roadmap", "content": "Kickoff doc: /user_uploads/2/ab/roadmap.txt", "date_sent": 1734520000.0 },
                { "id": 101, "sender": 11, "recipient": 30, "subject": "Q1 Roadmap", "content": "Sounds great, let's ship!", "date_sent": 1734520060.0 },
                { "id": 102, "sender": 11, "recipient": 31, "subject": "", "content": "ZULIP_PRIVATE_DM_SECRET", "date_sent": 1734520120.0 }
            ],
            "zerver_reaction": [
                { "message": 100, "user_profile": 11, "emoji_name": "tada" }
            ]
        });
        tar.add_bytes("realm.json", &serde_json::to_vec(&realm).unwrap())
            .unwrap();
        tar.add_bytes("messages-000001.json", &serde_json::to_vec(&msgs).unwrap())
            .unwrap();
        tar.add_bytes("uploads/2/ab/roadmap.txt", b"Zulip Q1 roadmap payload")
            .unwrap();
        tar.finish().unwrap()
    }

    pub fn build_fixture_rocketchat_csv_zip() -> Vec<u8> {
        let mut z = ZipWriter::new();
        z.add_bytes(
            "users.csv",
            b"username,email,name\nalice,alice@acme.io,Alice Chen\nrcuser,rc@acme.io,RC Member\n",
        )
        .unwrap();
        z.add_bytes(
            "channels.csv",
            b"\"name\",\"creator\",\"type\",\"members\"\n\"rc-ops\",\"alice\",\"public\",\"alice;rcuser\"\n",
        )
        .unwrap();
        z.add_bytes(
            "rc-ops/messages.csv",
            b"username,timestamp,message,id,tmid\nalice,1734530000000,\"Rocket root message\",rcm1,\nrcuser,1734530060000,\"Rocket threaded reply\",rcm2,rcm1\n",
        )
        .unwrap();
        z.finish().unwrap()
    }

    pub fn build_fixture_discord_zip() -> Vec<u8> {
        let mut z = ZipWriter::new();
        let dce = json!({
            "guild": { "id": "G1", "name": "OarChat OSS" },
            "channel": { "id": "DC1", "type": "GuildText", "categoryId": "CAT1", "category": "Engineering", "name": "dc-releases", "topic": "Release announcements" },
            "messages": [
                {
                    "id": "DM1",
                    "timestamp": "2026-12-18T12:00:00Z",
                    "isPinned": true,
                    "content": "v1.0 binary released!",
                    "author": { "id": "DU1", "name": "alex", "nickname": "Alex" },
                    "attachments": [{ "id": "DA1", "url": "media/release.txt", "fileName": "release.txt", "fileSizeBytes": 20 }],
                    "reactions": [{ "emoji": { "name": "🔥" }, "users": [{ "id": "DU2" }] }]
                },
                {
                    "id": "DM2",
                    "timestamp": "2026-12-18T12:02:00Z",
                    "isPinned": false,
                    "content": "Congrats on launch!",
                    "author": { "id": "DU2", "name": "lin", "nickname": "Lin" },
                    "reference": { "messageId": "DM1" }
                }
            ]
        });
        z.add_bytes("dc-releases.json", &serde_json::to_vec(&dce).unwrap())
            .unwrap();
        z.add_bytes("media/release.txt", b"Discord local media!")
            .unwrap();
        z.finish().unwrap()
    }

    pub fn build_fixture_oarchat_enc(passphrase: &str) -> Vec<u8> {
        let mut tar = TarGzWriter::new();
        let uid = Uuid::new_v4();
        let cid = Uuid::new_v4();
        let mid = Uuid::new_v4();
        let fid = Uuid::new_v4();
        let ts = Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap();
        let u_line = serde_json::to_string(&ExportedUser {
            id: uid,
            email: "alice@acme.io".into(),
            display_name: "Alice".into(),
            title: None,
            role: "owner".into(),
            deactivated: false,
            created_at: ts,
            is_member: true,
            deactivated_at: None,
        })
        .unwrap()
            + "\n";
        let c_line = serde_json::to_string(&ExportedChannel {
            id: cid,
            name: "oar-restored".into(),
            topic: "Restored from OarChat".into(),
            kind: "public".into(),
            created_by: uid,
            created_at: ts,
            dm_key: None,
            member_ids: vec![uid],
        })
        .unwrap()
            + "\n";
        let f_line = serde_json::to_string(&ExportedFile {
            id: fid,
            uploader_id: uid,
            name: "oar.txt".into(),
            mime: "text/plain".into(),
            size: 15,
            checksum: "00".into(),
            created_at: ts,
            archived_path: Some(format!("blobs/{fid}")),
        })
        .unwrap()
            + "\n";
        let m_line = serde_json::to_string(&ExportedMessage {
            id: mid,
            channel_id: cid,
            parent_id: None,
            sender_id: uid,
            sender_name: "Alice".into(),
            seq: 1,
            body: json!({ "text": "Hello from OarChat native package", "attachments": [{ "file_id": fid, "name": "oar.txt" }] }),
            created_at: ts,
            edited_at: None,
        })
        .unwrap()
            + "\n";
        let blob = b"OarChat blob 15";
        let mut checksums = BTreeMap::new();
        for (p, b) in [
            ("data/users.jsonl", u_line.as_bytes()),
            ("data/channels.jsonl", c_line.as_bytes()),
            ("data/messages.jsonl", m_line.as_bytes()),
            ("data/files.jsonl", f_line.as_bytes()),
            (&format!("blobs/{fid}"), blob.as_slice()),
        ] {
            checksums.insert(p.to_string(), hex::encode(sha2::Sha256::digest(b)));
            tar.add_bytes(p, b).unwrap();
        }
        let manifest = ExportManifest {
            schema_version: 1,
            exported_at: ts,
            scope: "workspace_migration".into(),
            workspace_id: Some(Uuid::new_v4()),
            workspace_name: Some("Oar Source".into()),
            workspace_slug: Some("oar-src".into()),
            message_count: 1,
            channel_count: 1,
            file_count: 1,
            consented_dm_users: 0,
            file_checksums: checksums,
        };
        tar.add_bytes("manifest.json", &serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        let raw = tar.finish().unwrap();
        encrypt_archive(&raw, passphrase).unwrap()
    }

    #[test]
    fn parses_all_six_real_platform_archives_accurately() {
        // 1. Slack
        let slack = parse_slack_zip(&build_fixture_slack_zip()).unwrap();
        assert_eq!(slack.users.len(), 3);
        assert_eq!(slack.channels.len(), 4);
        assert_eq!(slack.messages.len(), 5);
        assert_eq!(slack.files.len(), 1);
        assert_eq!(
            slack.files[0].bytes.as_deref(),
            Some(b"Slack bundled spec bytes".as_slice())
        );
        let root = slack
            .messages
            .iter()
            .find(|m| m.source_id.ends_with("1734500000.000100"))
            .unwrap();
        assert!(root.text.contains("@Bob"));
        assert!(root.text.contains("@all"));
        assert!(root.text.contains("#backend-rust"));
        assert!(root.text.contains("[OarChat Docs](https://oarchat.com)"));
        assert!(root.mention_all);
        assert_eq!(root.reactions[0].emoji, "👍");
        assert!(root.pinned);
        let reply = slack
            .messages
            .iter()
            .find(|m| m.text == "Thread reply on Slack!")
            .unwrap();
        assert_eq!(
            reply.parent_source_id.as_deref(),
            Some(root.source_id.as_str())
        );

        // 2. Mattermost (with team filter `eng` excluding `sales`)
        let mm = parse_mattermost_zip(&build_fixture_mattermost_zip(), Some("eng")).unwrap();
        assert_eq!(mm.teams.len(), 2);
        assert!(mm.channels.iter().any(|c| c.name == "mm-core"));
        assert!(!mm.channels.iter().any(|c| c.name == "deals"));
        assert_eq!(mm.files.len(), 1);
        assert_eq!(
            mm.files[0].bytes.as_deref(),
            Some(b"Mattermost offline attachment!".as_slice())
        );
        assert!(mm.messages.iter().any(|m| m.parent_source_id.is_some()));

        // 3. Zulip (thread mode vs flat mode)
        let z_bytes = build_fixture_zulip_targz();
        let z_thread = parse_zulip_targz(&z_bytes, "thread").unwrap();
        assert_eq!(z_thread.channels.len(), 2); // 1 stream + 1 DM
        assert_eq!(z_thread.files.len(), 1);
        assert_eq!(
            z_thread
                .messages
                .iter()
                .filter(|m| m.parent_source_id.is_some())
                .count(),
            1
        );
        let z_flat = parse_zulip_targz(&z_bytes, "flat").unwrap();
        assert_eq!(
            z_flat
                .messages
                .iter()
                .filter(|m| m.parent_source_id.is_some())
                .count(),
            0
        );
        assert!(z_flat.messages[0].text.starts_with("**[Q1 Roadmap]** "));

        // 4. Rocket.Chat CSV ZIP
        let rc = parse_rocketchat_zip(&build_fixture_rocketchat_csv_zip()).unwrap();
        assert_eq!(rc.users.len(), 2);
        assert_eq!(rc.channels.len(), 1);
        assert_eq!(rc.messages.len(), 2);
        assert_eq!(rc.messages[1].parent_source_id.as_deref(), Some("rcm1"));

        // 5. DiscordChatExporter ZIP + local media
        let dc = parse_discord_archive(&build_fixture_discord_zip()).unwrap();
        assert_eq!(dc.categories.len(), 1);
        assert_eq!(dc.categories[0].name, "Engineering");
        assert_eq!(dc.channels[0].category_name.as_deref(), Some("Engineering"));
        assert_eq!(dc.messages.len(), 2);
        assert_eq!(dc.messages[1].parent_source_id.as_deref(), Some("DM1"));
        assert_eq!(
            dc.files[0].bytes.as_deref(),
            Some(b"Discord local media!".as_slice())
        );

        // 6. OarChat encrypted `.oar.tar.gz.enc`
        let enc = build_fixture_oarchat_enc("TopSecret-2026!");
        let preview_locked = parse_oarchat_archive(&enc, None, true).unwrap();
        assert!(preview_locked.encrypted);
        assert!(parse_oarchat_archive(&enc, Some("wrong-pwd"), false).is_err());
        let decrypted = parse_oarchat_archive(&enc, Some("TopSecret-2026!"), false).unwrap();
        assert!(decrypted.encrypted);
        assert_eq!(decrypted.channels[0].name, "oar-restored");
        assert_eq!(
            decrypted.files[0].bytes.as_deref(),
            Some(b"OarChat blob 15".as_slice())
        );
    }

    #[test]
    fn security_redlines_reject_traversal_zip_bomb_ssrf_and_tampered_aes() {
        // 1. Path traversal rejected in ZIP and TAR.GZ
        assert!(sanitize_archive_path("../../etc/passwd").is_err());
        assert!(sanitize_archive_path("/etc/shadow").is_err());
        assert!(sanitize_archive_path("a\\..\\..\\b").is_err());

        // Craft raw malicious ZIP containing `../../evil.txt` (bypassing safe ZipWriter check)
        let mut raw_zip = ZipWriter::new();
        raw_zip.add_bytes("aa/bb/evil.txt", b"pwn").unwrap();
        let mut evil_zip_bytes = raw_zip.finish().unwrap();
        let needle = b"aa/bb/evil.txt";
        let evil_name = b"../../evil.txt";
        for i in 0..=evil_zip_bytes.len() - needle.len() {
            if &evil_zip_bytes[i..i + needle.len()] == needle {
                evil_zip_bytes[i..i + needle.len()].copy_from_slice(evil_name);
            }
        }
        assert!(read_zip_safe(&evil_zip_bytes).is_err());

        // Craft raw malicious TAR.GZ containing `../escape.txt`
        let mut tar_hdr = [0u8; 512];
        let bad_tar_name = b"../escape.txt";
        tar_hdr[..bad_tar_name.len()].copy_from_slice(bad_tar_name);
        tar_hdr[100..107].copy_from_slice(b"0000644");
        tar_hdr[124..135].copy_from_slice(b"00000000003");
        tar_hdr[156] = b'0';
        tar_hdr[257..263].copy_from_slice(b"ustar\0");
        tar_hdr[263..265].copy_from_slice(b"00");
        for b in &mut tar_hdr[148..156] {
            *b = b' ';
        }
        let csum: u32 = tar_hdr.iter().map(|&b| u32::from(b)).sum();
        let csum_s = format!("{csum:06o}\0 ");
        tar_hdr[148..156].copy_from_slice(csum_s.as_bytes());
        let mut raw_tar = Vec::new();
        raw_tar.extend_from_slice(&tar_hdr);
        let mut blk = [0u8; 512];
        blk[..3].copy_from_slice(b"pwn");
        raw_tar.extend_from_slice(&blk);
        raw_tar.extend_from_slice(&[0u8; 1024]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &raw_tar).unwrap();
        let evil_tar_gz = gz.finish().unwrap();
        assert!(read_targz_safe(&evil_tar_gz).is_err());

        // 2. ZIP bomb (high compression ratio: 2 MB zeros compresses to ~2 KB -> ratio ~1000x > 100x)
        let mut bomb = ZipWriter::new();
        bomb.add_bytes("zeros.bin", &vec![0u8; 2 * 1024 * 1024])
            .unwrap();
        let bomb_err = read_zip_safe(&bomb.finish().unwrap()).unwrap_err();
        assert!(
            bomb_err.to_string().contains("archive_bomb_detected"),
            "expected archive_bomb_detected, got: {bomb_err}"
        );

        // 3. SSRF remote URL validator blocks loopback, metadata, RFC1918, IPv6 local, HTTP, userinfo
        for bad in [
            "http://files.slack.com/a.png",
            "https://127.0.0.1/secret",
            "https://169.254.169.254/latest/meta-data/",
            "https://10.0.0.5/internal.pdf",
            "https://192.168.1.1/router",
            "https://[::1]/local",
            "https://localhost/admin",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://user:pass@files.slack.com/a.png",
        ] {
            assert!(
                validate_remote_attachment_url(bad).is_err(),
                "SSRF guard failed to block `{bad}`"
            );
        }
        assert!(
            validate_remote_attachment_url(
                "https://files.slack.com/files-pri/T1-F1/download/a.png"
            )
            .is_ok()
        );

        // 4. Tampered OarChat AES-256-GCM archive fails authentication
        let mut enc = build_fixture_oarchat_enc("StrongPass123!");
        let last = enc.len() - 1;
        enc[last] ^= 0xff;
        assert!(parse_oarchat_archive(&enc, Some("StrongPass123!"), false).is_err());

        // 5. #02: Slack Bot Token host allowlist strictly allows Slack file domains only
        for ok_u in [
            "https://files.slack.com/files-pri/T1-F1/download/a.png",
            "https://files-origin.slack.com/files-pri/T1-F1/a.png",
            "https://a.slack-edge.com/img.png",
        ] {
            let parsed = reqwest::Url::parse(ok_u).unwrap();
            assert!(
                is_allowed_slack_token_host(&parsed),
                "expected Slack host allowlist to permit {ok_u}"
            );
        }
        for bad_u in [
            "http://files.slack.com/a.png",
            "https://attacker.example/steal",
            "https://files.slack.com.attacker.example/a.png",
            "https://cdn.discordapp.com/attachments/1/2/a.png",
        ] {
            let parsed = reqwest::Url::parse(bad_u).unwrap();
            assert!(
                !is_allowed_slack_token_host(&parsed),
                "Slack token allowlist must block {bad_u}"
            );
        }
    }

    #[test]
    fn parser_audit_regressions_mattermost_zulip_and_discord() {
        // #09 + #17: Mattermost team-filtered batches yield completely disjoint deterministic IDs + parse channel members
        let mut z = ZipWriter::new();
        let lines = [
            json!({ "type": "version", "version": 1 }),
            json!({ "type": "team", "team": { "name": "eng", "display_name": "Engineering" } }),
            json!({ "type": "team", "team": { "name": "sales", "display_name": "Sales" } }),
            json!({ "type": "user", "user": {
                "username": "alice", "email": "alice@acme.io",
                "teams": [{ "name": "eng", "channels": [{ "name": "secret-eng" }] }]
            }}),
            json!({ "type": "channel", "channel": { "team": "eng", "name": "secret-eng", "type": "P" } }),
            json!({ "type": "channel", "channel": { "team": "sales", "name": "deals", "type": "O" } }),
            json!({ "type": "post", "post": { "team": "eng", "channel": "secret-eng", "user": "alice", "message": "eng msg", "create_at": 1734510000000i64, "attachments": [{ "path": "eng.txt" }] } }),
            json!({ "type": "post", "post": { "team": "sales", "channel": "deals", "user": "alice", "message": "sales msg", "create_at": 1734510000000i64, "attachments": [{ "path": "sales.txt" }] } }),
        ];
        z.add_bytes(
            "import.jsonl",
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        )
        .unwrap();
        z.add_bytes("data/eng.txt", b"ENG_BYTES").unwrap();
        z.add_bytes("data/sales.txt", b"SALES_BYTES").unwrap();
        let mm_zip = z.finish().unwrap();

        let eng_a = parse_mattermost_zip(&mm_zip, Some("eng")).unwrap();
        let eng_b = parse_mattermost_zip(&mm_zip, Some("eng")).unwrap();
        let sales = parse_mattermost_zip(&mm_zip, Some("sales")).unwrap();
        assert_eq!(eng_a.messages[0].source_id, eng_b.messages[0].source_id);
        assert_ne!(eng_a.messages[0].source_id, sales.messages[0].source_id);
        assert_ne!(eng_a.files[0].source_id, sales.files[0].source_id);
        assert_eq!(eng_a.channels[0].member_source_ids, vec!["alice"]);

        // #18: Zulip 1:1 DMs from different senders to the same recipient MUST NOT share a DM channel
        let mut tar = TarGzWriter::new();
        let realm = json!({
            "zerver_userprofile": [
                { "id": 10, "full_name": "Alice", "delivery_email": "alice@acme.io", "role": 100, "is_active": true },
                { "id": 11, "full_name": "Bob", "delivery_email": "bob@acme.io", "role": 400, "is_active": true },
                { "id": 12, "full_name": "Carol", "delivery_email": "carol@acme.io", "role": 400, "is_active": true }
            ],
            "zerver_stream": [],
            "zerver_recipient": [{ "id": 31, "type": 1, "type_id": 11 }],
            "zerver_subscription": [{ "recipient": 31, "user_profile": 11, "active": true }]
        });
        let msgs = json!({
            "zerver_message": [
                { "id": 100, "sender": 10, "recipient": 31, "subject": "", "content": "Alice to Bob", "date_sent": 1734520000.0 },
                { "id": 101, "sender": 12, "recipient": 31, "subject": "", "content": "Carol to Bob", "date_sent": 1734520060.0 }
            ],
            "zerver_reaction": []
        });
        tar.add_bytes("realm.json", &serde_json::to_vec(&realm).unwrap())
            .unwrap();
        tar.add_bytes("messages-000001.json", &serde_json::to_vec(&msgs).unwrap())
            .unwrap();
        let zulip = parse_zulip_targz(&tar.finish().unwrap(), "thread").unwrap();
        assert_eq!(
            zulip.channels.len(),
            2,
            "distinct 1:1 DM senders must produce 2 separate channels"
        );
        assert_ne!(
            zulip.messages[0].channel_source_id,
            zulip.messages[1].channel_source_id
        );

        // #08 + H1: Discord parser strictly classifies DirectMessage as direct, PrivateThread as private,
        // marks GuildText as visibility_verified=false (lacks VIEW_CHANNEL role overwrites -> default skip),
        // and rejects unknown/unverifiable types.
        let dm_json = serde_json::to_vec(&json!({
            "channel": { "id": "DM9", "type": "DirectMessage", "name": "alice-dm" },
            "messages": [{ "id": "m1", "timestamp": "2026-12-18T12:00:00Z", "content": "hi", "author": { "id": "u1", "name": "alice" } }]
        }))
        .unwrap();
        let dc_dm = parse_discord_archive(&dm_json).unwrap();
        assert_eq!(dc_dm.channels[0].kind, "direct");
        assert!(dc_dm.channels[0].visibility_verified);

        let guild_json = serde_json::to_vec(&json!({
            "guild": { "id": "G_SEC_1", "name": "SecGuild" },
            "channel": { "id": "CH_EXEC", "type": "GuildText", "name": "exec-only" },
            "messages": [{ "id": "m2", "timestamp": "2026-12-18T12:01:00Z", "content": "board notes", "author": { "id": "u1", "name": "alice" } }]
        }))
        .unwrap();
        let dc_guild = parse_discord_archive(&guild_json).unwrap();
        assert_eq!(dc_guild.channels[0].kind, "public");
        assert!(
            !dc_guild.channels[0].visibility_verified,
            "H1: Discord guild channels lack VIEW_CHANNEL permission overwrites and must set visibility_verified = false"
        );
        assert_eq!(dc_guild.source_instance_id, "guild:G_SEC_1");

        let unknown_json = serde_json::to_vec(&json!({
            "channel": { "id": "X1", "name": "no-type-no-guild" },
            "messages": []
        }))
        .unwrap();
        assert!(
            parse_discord_archive(&unknown_json).is_err(),
            "Discord parser must reject unverifiable channel visibility"
        );

        // H4: build_pinned_attachment_client rejects private/loopback/empty socket addresses and accepts public IPs
        let loopback: std::net::SocketAddr = "127.0.0.1:443".parse().unwrap();
        let rfc1918: std::net::SocketAddr = "10.0.0.5:443".parse().unwrap();
        let public_sa: std::net::SocketAddr = "93.184.216.34:443".parse().unwrap();
        assert!(build_pinned_attachment_client("files.slack.com", &[]).is_err());
        assert!(build_pinned_attachment_client("files.slack.com", &[loopback]).is_err());
        assert!(build_pinned_attachment_client("files.slack.com", &[public_sa, rfc1918]).is_err());
        assert!(build_pinned_attachment_client("files.slack.com", &[public_sa]).is_ok());
    }

    #[test]
    fn audit_round4_parser_ssrf_bomb_and_edge_regressions() {
        // #3: Slack & Discord MUST NOT fall back to bare filename across channels (prevents DM leak).
        let mut sz = ZipWriter::new();
        sz.add_bytes(
            "users.json",
            serde_json::to_vec(&json!([
                { "id": "U1", "name": "alice", "profile": { "email": "alice@acme.io" } },
                { "id": "U2", "name": "bob", "profile": { "email": "bob@acme.io" } }
            ]))
            .unwrap()
            .as_slice(),
        )
        .unwrap();
        sz.add_bytes(
            "channels.json",
            serde_json::to_vec(
                &json!([{ "id": "C1", "name": "general", "members": ["U1", "U2"] }]),
            )
            .unwrap()
            .as_slice(),
        )
        .unwrap();
        sz.add_bytes(
            "dms.json",
            serde_json::to_vec(&json!([{ "id": "D1", "name": "", "members": ["U1", "U2"] }]))
                .unwrap()
                .as_slice(),
        )
        .unwrap();
        sz.add_bytes(
            "general/2026-12-18.json",
            serde_json::to_vec(&json!([{
                "type": "message",
                "user": "U1",
                "ts": "1734500000.000100",
                "text": "Escaped &amp;lt;tag&amp;gt; and nul\0byte",
                "files": [{ "id": "F_PUB", "name": "salary.pdf", "size": 12 }]
            }]))
            .unwrap()
            .as_slice(),
        )
        .unwrap();
        // #30: DM with `"name": ""` stored under directory `D1/` must still parse its log!
        sz.add_bytes(
            "D1/2026-12-18.json",
            serde_json::to_vec(&json!([{
                "type": "message",
                "user": "U1",
                "ts": "1734500010.000100",
                "text": "Private DM attachment",
                "files": [{ "id": "F_PRIV", "name": "salary.pdf", "size": 14 }]
            }]))
            .unwrap()
            .as_slice(),
        )
        .unwrap();
        sz.add_bytes("D1/attachments/F_PRIV-salary.pdf", b"SECRET_DM_DATA")
            .unwrap();
        let slack_bytes = sz.finish().unwrap();
        let slack = parse_source_archive("slack", &slack_bytes, &ParseOptions::default()).unwrap();
        let pub_file = slack.files.iter().find(|f| f.source_id == "F_PUB").unwrap();
        let priv_file = slack
            .files
            .iter()
            .find(|f| f.source_id == "F_PRIV")
            .unwrap();
        assert!(
            pub_file.bytes.is_none(),
            "#3: public channel attachment must NOT match DM file by bare filename!"
        );
        assert_eq!(
            priv_file.bytes.as_deref(),
            Some(b"SECRET_DM_DATA".as_slice())
        );
        // #17 & #18: Slack mrkdwn unescape order & NUL byte stripping
        let pub_msg = slack
            .messages
            .iter()
            .find(|m| m.channel_source_id == "C1")
            .unwrap();
        assert!(
            pub_msg.text.contains("&lt;tag&gt;"),
            "#17: &amp;lt; must unescape to literal &lt;, got: {}",
            pub_msg.text
        );
        assert!(
            !pub_msg.text.contains('\0'),
            "#18: NUL bytes must be stripped from normalized messages"
        );
        // #30: DM log under `D1/` was parsed despite `"name": ""`
        assert!(
            slack.messages.iter().any(|m| m.channel_source_id == "D1"),
            "#30: Slack dms.json with empty name must still index directory by channel id"
        );

        // #3: Discord bare filename fallback must NOT cross-match private media into public channel
        let mut dz = ZipWriter::new();
        dz.add_bytes(
            "public/general.json",
            serde_json::to_vec(&json!({
                "guild": { "id": "G1", "name": "Guild" },
                "channel": { "id": "C_PUB", "type": "GuildText", "name": "general" },
                "messages": [{
                    "id": "m1", "timestamp": "2026-12-18T12:00:00Z", "content": "hi",
                    "author": { "id": "u1", "name": "alice" },
                    "attachments": [{ "id": "A_PUB", "fileName": "photo.png", "url": "https://cdn.discordapp.com/attachments/1/2/photo.png", "fileSizeBytes": 8 }]
                }]
            }))
            .unwrap()
            .as_slice(),
        )
        .unwrap();
        dz.add_bytes("private_dm/photo.png", b"DM_PHOTO").unwrap();
        let dc = parse_source_archive("discord", &dz.finish().unwrap(), &ParseOptions::default())
            .unwrap();
        assert!(
            dc.files[0].bytes.is_none(),
            "#3: Discord must not bind private_dm/photo.png to public channel via bare filename!"
        );

        // #3: Zulip exact `/user_uploads/` token matching (no `1/board.pdf` inside `21/board.pdf`)
        let mut ztar = TarGzWriter::new();
        let zrealm = json!({
            "zerver_userprofile": [{ "id": 1, "full_name": "Alice", "delivery_email": "alice@z.io", "role": 100, "is_active": true }],
            "zerver_stream": [{ "id": 10, "name": "general", "invite_only": false }],
            "zerver_recipient": [{ "id": 20, "type": 2, "type_id": 10 }],
            "zerver_subscription": [{ "recipient": 20, "user_profile": 1, "active": true }]
        });
        let zmsgs = json!({
            "zerver_message": [{
                "id": 1, "sender": 1, "recipient": 20, "subject": "docs",
                "content": "See [doc](/user_uploads/21/board.pdf) please",
                "date_sent": 1734520000.0
            }],
            "zerver_reaction": []
        });
        ztar.add_bytes("realm.json", &serde_json::to_vec(&zrealm).unwrap())
            .unwrap();
        ztar.add_bytes("messages-000001.json", &serde_json::to_vec(&zmsgs).unwrap())
            .unwrap();
        ztar.add_bytes("uploads/1/board.pdf", b"PRIVATE_1").unwrap();
        ztar.add_bytes("uploads/21/board.pdf", b"PUBLIC_21")
            .unwrap();
        let zulip =
            parse_source_archive("zulip", &ztar.finish().unwrap(), &ParseOptions::default())
                .unwrap();
        assert_eq!(zulip.files.len(), 1);
        assert_eq!(zulip.files[0].source_id, "21/board.pdf");
        assert_eq!(
            zulip.files[0].bytes.as_deref(),
            Some(b"PUBLIC_21".as_slice())
        );

        // #4: Overlapping ZIP entry offsets (`zbsm` bomb) MUST be rejected
        let mut z_overlap = ZipWriter::new();
        z_overlap.add_bytes("a.txt", b"hello world").unwrap();
        z_overlap.add_bytes("b.txt", b"hello world").unwrap();
        let mut raw_zip = z_overlap.finish().unwrap();
        // Locate second central directory header (`PK\x01\x02`) and overwrite its `local_off` to 0
        let first_cd = raw_zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let second_cd = first_cd
            + 4
            + raw_zip[first_cd + 4..]
                .windows(4)
                .position(|w| w == b"PK\x01\x02")
                .unwrap();
        raw_zip[second_cd + 42..second_cd + 46].copy_from_slice(&0u32.to_le_bytes());
        let ov_err = read_zip_safe(&raw_zip).unwrap_err();
        assert!(
            ov_err.to_string().contains("overlapping"),
            "#4: overlapping ZIP local_off must be rejected, got: {ov_err}"
        );

        // #4: Small-entry (< 1 MiB each) archive-wide compression ratio bomb MUST be rejected
        let mut z_small = ZipWriter::new();
        let half_mb = vec![0u8; 512 * 1024];
        for i in 0..4 {
            z_small.add_bytes(&format!("z{i}.bin"), &half_mb).unwrap();
        }
        let small_err = read_zip_safe(&z_small.finish().unwrap()).unwrap_err();
        assert!(
            small_err.to_string().contains("archive_bomb_detected"),
            "#4: multi-entry overall compression ratio bomb must be rejected, got: {small_err}"
        );

        // #6: NAT64, IPv4-compatible, 6to4, Teredo, 240/4, and non-443 ports blocked + CDN allowlist
        for bad in [
            "https://[64:ff9b::169.254.169.254]/latest/meta-data/",
            "https://[64:ff9b:1::10.0.0.1]/secret",
            "https://[::127.0.0.1]/admin",
            "https://[2002:7f00:1::]/secret",
            "https://[2001:0::1]/secret",
            "https://240.0.0.1/secret",
            "https://files.slack.com:8443/a.png",
        ] {
            assert!(
                validate_remote_attachment_url(bad).is_err(),
                "#6: SSRF guard failed to block `{bad}`"
            );
        }
        assert!(engine::is_allowed_remote_attachment_host(
            "discord",
            &reqwest::Url::parse("https://cdn.discordapp.com/attachments/1/2/a.png").unwrap()
        ));
        assert!(!engine::is_allowed_remote_attachment_host(
            "discord",
            &reqwest::Url::parse("https://evil.example/a.png").unwrap()
        ));
        assert!(!engine::is_allowed_remote_attachment_host(
            "slack",
            &reqwest::Url::parse("https://files.slack.com:8443/a.png").unwrap()
        ));

        // #30: Rocket.Chat CSV UTF-8 BOM + undeclared CSV folder visibility_verified=false
        let mut rcz = ZipWriter::new();
        rcz.add_bytes(
            "users.csv",
            "\u{FEFF}username,email,name\nalice,a@rc.io,Alice\n".as_bytes(),
        )
        .unwrap();
        rcz.add_bytes(
            "channels.csv",
            "\u{FEFF}name,creator,type,members\ngeneral,alice,public,alice\n".as_bytes(),
        )
        .unwrap();
        rcz.add_bytes(
            "secret_dir/messages.csv",
            "\u{FEFF}username,timestamp,msg\nalice,2026-12-18T12:00:00Z,hidden\n".as_bytes(),
        )
        .unwrap();
        let rc = parse_source_archive(
            "rocketchat",
            &rcz.finish().unwrap(),
            &ParseOptions::default(),
        )
        .unwrap();
        assert_eq!(rc.users.len(), 1);
        assert_eq!(rc.users[0].username, "alice");
        let undeclared = rc
            .channels
            .iter()
            .find(|c| c.source_id == "secret_dir")
            .unwrap();
        assert!(
            !undeclared.visibility_verified,
            "#30: undeclared Rocket.Chat CSV channel must have visibility_verified = false"
        );
    }
}
