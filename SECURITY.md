# Security policy

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub Security Advisories:
https://github.com/IzoukuSenpai/minecraft-vtubing/security/advisories/new

Do not open a public issue for a security problem.

## Guarantees

- The webcam image is never transmitted, stored or logged: it is processed locally in memory only.
- The network is limited to downloading Minecraft skins.
- The code base forbids `unsafe` (`unsafe_code = "forbid"`).
- Dependencies are audited in CI (`cargo deny`: advisories and licenses).
