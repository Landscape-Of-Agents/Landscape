<p align="center">
  <img src="landing/public/logo.png" alt="Crane" width="96" height="96">
</p>

<h1 align="center">Landscape</h1>

<p align="center">
  <b>Guardrails for intelligent agents.</b><br>
  Minimize token usage, incidents, and AI psychosis with richer context, better guardrails, and
  stronger observability for agents.
</p>

<p align="center">
  <a href="https://github.com/Landscape-Of-Agents/Landscape/releases/latest">Download</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="docs/surfaces/cli.md">CLI guide</a> ·
  <a href="https://marketplace.visualstudio.com/items?itemName=agentscript.foxx">Landscape for VS Code</a> ·
  <a href="https://github.com/Landscape-Of-Agents/Landscape/releases/latest">Desktop</a>
</p>

---

## Code signing policy

The SignPath Foundation application is pending, and the current Windows installer is unsigned. If approved, the planned policy is: “Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).” Authors and committers, reviewers, and signing approver: [@VishuKalier2003](https://github.com/VishuKalier2003). See the [full code signing and privacy policy](https://agentslandscape.cloud/code-signing.html).

## Why Crane exists

AI agents now read, write, and run code faster than anyone can review it. They are capable, but
they work from whatever context they happen to see, and a prompt is a request, not a rule. The
result is familiar: wasted tokens rediscovering the same constraints, confident changes to code
that should never move, and incidents nobody can explain afterwards.

Crane's vision is that working with an agent should feel like working with a trusted teammate who
knows the house rules: it is told what matters before it acts, it cannot cross the lines that
matter most, and everything it did can be shown afterwards.

## Three ideas

- **Richer context.** Every protected line, zone, and flow carries guidance. The moment an agent
  touches that code, Crane hands it the context it needs, so it stops guessing.
- **Better guardrails.** Rules are written in **AgentScript** and signed. Crane checks every tool
  call before it runs, denies what breaks a rule, and verifies what actually changed on disk.
- **Stronger observability.** Every decision becomes tamper-evident evidence, so you can see which
  agent did what, what was denied, and why, for one developer or a whole team.

## AgentScript in a glance

```text
policy payments {
    preserve K7M2P9RX;                         // the fee rule: agents may not change it
    target   4QZ8M2LD change_type logical_bn;  // the refund: agents must rewrite it
}
```

Mark code with `crane protect` or `crane target`, group risky code into zones and flows, and Crane
enforces the policy in Claude Code, Codex, GitHub Copilot CLI, and Gemini CLI.

## One rulebook, three ways in

| | |
| --- | --- |
| **CLI** | The rules and the referee: signed contracts, tests, and enforcement in the agent's hooks. |
| **Landscape** | The VS Code extension: protect code, draw zones and flows on a graph, and watch the context agents receive. |
| **Landscape Desktop** | Create tasks, choose a model, and keep a local conversation history on Windows, macOS, or Linux. |

## Set up a workspace

With Crane installed, run `crane workspace setup --profile claude` in your Git clone.
Choose `claude`, `codex`, `copilot`, or `gemini`. Review HEAD first, since a new setup
records it as the trusted baseline. In a shared repository, verify the owner's fingerprint.
See the [workspace commands](docs/surfaces/cli.md#workspace-actions) to initialize without
hooks, disconnect, or rebind after a move.

## Get involved

- **See everything at once:** the [complete system reference](docs/SYSTEM-README.md): every
  technology, term, change, and workflow, step by step.
- **Use it:** start with the [docs index](docs/README.md) (by department, product, feature, or surface), the [CLI guide](docs/surfaces/cli.md), and the [terminology](docs/TERMINOLOGY.md).
- **Build it:** read [CONTRIBUTING.md](CONTRIBUTING.md).
- **Report a vulnerability:** see [SECURITY.md](SECURITY.md).

## License

Crane is open source under the [Apache License 2.0](LICENSE.md).

## Landscape Desktop

[Download Landscape Desktop for Windows, macOS, or Linux](https://github.com/Landscape-Of-Agents/Landscape/releases/latest). See [accounts, integrations, and build instructions](desktop/README.md).
