# Release signing readiness

Status: **not implemented**. This doc lists what `.github/workflows/release.yml`
needs before it can ship signed macOS and Windows builds. No credentials have
been requested or added.

Sources: Tauri v2 signing guides
([macOS](https://v2.tauri.app/distribute/sign/macos/),
[Windows](https://v2.tauri.app/distribute/sign/windows/)), read 2026-12-07.
Prices and eligibility rules change often, so check them before buying (marked
_verify_ below).

## Current state

| Area | Today |
| --- | --- |
| macOS | Ad-hoc signed. `tauri.conf.json` sets `bundle.macOS.signingIdentity: "-"`, and `release/build.mjs` falls back to `APPLE_SIGNING_IDENTITY="-"` when the variable is unset, then runs `codesign --verify --deep --strict`. Not notarized, so Gatekeeper blocks first launch and users must allow the app in Privacy & Security. |
| Windows | Unsigned `.exe` (NSIS) and `.msi`. SmartScreen shows "Windows protected your PC". |
| Linux | Unsigned `.deb`, `.rpm` and `.AppImage`. `SHA256SUMS.txt` is published. No change needed for now. |
| Updater | The Tauri updater plugin is not used, so no updater signing key (`TAURI_SIGNING_PRIVATE_KEY`) is needed. That changes if auto-update is added. |

## macOS: Developer ID and notarization

### What is needed

1. **An Apple Developer Program membership** (paid). The free tier cannot
   notarize. Cost: USD 99 a year, or the local equivalent (_verify_). An
   organisation account also needs a D-U-N-S number.
2. **A "Developer ID Application" certificate.** This is the type for
   distribution outside the App Store; "Apple Distribution" is for the App Store
   only. Only the **Account Holder** can create it.
3. **Notarization credentials**, one of:
   - an App Store Connect API key (recommended for CI): issuer ID, key ID and the
     `.p8` private key, which can be downloaded only once; or
   - an Apple ID with an app-specific password and the team ID.

### GitHub secrets (Tauri CLI variable names)

| Secret | Purpose |
| --- | --- |
| `APPLE_CERTIFICATE` | Base64 of the exported `.p12` (`openssl base64 -A -in cert.p12`) |
| `APPLE_CERTIFICATE_PASSWORD` | Password set when the `.p12` was exported |
| `APPLE_SIGNING_IDENTITY` | For example `Developer ID Application: <Name> (<TEAMID>)` |
| `APPLE_API_ISSUER` | Notarization (API key method) |
| `APPLE_API_KEY` | Notarization: the key ID |
| `APPLE_API_KEY_P8` | The `.p8` contents. The workflow writes this to a temp file and sets `APPLE_API_KEY_PATH` to that path. |
| _or_ `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Notarization (Apple ID method) |
| `KEYCHAIN_PASSWORD` | Only if the workflow imports the certificate into a temporary keychain itself, as the Tauri guide's example does |

### Workflow changes (later)

- In the macOS matrix legs of `build`, pass the secrets above as `env` to the
  "Build release bundles" step. `build.mjs` already forwards
  `APPLE_SIGNING_IDENTITY`; the other `APPLE_*` variables reach `tauri build`
  through the inherited environment, so the script may not need changes.
- Write `APPLE_API_KEY_P8` to `$RUNNER_TEMP/AuthKey.p8` and export
  `APPLE_API_KEY_PATH`. Delete the file in an `always()` step.
- Keep `signingIdentity: "-"` in `tauri.conf.json` for local builds. The
  `APPLE_SIGNING_IDENTITY` variable overrides it in CI.
- Strengthen the existing check: after `codesign --verify`, add
  `spctl --assess --type execute -vv <app>` and
  `xcrun stapler validate <dmg>`.
- Both `aarch64-apple-darwin` and `x86_64-apple-darwin` are built on
  `macos-latest`, and each leg is signed and notarized separately. Notarization
  usually takes a few minutes per build.

### App-specific notes

- `macOSPrivateApi: true` and `LSUIElement` are acceptable for Developer ID and
  notarization. Private APIs only rule out the Mac App Store.
- Tauri enables the hardened runtime when signing. There is no
  `.entitlements` file today, and none is needed for current features.
  **If microphone/voice input is added**, the app will need
  `NSMicrophoneUsageDescription` in `Info.plist` and the
  `com.apple.security.device.audio-input` entitlement. Otherwise mic access
  fails silently under the hardened runtime (_verify_ when that feature lands).
- `keyring` (apple-native) stores items under the signing identity. Moving from
  ad-hoc to Developer ID signing may cause a one-time keychain access prompt for
  secrets saved by earlier builds.

## Windows: Authenticode

The Tauri guide's `.pfx` flow covers only OV certificates issued **before
1 June 2023**. Since then, CAs issue code-signing keys only on hardware tokens or
cloud HSMs, so a `.pfx` in a GitHub secret is no longer an option for new
certificates. Since 2024, EV certificates also no longer give instant
SmartScreen reputation; EV and OV build reputation the same way. The realistic
options are:

### Option A (recommended to evaluate first): Azure Artifact Signing

This service was formerly called Azure Trusted Signing.

- Cost: low monthly fee, roughly USD 10 a month for the basic tier (_verify_).
  Needs an Azure subscription.
- Eligibility: requires identity validation of the organisation or individual.
  Which countries and entity types qualify, and the minimum organisation age,
  have changed over time (_verify_ for a Finnish entity or individual).
- Tauri setup: `bundle.windows.signCommand` in `tauri.conf.json`:
  `"artifact-signing-cli -e https://<region>.codesigning.azure.net -a <Account> -c <CertProfile> -d Memose %1"`.
  Install it in CI with `cargo install artifact-signing-cli`.
  It also needs signtool (Windows SDK), which `windows-latest` provides, and the
  Azure CLI / .NET 8 prerequisites listed in the Tauri guide.
- Secrets: `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_TENANT_ID` for an app
  registration with the signing role on the certificate profile. An OIDC
  federated credential could avoid a long-lived client secret (_verify_ tool
  support).

### Option B: OV or EV certificate from a CA, with a cloud HSM

- Cost: typically a few hundred EUR a year for the certificate, plus any
  cloud-signing or HSM fee (_verify_ per vendor).
- Either keep the key in Azure Key Vault (Premium/HSM) and sign with
  [relic](https://github.com/sassoftware/relic), using
  `signCommand: "relic sign --file %1 --key azure --config relic.conf"`,
  a `src-tauri/relic.conf` that points at the vault certificate, and the same
  three `AZURE_*` secrets (roles: Key Vault Certificate User and Key Vault Crypto
  User). Or use the CA's own cloud-signing tool through `signCommand`.
- A USB hardware token does not work with GitHub-hosted runners.

### Workflow changes (later)

- Add `signCommand` only in CI, for example through a `--config` overlay file
  passed to `tauri build`. That way local Windows builds without credentials
  keep working. Doing this needs a small `build.mjs` change to pass extra
  arguments through.
- Tauri signs the app executable and both installers (`.exe` and `.msi`). Add a
  verification step: `signtool verify /pa /v <file>`.
- Use a timestamp server so signatures stay valid after the certificate expires.
  The signing tools above handle this.

## Cross-cutting recommendations

- Put all signing secrets in a GitHub **Environment** (for example `release`),
  with required reviewers, and reference it only from the `build` job. They
  should not be repository-wide secrets, and `ci.yml` and pull-request runs must
  never see them.
- Keep unsigned builds working: when the secrets are absent (forks, local runs),
  the workflow should fall back to today's ad-hoc or unsigned behaviour instead
  of failing.
- Record certificate expiry dates. Developer ID certificates last about 5 years;
  CA code-signing certificates now last at most around 1 year (_verify_).

## Summary of decisions and costs for the owner

| Item | Who | Approx. cost | Lead time |
| --- | --- | --- | --- |
| Apple Developer Program | Account Holder (owner) | USD 99/yr (_verify_) | Days. Longer for an org because of D-U-N-S |
| Developer ID cert + API key | Account Holder | Included | Minutes |
| Azure Artifact Signing (A) | Owner + Azure subscription | ~USD 10/mo (_verify_) | Days for identity validation |
| or OV/EV cert + cloud HSM (B) | Owner | A few hundred EUR/yr (_verify_) | Days to weeks for CA validation |
| Workflow + config changes | Developer | — | About 1 day, once the credentials exist |
