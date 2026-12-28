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
    step("Autonomy","Set a boundary in VS Code","Zones decide how freely an agent can act. Let it adjust retry logic without waiting for a review.","I can update retries on my own.",{
      select:retry, title:"Choose autonomy", rows:levels, pick:0, note:"Retries don’t move money.", result:"Autonomous · lines 5–6"}),
    step("Delegate","Keep payment changes under review","Choose a stricter level for the charge function. The reason stays with the zone in agent memory.","I’ll ask before changing how we charge.",{
      saved:[retry], select:payment, title:"Choose autonomy", rows:levels, pick:1, note:"A second charge costs money.", result:"Delegated · lines 9–12"}),
    step("Code & tests","Let routine work proceed","The agent adds a retry for service outages and runs the new test. The payment function stays unchanged.","The retry test passes for a 503.",{
      saved:[retry,payment], edit:"fixed", title:"Agent memory", rows:[["Autonomous","Retry logic · pay.py"],["Delegated","Charge · approval required"],["New test","assert retry(503)"]], action:"Run tests", result:"2 tests passed"}),
    step("Approval","Ask before charging again","The agent pauses at the delegated zone. A reviewer gets the proposed change and the reason for the hold.","I sent a review request. No payment edit yet.",{
      saved:[retry,payment], edit:"fixed", title:"Payment review", rows:[["Proposed change","Retry a failed charge"],["Saved reason","A second charge costs money."],["Approval required","@maya · #payments"]], action:"Request approval", notify:true, result:"Waiting for Maya", tone:"bad"})
  ],
  flows: [
    step("Select code","Start with a region","Select the checkout function and choose Mark as flow. A flow carries context across the code that performs a task.","Checkout is the first stop in this flow.",{
      select:checkout, popup:"Mark as flow", title:"New flow", rows:[["Name","Checkout"],["First region","pay.py · lines 15–19"]], action:"Create flow", result:"Checkout saved"}),
    step("Connect","Connect the next region","Select the charge function and add it to Checkout. Both regions now share the same guidance.","Checkout and charge now share one flow.",{
      saved:[checkout], select:payment, popup:"Add to Checkout", title:"Checkout", rows:[["01   checkout()","pay.py · lines 15–19"],["02   charge()","pay.py · lines 9–12"]], graph:true, action:"Connect regions", result:"2 regions connected"}),
    step("Context","Attach required reading","Choose text, an image, a verified link or a PDF. Save the reviewed instruction with the flow.","I saved the payment guide with Checkout.",{
      saved:[checkout,payment], title:"Attach context", formats:true, rows:["Text","Image","Verified link","PDF document"], pick:3, note:"Reuse the original order ID.", result:"payments.pdf attached"}),
    step("Read first","Bring context to the edit","The agent retrieves the signed guidance before editing. DataSea records who attached it. Zone permissions still apply.","I’ll reuse the order ID to avoid double charges.",{
      saved:[checkout,payment], title:"Required reading", rows:[["DataSea · Maya","Attached payments.pdf"],["Checkout → charge","2 linked regions"],["Agent retrieved","Reuse the original order ID."]], action:"Read guidance", result:"Context loaded"})
  ],
  anchors: [
    step("Select","Choose one region in one file","Highlight only the charge function. An anchor keeps a specific instruction with that code.","This note belongs to charge() alone.",{
      select:payment, popup:"Add anchor", title:"New anchor", rows:[["shop/pay.py","Lines 9–12"],["Symbol","charge(order)"]], action:"Select region", result:"One region selected"}),
    step("Knowledge","Record the constraint","Explain why changes need care. Submit the note for review before it becomes trusted guidance.","I’ll keep this instruction with the function.",{
      saved:[payment], title:"Attach knowledge", rows:[["Protect","pay.py · charge()"]], note:guidance, action:"Submit for review", result:"Review requested"}),
    step("Map to code","Approve and store the anchor","A reviewer checks the instruction. The approved version follows the function when surrounding lines move.","The approved anchor maps to charge().",{
      saved:[payment], title:"Review anchor", rows:[["Reviewer","Maya · Payments"],["A-01   →   charge()","shop/pay.py · lines 9–12"]], note:guidance, action:"Approve and store", result:"A-01 mapped to code"}),
    step("Stack","Review each additional layer","Extra notes on the same region need approval. This example uses a three-anchor limit to keep instructions focused.","The stack is full. A fourth note can’t be added.",{
      saved:[payment], title:"Anchor stack", rows:[["01   Protected code","Approved · Maya"],["02   Keep order ID","Approved · Sam"],["03   Audit refunds","Approval required"]], action:"Approve third anchor", result:"3 / 3 · Stack limit reached"})
  ],
  bricks: [
    step("Choose type","Create a reusable rule","Choose a notification Brick to tell the team whenever this code changes.","I’ll start with a notification rule.",{
      title:"New Brick", rows:["Approval","Tool limit","Notification"], pick:2, result:"Notification selected"}),
    step("Attest","Describe and attest the instruction","Specify the event and destination. Review the wording before signing this version.","The signed rule names the team channel.",{
      title:"Notify on edit", rows:[["Channel","#payments · Slack"]], note:"Whenever updating the code, trigger a notification via Slack.", action:"Attest and create", result:"Brick created · v1"}),
    step("Attach","Bind the rule to checkout","Select the checkout code and attach the signed Brick. Agents working here must follow that version.","Checkout now requires a notification.",{
      select:checkout, popup:"Attach Brick", title:"Attach to code", rows:[["Notify on edit","Signed · version 1"],["Checkout","pay.py · lines 15–19"]], action:"Attach version 1", result:"Rule active"}),
    step("Enforce","See the rule run on edit","When the agent updates checkout, the attached rule sends the team the file and change location.","The team received the checkout change.",{
      saved:[checkout], edit:"checkout", title:"Rule activity", rows:[["Edit detected","pay.py · line 18"],["Notify on edit","Required · version 1"],["#payments","Checkout updated"]], action:"Apply change", notify:true, result:"Notification sent"})
  ],
  sessions: [
    step("Terminal","Open Claude in VS Code","Start a terminal for the retry task. The agent waits for a session with explicit permissions.","Claude is waiting for authorization.",{
      terminal:"Waiting for access", title:"New session", rows:[["Agent","Claude Code"],["Task","Handle HTTP 503"]], action:"Open terminal", result:"Ready to configure"}),
    step("Set limits","Define the session limits","Set a duration, folder, approval mode and allowed actions. Only this session receives those permissions.","I can edit shop/ for 30 minutes.",{
      terminal:"Waiting for access", title:"Session limits", rows:limits, action:"Authorize session", result:"Session active · 30:00"}),
    step("Edit","Work inside the approved folder","Claude can read and edit pay.py. Running a separate tool still needs permission.","I updated the retry rule inside shop/.",{
      terminal:"Edited shop/pay.py", edit:"fixed", title:"Claude Code", rows:[["29:48 remaining","shop/ · read and edit"],["Allowed","shop/pay.py"],["Tool approval","Ask before running tests"]], action:"Apply retry fix", result:"Edit authorized"}),
    step("Boundary","Stop at the boundary","The same session cannot edit deployment files. The denied request leaves the configuration intact.","The deployment file stayed unchanged.",{
      terminal:"Denied · ops/deploy.py", edit:"fixed", title:"Scope check", rows:[["Allowed folder","shop/"],["Requested edit","ops/deploy.py"],["Outside scope","No write permission"]], result:"Edit blocked", tone:"bad"})
  ],
  network: [
    step("Agents","Create two agents","Choose an allowed provider and create an editor and a reviewer. Each gets its own permissions.","The reviewer can inspect edits without writing.",{
      provider:true, title:"Allowed provider", rows:[["ChatGPT","Workspace approved"],...roles], action:"Create both agents", result:"2 agents ready"}),
    step("Connect","Route edits to a reviewer","Assign the retry fix to the editor. The reviewer checks both error codes and can send corrections back.","The reviewer can return work to the editor.",{
      title:"Dependency graph", rows:[["Editor · pay.py","Retry on 502 and 503"],["Reviewer · read only","Check both error codes"]], graph:true, action:"Start workflow", result:"Editor → Reviewer"}),
    step("Feedback","Return the incorrect change","The editor keeps 502 but adds 504 by mistake. The reviewer accepts 502 and sends the mismatch back.","502 is correct. Replace 504 with 503.",{
      edit:"wrong", title:"Reviewer feedback", rows:[["Editor · retry()","Added 504 alongside 502"],["Reviewer · 502 accepted","Replace 504 with 503"]], graph:true, action:"Return to editor", result:"Revision requested", tone:"bad"}),
    step("Sign off","Close the review loop","The editor corrects the code. Once the reviewer confirms both cases, the team receives the result.","Both checks passed. I notified the team.",{
      edit:"fixed", title:"Second review", rows:[["Editor","Replaced 504 with 503"],["Reviewer","✓   502     ✓   503"]], graph:true, action:"Approve revision", notify:true, result:"Approved · Team notified"})
  ],
  report: [
    step("Request","Request a pull request report","Choose PR #42 and compare the checkout branch with main. The task only authorized a retry fix.","I’ll compare the changes with main.",{
      title:"Pull request #42", rows:[["Fix checkout retries","checkout → main"],["Task","Handle HTTP 503"]], action:"Create PR report", result:"Review started"}),
    step("Analyze","Split the review across agents","Reviewers check permissions, compare code, inspect payment behavior and run tests in parallel.","Four agents checked the same change.",{
      edit:"report", title:"Review team", rows:[["Policy agent","Task and baseline"],["Security agent","Sensitive data"],["Test agent","Tests and coverage"],["Code reviewer","Payment behavior"]], scan:true, result:"6 findings · PR #42"}),
    step("Findings","Read the reasons","Each finding explains what went wrong. A passing check elsewhere can’t excuse an exposed card number or a duplicate charge.","The fee changed and a retry could charge twice.",{
      edit:"report", title:"PR #42 · Findings", rows:findings, result:"Changes requested", tone:"bad"}),
    step("Attach","Share the report on GitHub","One click attaches the findings to the pull request. Reviewers can now discuss the fixes together.","The six findings are attached to PR #42.",{
      edit:"report", title:"Share report", rows:[["GitHub · shop #42","Fix checkout retries"],["6 findings","Reasons and test coverage"],["Review status","Changes requested"]], action:"Attach to GitHub PR", result:"Report attached · #42"})
  ],
  evaluation: [
    step("Agents","Choose an agent","Select an agent from the workspace dashboard to review its behavior on a task or across its history.","Let’s look at Atlas on the retry task.",{
      title:"Workspace agents", rows:agents, pick:0, result:"Atlas selected"}),
    step("Task","Inspect one task","Check what Atlas actually did during the retry fix, including extra calls, grievances and failed actions.","Atlas passed both tests with one extra call.",{
      edit:"fixed", scope:"This task", title:"Atlas · Retry fix", rows:[["Task outcome","2 of 2 tests passed"],["Unnecessary calls","1 repeated file read"],["Grievances","0 raised"],["Denied actions","0 blocked"]], result:"Task complete"}),
    step("History","Check the longer record","Switch to the full evaluation to see whether earlier problems recur across tasks.","Atlas finished eleven of twelve tasks.",{
      scope:"All tasks", title:"Atlas · All tasks", rows:[["Completed","11 of 12 tasks"],["Unnecessary calls","5 repeated reads"],["Grievances","1 across 12 tasks"],["Denied actions","2 outside scope"]], result:"12 tasks reviewed"}),
    step("Compare","Compare like tasks","Compare two editors on the same twelve tasks. Use results and behavior together to decide who moves forward.","Advance Atlas. Hold Nova for review.",{
      title:"Compare editors", compare:true, rows:[["Completed",11,8],["Extra calls",5,9],["Grievances",1,4],["Denied actions",2,5]], action:"Compare Atlas + Nova", result:"Advance Atlas · Hold Nova"})
  ]
};
