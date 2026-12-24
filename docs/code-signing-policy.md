# Code signing policy

**Kiln releases through 0.2.3 are unsigned.** Windows SmartScreen may warn when you run the installer or the portable app. Download Kiln from [GitHub Releases](https://github.com/chancrisp/kiln/releases) and compare the file's SHA-256 hash with `SHA256SUMS.txt` from the same release. A matching hash checks file integrity. It does not verify the publisher's identity.

The [release workflow](../.github/workflows/release.yml) builds the packages from this repository on GitHub's runners. Future signed releases will identify the signing provider in their release notes. See [Signing Kiln's releases](../packaging/SIGNING.md) for details.

The planned SignPath request covers `kiln-app.exe`, `kiln.exe` and the MSI installer. FFmpeg and LAME are upstream components. Kiln excludes `lame_enc.dll` from SignPath until the Foundation confirms eligibility. The Azure fallback still requires a signed LAME DLL.

## Team roles

- Committers and reviewers: [chancrisp](https://github.com/chancrisp)
- Approvers: [chancrisp](https://github.com/chancrisp)

## Privacy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. Kiln contacts GitHub when you choose **Check for updates** in Settings and again if you confirm a download. It asks separately before opening the installer. What Kiln keeps on your PC is described in [PRIVACY.md](../PRIVACY.md).
