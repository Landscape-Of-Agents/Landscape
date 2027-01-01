# Landscape Desktop

[Download the latest release](https://github.com/Landscape-Of-Agents/Landscape/releases/latest). Choose the installer for your computer.

| Platform | Download | Installation |
| --- | --- | --- |
| Windows x64 | Landscape-Windows-Setup.exe | Run the setup wizard |
| macOS (Apple silicon / M-series) | Landscape-macOS-apple-silicon.pkg | Open the package installer |
| macOS (Intel processor) | Landscape-macOS-intel.pkg | Open the package installer |
| Linux x64 | Landscape-Linux.deb | Open with your Debian or Ubuntu package installer |

On first launch the app installs its bundled Crane CLI in the user's Landscape data directory. It adds the bin directory to the user's PATH and sets CRANE_HOME to the existing trust directory or the standard ~/.crane-trust location. Open a new terminal to pick up the settings. At startup the app checks the official GitHub release and installs a newer stable CLI after verifying the archive's SHA-256 digest. The bundled CLI works offline. Profile shows the installed version and update status.

## Accounts and task history

Create a local account with a password of at least 12 characters, or choose **Continue with Google**. Google sign-in opens the system browser when the release includes a Google OAuth **Desktop app** client. Configure the repository secret LANDSCAPE_GOOGLE_DESKTOP_CLIENT_JSON for release builds, or set LANDSCAPE_GOOGLE_CLIENT_FILE to a Desktop client JSON file before launching a development build. Public release builds require this client. Local builds without a client offer local accounts. On Windows, select **Create a desktop icon** during setup to add the branded shortcut.

Create a task, select a provider and model, and send a message with the button or Ctrl+Enter. The model field accepts an ID available to your provider account. Recent tasks reopen with their transcript, model, timestamps, and delivery errors. Profile lets you change your display name, model instructions, and light or dark theme.

Profiles and conversations are local to the OS user. The desktop SQLite database lives in %LOCALAPPDATA%/Landscape on Windows, ~/Library/Application Support/Landscape on macOS, or $XDG_DATA_HOME/landscape (default ~/.local/share/landscape) on Linux. Existing Crane trust files, .crane directories and event logs retain their locations.

## Integrations

In **Profile → Integrations**, enter API credentials for ChatGPT (OpenAI API), Claude, Grok, or Gemini. Copilot uses the separately installed native GitHub Copilot CLI and its signed-in session. Chat sends the current task's conversation and personalization instructions to the selected provider.

Messaging connections use a Slack incoming webhook, a Microsoft Teams Workflow webhook, or a WhatsApp Business Cloud API token, phone number ID, recipient, and Graph API version. **Share reply** sends the most recent assistant reply to the selected channel. Credentials and webhook URLs live in the OS credential store. Linux needs an unlocked Secret Service or other supported keyring.

## Build and verify

Use Python 3.13 with Tk on each target OS. Build Crane from the same source checkout. Packaging requires Inno Setup on Windows (set ISCC to its compiler path), pkgbuild on macOS, or dpkg-deb on Linux. On Linux a headless build needs Xvfb and xauth for the packaged UI smoke test.

```sh
cargo build --release --locked
python -m pip install -r desktop/requirements.txt
python -m unittest discover -s desktop
python desktop/build.py target/release/crane target/desktop-downloads
```

On Windows pass target/release/crane.exe. The release workflow builds both macOS architectures on native runners, reuses the tagged Crane artifacts, opens the packaged login, task workspace and profile against an in-memory database, and attaches the desktop downloads and checksums to the release.

