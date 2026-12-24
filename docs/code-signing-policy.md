# Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

Kiln 0.1.0 is unsigned. The workflow `.github/workflows/release.yml` builds releases on GitHub's runners from this repository. The planned SignPath process requires manual approval before signing. How it works is in [packaging/SIGNING.md](../packaging/SIGNING.md).

The planned SignPath request covers `kiln-app.exe`, `kiln.exe` and the MSI installer. FFmpeg and LAME are upstream components. Kiln excludes `lame_enc.dll` from SignPath until the Foundation confirms eligibility. The Azure fallback still requires a signed LAME DLL.

Signing starts with the first release after SignPath Foundation accepts the project.

## Team roles

- Committers and reviewers: [chancrisp](https://github.com/chancrisp)
- Approvers: [chancrisp](https://github.com/chancrisp)

## Privacy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. Kiln contacts GitHub only when you choose **Check for updates** in Settings. What Kiln keeps on your PC is described in [PRIVACY.md](../PRIVACY.md).
