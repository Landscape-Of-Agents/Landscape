// Illustrative workspace snapshots. Each chapter can also play on its own.
const retry = [5, 6], payment = [9, 12], checkout = [15, 19];
const step = (tab, heading, detail, speech, scene) =>
  ({ tab, heading, detail, speech, tone:"ok", ...scene });
const levels = ["Autonomous", "Delegated", "Assisted", "Observe"];
const guidance = "the code is critical and must never be changed";
const roles = [["Editor", "Edit pay.py · retry rules"], ["Reviewer", "Read code and check tests"]];
const limits = [["Duration","30 minutes"], ["Allowed folder","shop/"], ["Approval","Ask before running tools"], ["Actions","Read and edit · no push"]];
const findings = [
  ["Task violation", "Edited fees outside the task."],
  ["Baseline change", "Fee rose from 3% to 5%."],
  ["Vulnerability", "Logs expose a card number."],
  ["Test failure", "503 did not trigger a retry."],
  ["Semantic bug", "Retry can charge twice."],
  ["Verification coverage", "4 of 6 paths tested · no refunds."]
];
const agents = [["Atlas","12 tasks · Python editor"],["Nova","12 tasks · Python editor"],["Iris","8 tasks · Reviewer"]];
export const stories = {
  zones: [
    step("Autonomy","Set autonomy in VS Code","Allow retries in the editor or request a zone from the dashboard.","I can update retries on my own.",{
      select:retry, title:"Choose autonomy", rows:levels, pick:0, note:"Retries don’t move money.", result:"Autonomous · lines 5–6"}),
    step("Delegate","Require payment review","An admin signs dashboard changes locally. Agents remember why charges need review.","I’ll ask before changing how we charge.",{
      command:"crane governance sign",
      saved:[retry], select:payment, title:"Choose autonomy", rows:levels, pick:1, note:"A second charge costs money.", result:"Delegated · lines 9–12"}),
    step("Code & tests","Let routine edits proceed","The agent adds a 503 retry and tests it without touching payments.","The retry test passes for a 503.",{
      saved:[retry,payment], edit:"fixed", title:"Agent memory", rows:[["Autonomous","Retry logic · pay.py"],["Delegated","Charge · approval required"],["New test","assert retry(503)"]], action:"Run tests", result:"2 tests passed"}),
    step("Approval","Pause before charging again","The reviewer sees the proposed change and the risk of charging twice.","I sent a review request. No payment edit yet.",{
      saved:[retry,payment], edit:"fixed", title:"Payment review", rows:[["Proposed change","Retry a failed charge"],["Saved reason","A second charge costs money."],["Approval required","@maya · #payments"]], action:"Request approval", notify:true, result:"Waiting for Maya", tone:"bad"})
  ],
  flows: [
    step("Select code","Start with a function","Select checkout() in VS Code and mark it as a flow.","Checkout is the first stop in this flow.",{
      select:checkout, popup:"Mark as flow", title:"New flow", rows:[["Name","Checkout"],["First region","pay.py · lines 15–19"]], action:"Create flow", result:"Checkout saved"}),
    step("Connect","Follow the calls","Connect charge() to checkout() so they share context.","Checkout and charge now share one flow.",{
      command:"crane flow trace --from shop/pay.py:checkout --flow checkout",
      saved:[checkout], select:payment, popup:"Add to Checkout", title:"Checkout", rows:[["01   checkout()","pay.py · lines 15–19"],["02   charge()","pay.py · lines 9–12"]], graph:true, action:"Connect regions", result:"2 regions connected"}),
    step("Context","Attach required reading","Add text, an image, a verified link or a PDF. DataSea records who added it.","I saved the payment guide with Checkout.",{
      saved:[checkout,payment], title:"Attach context", formats:true, rows:["Text","Image","Verified link","PDF document"], pick:3, note:"Reuse the original order ID.", result:"payments.pdf attached"}),
    step("Read first","Check each revision","Compare changes with the approved flow. The agent reads its guidance and follows zone limits.","I’ll reuse the order ID to avoid double charges.",{
      saved:[checkout,payment], title:"Required reading", rows:[["DataSea · Maya","Attached payments.pdf"],["Checkout → charge","2 linked regions"],["Agent retrieved","Reuse the original order ID."]], action:"Read guidance", result:"Context loaded"})
  ],
  anchors: [
    step("Select","Select one code region","Highlight charge() to bind a note to that function alone.","This note belongs to charge() alone.",{
      select:payment, popup:"Add anchor", title:"New anchor", rows:[["shop/pay.py","Lines 9–12"],["Symbol","charge(order)"]], action:"Select region", result:"One region selected"}),
    step("Knowledge","Explain the constraint","Record why the payment code must stay unchanged.","I’ll keep this instruction with the function.",{
      saved:[payment], title:"Attach knowledge", rows:[["Protect","pay.py · charge()"]], note:guidance, action:"Submit for review", result:"Review requested"}),
    step("Map to code","Review the meaning","Reviewers approve the note and any changes to its meaning. It follows the code as lines move.","The approved anchor maps to charge().",{
      saved:[payment], title:"Review anchor", rows:[["Reviewer","Maya · Payments"],["A-01   →   charge()","shop/pay.py · lines 9–12"]], note:guidance, action:"Approve and store", result:"A-01 mapped to code"}),
    step("Stack","Limit stacked notes","Each new layer needs approval. Here, three anchors fill the limit.","The stack is full. A fourth note can’t be added.",{
      saved:[payment], title:"Anchor stack", rows:[["01   Protected code","Approved · Maya"],["02   Keep order ID","Approved · Sam"],["03   Audit refunds","Approval required"]], action:"Approve third anchor", result:"3 / 3 · Stack limit reached"})
  ],
  bricks: [
    step("Choose type","Choose a notification rule","Create a reusable Brick for checkout changes.","I’ll start with a notification rule.",{
      title:"New Brick", rows:["Approval","Tool limit","Notification"], pick:2, result:"Notification selected"}),
    step("Attest","Test and sign the draft","Set the event and Slack channel. Test the draft before activating it.","The signed rule names the team channel.",{
      command:"crane brick test notify-checkout --target zone:payments",
      title:"Notify on edit", rows:[["Channel","#payments · Slack"]], note:"Whenever updating the code, trigger a notification via Slack.", action:"Attest and create", result:"Brick created · v1"}),
    step("Attach","Attach the signed version","Pin the rule to a zone or flow so agents must follow it.","Checkout now requires a notification.",{
      select:checkout, popup:"Attach Brick", title:"Attach to code", rows:[["Notify on edit","Signed · version 1"],["Checkout","pay.py · lines 15–19"]], action:"Attach version 1", result:"Rule active"}),
    step("Enforce","Notify the team","A checkout edit sends the file and changed lines to Slack.","The team received the checkout change.",{
      saved:[checkout], edit:"checkout", title:"Rule activity", rows:[["Edit detected","pay.py · line 18"],["Notify on edit","Required · version 1"],["#payments","Checkout updated"]], action:"Apply change", notify:true, result:"Notification sent"})
  ],
  sessions: [
    step("Terminal","Open Claude in VS Code","Claude waits for permission to start the retry fix.","Claude is waiting for authorization.",{
      terminal:"Waiting for access", title:"New session", rows:[["Agent","Claude Code"],["Task","Handle HTTP 503"]], action:"Open terminal", result:"Ready to configure"}),
    step("Set limits","Set session limits","Choose the duration, allowed files, actions and approval mode.","I can edit shop/ for 30 minutes.",{
      command:"crane session start --agent claude --task MER-184 --scope 'shop/**' --ttl 30m",
      terminal:"Waiting for access", title:"Session limits", rows:limits, action:"Authorize session", result:"Session active · 30:00"}),
    step("Edit","Work within scope","Claude can edit pay.py in shop/ for 30 minutes. Other tools need approval.","I updated the retry rule inside shop/.",{
      terminal:"Edited shop/pay.py", edit:"fixed", title:"Claude Code", rows:[["29:48 remaining","shop/ · read and edit"],["Allowed","shop/pay.py"],["Tool approval","Ask before running tests"]], action:"Apply retry fix", result:"Edit authorized"}),
    step("Boundary","Check the finished work","Compare edits with the task. An attempt to change deployment files was blocked.","The deployment file stayed unchanged.",{
      terminal:"Denied · ops/deploy.py", edit:"fixed", title:"Scope check", rows:[["Allowed folder","shop/"],["Requested edit","ops/deploy.py"],["Outside scope","No write permission"]], result:"Edit blocked", tone:"bad"})
  ],
  network: [
    step("Agents","Assign distinct roles","Choose an allowed provider. Only the editor can write code.","The reviewer can inspect edits without writing.",{
      command:"crane network init --preset review",
      provider:true, title:"Allowed provider", rows:[["ChatGPT","Workspace approved"],...roles], action:"Create both agents", result:"2 agents ready"}),
    step("Connect","Choose who can talk","Connect the editor and reviewer. Messages never grant extra access.","The reviewer can return work to the editor.",{
      title:"Dependency graph", rows:[["Editor · pay.py","Retry on 502 and 503"],["Reviewer · read only","Check both error codes"]], graph:true, action:"Start workflow", result:"Editor → Reviewer"}),
    step("Feedback","Send back a correction","The reviewer keeps 502 and asks the editor to replace 504 with 503.","502 is correct. Replace 504 with 503.",{
      edit:"wrong", title:"Reviewer feedback", rows:[["Editor · retry()","Added 504 alongside 502"],["Reviewer · 502 accepted","Replace 504 with 503"]], graph:true, action:"Return to editor", result:"Revision requested", tone:"bad"}),
    step("Sign off","Confirm the fix","The reviewer checks both cases before the team gets notified.","Both checks passed. I notified the team.",{
      edit:"fixed", title:"Second review", rows:[["Editor","Replaced 504 with 503"],["Reviewer","✓   502     ✓   503"]], graph:true, action:"Approve revision", notify:true, result:"Approved · Team notified"})
  ],
  report: [
    step("Request","Compare the pull request","Check PR #42 against its base branch, main. Only retries were in scope.","I’ll compare the changes with main.",{
      command:"crane verify --pr --base main --head HEAD --report review.json",
      title:"Pull request #42", rows:[["Fix checkout retries","checkout → main"],["Task","Handle HTTP 503"]], action:"Create PR report", result:"Review started"}),
    step("Analyze","Run parallel checks","Four agents check scope, security, tests and payment behavior.","Four agents checked the same change.",{
      edit:"report", title:"Review team", rows:[["Policy agent","Task and baseline"],["Security agent","Sensitive data"],["Test agent","Tests and coverage"],["Code reviewer","Payment behavior"]], scan:true, result:"6 findings · PR #42"}),
    step("Findings","Inspect six findings","Each issue has a reason, from exposed card data to a possible double charge.","The fee changed and a retry could charge twice.",{
      edit:"report", title:"PR #42 · Findings", rows:findings, result:"Changes requested", tone:"bad"}),
    step("Attach","Share or verify offline","Attach the findings to GitHub in one click or save the report for offline verification.","The six findings are attached to PR #42.",{
      edit:"report", title:"Share report", rows:[["GitHub · shop #42","Fix checkout retries"],["6 findings","Reasons and test coverage"],["Review status","Changes requested"]], action:"Attach to GitHub PR", result:"Report attached · #42"})
  ],
  evaluation: [
    step("Agents","Choose an agent","Open Atlas on the dashboard to review its retry fix.","Let’s look at Atlas on the retry task.",{
      title:"Workspace agents", rows:agents, pick:0, result:"Atlas selected"}),
    step("Task","Inspect the task","Check failures, grievances and unnecessary calls. Atlas passed both tests but repeated a read.","Atlas passed both tests with one extra call.",{
      edit:"fixed", scope:"This task", title:"Atlas · Retry fix", rows:[["Task outcome","2 of 2 tests passed"],["Unnecessary calls","1 repeated file read"],["Grievances","0 raised"],["Denied actions","0 blocked"]], result:"Task complete"}),
    step("History","Review task history","Atlas completed 11 of 12 tasks. Check whether problems recur.","Atlas finished eleven of twelve tasks.",{
      scope:"All tasks", title:"Atlas · All tasks", rows:[["Completed","11 of 12 tasks"],["Unnecessary calls","5 repeated reads"],["Grievances","1 across 12 tasks"],["Denied actions","2 outside scope"]], result:"12 tasks reviewed"}),
    step("Compare","Compare the same work","Compare outcomes and extra calls across 12 tasks before advancing Atlas or Nova.","Advance Atlas. Hold Nova for review.",{
      title:"Compare editors", compare:true, rows:[["Completed",11,8],["Extra calls",5,9],["Grievances",1,4],["Denied actions",2,5]], action:"Compare Atlas + Nova", result:"Advance Atlas · Hold Nova"})
  ]
};
