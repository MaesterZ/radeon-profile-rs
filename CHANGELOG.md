# [2026-12-08]

## Start of the Rust rewrite

New repository for a Rust rewrite of
[`radeon-profile`](https://github.com/MaesterZ/radeon-profile) and
[`radeon-profile-daemon`](https://github.com/MaesterZ/radeon-profile-daemon). The GUI and the
daemon now live in one repository, so the protocol between them can be defined once and
changed in a single commit.

Added the README (goals and planned architecture), contributor guidance for coding agents
(`AGENTS.md`), the license (GPL-2.0, unchanged from the original project) and `NOTICE.md`
(copyright, attribution to the original authors, third-party assets and trademarks).
