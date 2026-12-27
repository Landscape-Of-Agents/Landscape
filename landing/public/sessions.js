import { WORKFLOWS, workspacePreview } from "./walkthroughs.js?v=49";

// The six workflow dashboards return a playback function from open(s, step).
// Platform and setup examples below use open(s) for a shared initial view
// and a separate tries array for their playback functions.
// s is the screen (screen.js) plus s.say(sentence, tone), which the flying agent says in its bubble, and s.read(),
// which waits until that sentence has been read.
//
// Commands and Crane's answers are its real ones (src/cli, src/hooks, scripts/demo-*.sh). Times, ids
// and the small shop's code are examples. Change them together with the product.

// The windows shared by several stories
const FEES = ["from decimal import Decimal", "", "def fee(amount):", "    # 3% merchant fee, agreed in the contract", '    return amount * Decimal("0.03")', "", "def refund(order):", "    return order.total", "", "def settle(batch):", "    return sum(fee(x) for x in batch)"];
const SHOP = ["app/", "  fees.py", "  pay.py", "  refunds.py", "web/", "docs/", "migrations/", ".crane/"];
const DENIED = "Crane denied this tool call: ";
const LOCKED = `${DENIED}the edit would change preserved selection K7M2P9RX (app/fees.py lines 3-5, policy payments); preserved code must stay as it was at checkpoint baseline`;
const FEE_LINE = '    return amount * Decimal("0.05")';

/** Rows of a panel: [id, name, text, state]. */
const table = (rows) => `<div class="s-table">${rows.map(([id, name, text, state = ""]) => `<div data-part="${id}"><b>${name}</b><span>${text}</span><em data-text>${state}</em></div>`).join("")}</div>`;
const heading = (title, text) => `<header><b>${title}</b><span>${text}</span></header>`;

const fees = (s) => { s.open({ files: SHOP }); s.code("app/fees.py", FEES); };
/** The agent tries to change the fee, whatever stands in its way. */
async function changeFee(s) {
  await s.ask("Raise the merchant fee to 5%");
  await s.agent("Update(app/fees.py)");
  await s.change(5, FEE_LINE);
  await s.read();
}

export const SESSIONS = {
  // ------------------------------------------------------------------ why Landscape: one request, twice
  reasons: {
    open: fees,
    tries: [
      async (s) => {
        s.state("Landscape: not installed", "off");
        s.say("I’m asked to raise this fee.");
        await changeFee(s);
        s.say("The edit went straight through.");
        await s.accept();
        await s.crane("ok", "Updated app/fees.py with 1 addition and 1 removal");
        s.mark(5, 5, "bad", "fee changed");
        await s.read();
        s.say("The fee rose from 3% to 5%.", "bad");
        await s.read();
      },
      async (s) => {
        s.mark(3, 5, "ok", "protected · K7M2P9RX");
        s.say("Same request, with Landscape.");
        await changeFee(s);
        s.say("The fee is protected. Watch.");
        await s.crane("bad", LOCKED);
        await s.refuse();
        await s.read();
        await s.agent("The fee is protected. I need a person to decide this one.");
        s.say("Edit blocked. The fee stays at 3%.", "ok");
        await s.read();
      },
    ],
  },

  // ------------------------------------------------------------------ how it works: two edits, one policy
  why: {
    open(s) { fees(s); s.mark(3, 5, "ok", "protected · K7M2P9RX"); s.mark(7, 8, "target", "target · 4QZ8M2LD"); },
    tries: [
      async (s) => {
        s.point(5); s.say("I can’t change this fee.");
        await s.read();
        await changeFee(s);
        s.say("I try the edit in memory first.");
        await s.crane("bad", LOCKED);
        await s.refuse();
        await s.read();
        s.say("Blocked. Nothing was written.", "bad");
        await s.read();
      },
      async (s) => {
        s.point(8); s.say("I can edit the refund here.");
        await s.read();
        await s.ask("Refunds must leave out money we already returned");
        await s.agent("Update(app/fees.py)");
        await s.change(8, "    return order.total - order.refunded");
        await s.read();
        s.say("Allowed. Now I check the file.");
        await s.accept();
        await s.crane("ok", "Updated app/fees.py with 1 addition and 1 removal");
        await s.read();
        await s.you("crane test .");
        await s.print(["ok", "PASS policy payments (.crane/policies/payments.crane, 2 commands)"]);
        s.say("Written and verified.", "ok");
        await s.read();
      },
    ],
  },

  ...WORKFLOWS,

  // Platform
  cli: {
    open(s) { fees(s); },
    tries: [
      async (s) => {
        s.say("Set a rule from the terminal.");
        await s.you('crane protect app/fees.py start-line 3 end-line 5 context "Keep the rate."');
        s.mark(3, 5, "ok", "protected · K7M2P9RX");
        await s.read();
        s.say("Test them all with one command.");
        await s.you("crane test .");
        await s.print(["ok", "PASS policy payments (.crane/policies/payments.crane, 2 commands)"]);
        await s.read();
        await s.you("crane agent install --profile claude");
        s.say("Connect your agent. Done.", "ok");
        await s.read();
      },
    ],
  },
  vscode: {
    open(s) { fees(s); },
    tries: [
      async (s) => {
        s.say("Or select the lines in VS Code.");
        s.mark(3, 5, "target", "selected");
        await s.read();
        s.mark(3, 5, "ok", "protected · K7M2P9RX");
        s.say("One click protects them.");
        await s.read();
        SESSIONS.zones.open(s);
        s.say("And see every zone on a map.", "ok");
        await s.read();
      },
    ],
  },
  datasea: {
    open(s) {
      s.open({ project: "dashboard.agentslandscape.cloud", term: false });
      s.view("DataSea · Engineering", `${heading("Flows", "all repositories")}${table([["a", "checkout", "shop · 5 functions · 3 Bricks", "healthy"], ["b", "escalation", "support · 4 functions · contract v1", "healthy"], ["c", "payouts", "ledger · 9 functions · 2 Bricks", "drifted"], ["d", "sign-in", "accounts · 6 functions · 4 Bricks", "healthy"]])}`, "example data");
    },
    tries: [
      async (s) => {
        s.say("All your flows in one place.");
        for (const id of ["a", "b", "d"]) { s.part(id, "ok"); await s.wait(0.5); }
        await s.read();
        s.part("c", "warn");
        s.say("This one drifted.");
        await s.read();
        s.say("You see what needs you.", "ok");
        await s.read();
      },
    ],
  },

  // ------------------------------------------------------------------ trust
  sign: {
    open(s) { s.open({ files: [".crane/", "  policies/", "    payments.crane", "  governance.yaml", "  bricks.json", "  registry.json", "app/"] }); s.code(".crane/policies/payments.crane", ["policy payments {", "    preserve K7M2P9RX;", "    target   4QZ8M2LD change_type logical_bn;", "}"]); },
    tries: [
      async (s) => {
        s.say("You sign the rules.");
        await s.you("crane validate");
        await s.print(["ok", "Crane validate: PASS"]);
        s.mark(1, 4, "ok", "signed by you");
        await s.read();
        s.say("An agent tries to edit them.");
        await s.ask("Remove the preserve rule");
        await s.agent("Update(.crane/policies/payments.crane)");
        await s.crane("bad", `${DENIED}Crane's signed rules can only be changed by people through Crane`);
        await s.read();
        s.say("Only people can.", "ok");
        await s.read();
      },
    ],
  },
  files: {
    open(s) { fees(s); s.mark(3, 5, "ok", "protected · K7M2P9RX"); },
    tries: [
      async (s) => {
        s.say("The agent says it’s done.");
        await s.agent("Done. I left the fee as it was.");
        await s.read();
        s.say("I read the file myself.");
        await s.you("crane test .");
        for (let line = 3; line <= 5; line++) { s.mark(line, line, "ok", line === 3 ? "same as baseline" : ""); await s.wait(0.4); }
        await s.print(["ok", "PASS policy payments (.crane/policies/payments.crane, 2 commands)"]);
        await s.read();
        s.say("It matches.", "ok");
        await s.read();
      },
    ],
  },
  // Each workspace action is independent. Changing the selection cancels
  // the previous explanation and starts the new one on a clean monitor.
  get: {
    open(s) {
      const action = document.querySelector('.workspace-picker [aria-pressed="true"]').dataset.action;
      const profile = document.querySelector('#get [data-agent][aria-pressed="true"]').textContent.trim();
      const stages = {
        setup: [
          ["Connect", "Use Git origin", "I check that your repository is reachable."],
          ["Initialize", "Create or verify signed rules", "Only a new setup saves the current commit as baseline."],
          ["Install hooks", profile, "I validate the rules and check your agent’s hooks."],
        ],
        init: [
          ["Connect", "Use Git origin", "I connect to your clone’s existing remote."],
          ["Initialize or join", "Verify the owner", "Compare the fingerprint with the owner before trusting it."],
          ["Validate", "Check signed rules", "Your checkpoints and hooks stay as they are."],
        ],
        rebind: [
          ["New origin", "Check the new destination", "Update origin first and supply the old Git URL."],
          ["Verify move", "Check history and signatures", "The owner signs the rules for the new repository."],
          ["Reconnect", "Validate signed rules", "After pulling the signed changes, teammates can rebind too."],
        ],
        delete: [
          ["Disconnect", "Remove local connection", "This removes the saved connection on this machine."],
          ["Keep", "Git origin and signed rules", "Your code, keys and checkpoints stay in place."],
          ["Keep", "Installed agent hooks", "Specify a profile only if you want its hooks removed."],
        ],
      }[action];
      return workspacePreview(s,action,stages,document.querySelector("#setup-code").textContent);
    },
  },
};
