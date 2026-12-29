## Summary

<!-- Briefly describe what this PR changes and why. -->

## Related Issues

<!-- Closes #123 -->

## Verification Checklist

- [ ] `make fmt-check`
- [ ] `make lint` (`ops-verify`, `clippy`, `oarchat-design-guard`, `ops_web::tests`)
- [ ] `make test-nsh`
- [ ] `cargo test -p oarchat-agent -p oarchat-license -p oarchat-push-relay`
- [ ] `cargo test -p oarchat-server --features require-ops-dist --lib -- --skip integration_tests`
- [ ] `make test-contract` (ran `make update-contracts` if HTTP/WS DTOs changed)
- [ ] `make site-build` (if `apps/site/` changed)
- [ ] `make visual-check` (if UI/theme/layout changed)
- [ ] `make ops-build` (if `apps/ops_console/` or shared Ops UI crates changed)
