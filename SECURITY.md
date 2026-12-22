# Security Policy

We take the security and privacy of OarChat self-hosted deployments, official native clients, and Official Managed Cloud workspaces seriously.

## Supported Versions

Security patches are provided for the latest release on the `main` branch.

| Version | Supported |
| :--- | :--- |
| Latest release / `main` | Yes |
| Older releases | Best-effort (please upgrade to the latest release) |

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues or pull requests.**

Instead, please email **[admin@oarchat.com](mailto:admin@oarchat.com)** (also published via [`/.well-known/security.txt`](https://oarchat.com/.well-known/security.txt)) with:

- A clear description of the vulnerability and its potential impact.
- Step-by-step reproduction instructions, proof-of-concept request/payload, or affected component paths.
- Any suggested remediation or mitigation, if you have one.

### Response Timeline

- **Acknowledgement**: Within **3 business days**.
- **Triage & Remediation**: Confirmed vulnerabilities are prioritized by severity, patched with regression tests, and coordinated for disclosure before publishing advisories.

## Scope & Architecture Guarantees

Areas of particular security interest include:

- **Tenant & Permission Isolation**: Cross-workspace data access, private channel / DM boundary bypasses, SCIM / SAML / OIDC authentication flaws, or Magic Link guest scope escapes.
- **Zero-Peek Ops Console (`apps/ops_console` & `backend/src/ops_web.rs`)**: Any path allowing ops endpoints to read private message or draft bodies, bypass operator RBAC/CSRF, or weaken CSP.
- **SSRF & Content Safety**: Link unfurling, webhook/S3/mail outbound requests, file upload MIME handling, and Markdown/XSS sanitization.
- **Client Credential & Local Cache Security**: OS keychain storage, deep-link origin validation (`oarchat://`), desktop auto-updater Ed25519 signature verification, and same-origin Web session refresh.
- **ID-Only Push Relay (`crates/oarchat-push-relay`)**: Rejection of plaintext fields, instance TOFU authentication, and `.oar-license` signature verification.

Please avoid testing against live third-party workspaces or running disruptive load/denial-of-service attacks against `oarchat.com` or `demo.oarchat.com`.
