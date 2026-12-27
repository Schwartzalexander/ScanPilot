# ScanPilot project steering

- After each completed, coherent change, increment the package version (patch for fixes, minor for new features), update CHANGELOG.md, and synchronize Cargo.lock.
- Run formatting, relevant tests and a build before committing. Never claim unverified GUI behavior as manually verified.
- Commit each verified change and push it to the configured upstream. If push fails, report the failure; never force-push.
- Preserve user documents, configuration, database profiles and unrelated working-tree changes.
