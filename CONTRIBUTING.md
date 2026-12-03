# Contributing

Run the CI commands locally before opening a pull request:

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

## Rules

- No `unsafe` code outside the Windows boundary modules (`mcv-ipc/src/win`, `mcv-vcam/src/com`, `mcv-vcam-client/src/backend.rs`, `mcv-vcam-setup`): the workspace lint `unsafe_code = "forbid"` is enforced everywhere else. In those modules, one call per `unsafe` block, each with a `// SAFETY:` comment. Run `scripts/check-unsafe.ps1` and `scripts/check-vcam-forbidden-apis.ps1`.
- Licenses: the project is MIT. Dependencies must use one of the licenses allowed in `deny.toml`: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, Unicode-DFS-2016, CC0-1.0, BSL-1.0, MPL-2.0, OFL-1.1, CDLA-Permissive-2.0, Ubuntu-font-1.0. `about.toml` (third-party notices) must list the same licenses. Do not copy code or assets from projects with an incompatible or unknown license.
- Security comes first: never log or transmit the webcam image.
