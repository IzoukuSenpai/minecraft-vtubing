# Security policy

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub Security Advisories:
https://github.com/IzoukuSenpai/minecraft-vtubing/security/advisories/new

Do not open a public issue for a security problem.

## What is true today (v0.1.0)

- The application does not access the webcam: face tracking and the virtual camera do not exist yet.
- The only network access is HTTPS to the three Mojang hosts (`api.mojang.com`, `sessionserver.mojang.com`, `textures.minecraft.net`), to download a skin. This happens when you load a username, and once at startup to refresh the cached skin of the saved username.
- There is no telemetry.
- The code base forbids `unsafe` (`unsafe_code = "forbid"`).
- Dependencies are audited in CI (`cargo deny`: advisories and licenses).

## Design commitments for the upcoming milestones

These are commitments for the milestones that add face tracking and the virtual camera. They do not describe v0.1.0, which has no webcam feature:

- The webcam image will never be transmitted, stored or logged: it will be processed locally in memory only.
- The network will stay limited to downloading Minecraft skins.
