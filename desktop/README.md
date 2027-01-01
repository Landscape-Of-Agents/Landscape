# Landscape Desktop

Landscape Desktop is a JavaScript application built with Electron. Its renderer is HTML, CSS, and JavaScript; SQLite history and provider requests run in Electron's main process. It is not a Python, Tkinter, or web-hosted application.

[Download the latest release](https://github.com/Landscape-Of-Agents/Landscape/releases/latest).

| Platform | Download | Installation |
| --- | --- | --- |
| Windows x64 | `Landscape-Windows-Setup.exe` | Run the setup wizard |
| macOS (Apple silicon / M-series) | `Landscape-macOS-apple-silicon.pkg` | Open the package installer |
| macOS (Intel processor) | `Landscape-macOS-intel.pkg` | Open the package installer |
| Linux x64 | `Landscape-Linux.deb` | Open with a Debian or Ubuntu package installer |

## Features

Create a local account with a password of at least 12 characters or sign in with Google. Google sign-in opens the system browser and uses a loopback callback with OAuth state validation and PKCE. Public release builds include the Google Desktop OAuth client configured by the `LANDSCAPE_GOOGLE_DESKTOP_CLIENT_JSON` Actions secret. Development builds may set `LANDSCAPE_GOOGLE_CLIENT_FILE` to a Desktop client JSON file.

Create tasks, select a provider and model, and send a message with the button or Ctrl+Enter. Recent tasks reopen with their transcript, model, timestamps, and delivery errors. Profile lets you set your display name, model instructions, and light or dark theme. The responsive interface uses operating-system fonts and keeps external content out of the renderer.

Profiles and conversations are local to the OS user. The desktop SQLite database remains at `%LOCALAPPDATA%/Landscape/desktop.sqlite3` on Windows, `~/Library/Application Support/Landscape/desktop.sqlite3` on macOS, or `$XDG_DATA_HOME/landscape/desktop.sqlite3` on Linux (default `~/.local/share/landscape/desktop.sqlite3`). The Electron app uses the same account and task tables as the previous desktop version, so existing local accounts and conversation history remain available.

## Integrations

In **Profile → Integrations**, enter API credentials for ChatGPT (OpenAI API), Claude, Grok, or Gemini. Copilot uses the separately installed native GitHub Copilot CLI and its signed-in session. Chat sends the current task's conversation and personalization instructions to the selected provider.

Messaging connections use a Slack incoming webhook, a Microsoft Teams Workflow webhook, or a WhatsApp Business Cloud API token, phone number ID, recipient, and Graph API version. **Share reply** sends the most recent assistant response to the selected channel. Integration credentials are encrypted with Electron `safeStorage` using the operating system's credential protection. Linux requires an unlocked Secret Service or another supported credential backend.

## Crane CLI

Installers bundle the Crane CLI matching their release. On first launch the app installs it in the user's Landscape data directory, adds its `bin` directory to the user's PATH, and sets `CRANE_HOME` to the existing trust directory or the standard `~/.crane-trust` location. Open a new terminal to pick up environment changes. At startup the app checks the official GitHub release and installs a newer stable CLI only after verifying the archive's SHA-256 digest.

## Build and verify

Install Node.js 22.x. Package one platform per native runner; the release workflow builds Windows x64, macOS Intel, macOS Apple silicon, and Linux x64 installers.

```sh
npm ci
npm test
```

Before packaging, place the matching release CLI in `desktop/bundle/crane` (or `crane.exe` on Windows) and its version in `desktop/bundle/crane-version.txt`. To include Google sign-in, place the Google Desktop OAuth JSON in `desktop/google-client.json`, or set `LANDSCAPE_GOOGLE_CLIENT_FILE` while preparing the build. Then run:

```sh
npm run package
```

The installer is written to the repository's `downloads` directory. The package script validates the Crane resources and reads the application version from the root `Cargo.toml`. The release workflow also runs the Electron startup smoke test before uploading each package.
