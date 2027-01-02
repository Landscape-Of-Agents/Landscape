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

Both password and Google sign-in last seven days from login on this device. Signing out ends the session immediately.

To connect Gemini, sign in to Landscape with Google. Open **Profile > Integrations > Gemini** and continue with the same Google account in your browser. Landscape checks the verified email and Google account ID before saving the grant. Enable the Generative Language API and configure OAuth consent for the Google Cloud project used by the desktop client. The account needs permission to use that quota project.

Use **Agent library ? Create agent** to save instructions, a provider and a model. **Start** creates a conversation with that agent. Editing a definition applies to future conversations. The **Help** button opens searchable guidance.

OpenAI and Anthropic connections accept an explicitly supplied API key and check the provider's model directory before saving the configuration. Ollama discovers models at `127.0.0.1:11434`. The profile's credential file is encrypted using Electron safeStorage. The model selector shows the last discovered catalog. Model access and service availability can change after setup. Other messaging and provider integrations currently have no active desktop authorization adapter.

## Projects and assessments

1. Open **Projects**, choose **Create project**, and save a name. Instructions and approved memory appear in the conversation's context disclosure.
2. Connect a local folder. Under **Inspect folder and run checks**, choose **Inspect structure** for top-level names or **Discover project context** for a bounded directory scan and root package-manifest summary. Review the exact folder and information scope in the permission prompt. Discovery does not execute code, read source/instruction contents, or add results to memory automatically.
3. Open the report in **Activity**. You can export a new text file, add an inventory report to project memory, or save an eligible operation as a workflow. Adding to memory explicitly authorizes that text to accompany future project messages.
4. Choose **Start project task** to ask a configured model about the approved context. A conversation can be moved to a project from the project details screen. The command palette can branch the current conversation.
5. To repeat an assessment, open the project's saved workflow. Manual runs ask each time. An inventory workflow can also receive specific approval for a daily or weekly interval on that folder. The scheduler operates while the account is signed in and the app is running. On return it catches up one overdue run. Review or disable active schedules in Activity.

In a project conversation, choose **Attach project document** to select a root-level `.md`, `.rst` or `.txt` file from a connected folder. Landscape asks before saving a local snapshot, checks read access with Crane, and includes the approved contents in future messages to the selected provider until you remove the attachment. Up to eight documents and 96 KB total may be attached to a conversation. Removing the project folder or denying document access removes its active attachments and cancels in-flight local requests when possible; content already sent to a provider cannot be recalled. Original files are never modified.

Project deletion removes its folder connections and workflows. The source folders remain on disk. Open **Profile > Export workspace** for an account-scoped JSON export containing personal information, conversations, agents, projects, attached document snapshots and assessment results. Keep exports private. Native file exports require a new filename.

**Activity** shows local assessment outcomes, model request states and scheduled workflows, with filters for project, agent, model, status, tool, event type and date. Completed chat means the provider returned text. A verification report can separately record incomplete evidence or required changes. Closing the application stops local execution. An unfinished run is marked interrupted on the next launch.

See [desktop architecture and implementation checklist](IMPLEMENTATION.md) for coverage, migration details and remaining work.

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
