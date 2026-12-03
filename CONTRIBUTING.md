# Contributing

Run the CI commands locally before opening a pull request:

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

## Rules

- No `unsafe` code: the workspace lint `unsafe_code = "forbid"` is enforced.
- Licenses: the project is MIT. Dependencies must use a license allowed in `deny.toml`. Do not copy code or assets from projects with an incompatible or unknown license.
- Security comes first: never log or transmit the webcam image.
