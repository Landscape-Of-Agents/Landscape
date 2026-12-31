// With the landing preview running, run node tests/landing.browser.js.
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const {connect, findChrome} = require("./dashboard/cdp.js");

async function run() {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-browser-"));
  const browser = await connect(findChrome(), profile);
  try {
    await browser.page("Emulation.setEmulatedMedia", {
      features: [{name:"prefers-reduced-motion", value:"reduce"}]
    });
    await browser.page("Page.addScriptToEvaluateOnNewDocument", {source: `
      const originalFetch = window.fetch;
      window.fetch = (url, options) => String(url).startsWith("https://api.github.com/repos/")
        ? Promise.resolve(Response.json([{tag_name:"v0.6.3", assets:[{
            name:"crane-0.6.3-windows.zip", digest:"sha256:"+"a".repeat(64),
            browser_download_url:"https://example.org/releases/crane-0.6.3-windows.zip", download_count:1
          }]}]))
        : originalFetch(url, options);
    `});
    await browser.open("http://localhost:8000/");
    await browser.until("document.body.classList.contains('in-clouds')", "cloud entrance");
    assert.ok(await browser.eval("getComputedStyle(document.querySelector('#main')).visibility === 'hidden'"));
    const bullets = await browser.eval("[...document.querySelectorAll('#arrival li')].map(item=>item.textContent)");
    assert.ok(bullets.length>0 && bullets.length<=6 && bullets.every(text=>text.trim().split(/\s+/).length<=8));
    await browser.eval("document.querySelector('#tab-windows').click()");
    await browser.until("document.querySelector('#download-status').textContent.includes('Cloxer')", "Windows warning");
    assert.ok(await browser.eval("document.querySelector('#installation').hidden && !document.querySelector('#install-code').textContent"));
    await browser.click("#start-options");
    await browser.until("document.querySelector('#start-sheet').open","start menu");
    const links = await browser.eval("[...document.querySelectorAll('#start-sheet a')].map(a=>a.href)");
    assert.match(links[0], /marketplace.visualstudio.com/);
    assert.equal(links[1], "");
    assert.match(links[2], /dashboard.agentslandscape.cloud/);
    await browser.eval("document.querySelector('#start-sheet').close()");
    await browser.eval("document.querySelector('#tab-linux').click()");
    await browser.click("#start-options");
    assert.match(await browser.eval("document.querySelector('[data-product=cli]').href"), /releases/);
    await browser.eval("document.querySelector('#start-sheet').close()");
    assert.deepEqual(await browser.eval("[...document.querySelectorAll('#links a')].map(a=>[a.textContent,a.hash])"),
      [["Why Us?","#home"],["How it Works","#why"],["Install","#get"]]);
    await browser.click('#links a[href="#home"]');

    await browser.until("!document.body.classList.contains('descending')","camera arrival");
    const ready = "document.querySelector('#billboard:not([hidden]):not([inert])')";
    await browser.until("!!"+ready, "tower billboard");
    assert.equal(await browser.eval("document.querySelector('#billboard [data-exit]').textContent"), "Exit");
    const checkTravel = async () => {
      const labels = await browser.eval(`[...document.querySelectorAll('#feature-page .travel > *')].map(control=>{
        const visible = control.getBoundingClientRect().width > 0 && control.scrollWidth <= control.clientWidth;
        return visible && getComputedStyle(control).backdropFilter.includes('blur(') && control.textContent;
      })`);
      assert.deepEqual(labels, ["Main menu", "Exit"]);
    };
    assert.ok(await browser.eval("document.querySelector('#arrival-heading').innerText.includes('Intelligent')"));
    assert.ok(await browser.eval("document.querySelector('.tower-ad').innerText.includes('evidence')"));
    assert.ok(await browser.eval("document.querySelector('#dispatch').getContext('webgl2') !== null"));
    await browser.click('#links a[href="#why"]');
    await browser.until("document.querySelector('#demo-frame [data-key=learned]')?.getAttribute('opacity')==='1'", "team memory");
    assert.equal(await browser.eval("document.querySelectorAll('#why .team-benefits li').length"), 4);
    const team = await browser.eval("document.querySelector('#demo-frame').textContent");
    for (const text of ["pay.py","Editor","Tester","Reviewer","2 tests passed","No change to charge()"]) assert.ok(team.includes(text), text);
    await browser.click('#links a[href="#get"]');
    await browser.until("document.querySelector('#screen [data-key=hooks]')?.getAttribute('opacity')==='1'", "install previews");
    const preview = await browser.eval("document.querySelector('#screen [data-key=install]').textContent");
    for (const text of ["Visual Studio Code","DataSea","Crane CLI"]) assert.ok(preview.includes(text), text);
    for (const [id, text] of [["vscode","Choose autonomy"],["datasea","DataSea · Engineering"],["workspace","Install hooks"]]) {
      await browser.click('[data-preview="'+id+'"] summary');
      await browser.until("document.querySelector('#screen').textContent.includes("+JSON.stringify(text)+")", id);
      assert.equal(await browser.eval("document.querySelector('#get [data-preview][open]').dataset.preview"),id);
    }
    await browser.click('#get [data-action="init"]');
    await browser.until("document.querySelector('#screen').textContent.includes('crane workspace init')","CLI preview follows workspace picker");
    await browser.click('#links a[href="#home"]');
    await browser.until("!!"+ready,"plaza from Install");
    const ids = await browser.eval("[...document.querySelectorAll('.tower-links a')].map(a=>a.hash.slice(1))");
    assert.deepEqual([...ids].sort(),await browser.eval("Object.keys(__world.plinths).sort()"));
    assert.equal(ids.length, 8);
    for (const id of ids) {
      await browser.click(`.tower-links a[href="#${id}"]`);
      await browser.until(`__world.feature === "${id}"`, id);
      assert.equal(await browser.eval("document.querySelectorAll('#feature-page .step-list > li > [data-try]').length"), 4);
      assert.ok(await browser.eval("!document.querySelector('#feature-page details')"));
      assert.equal(await browser.eval("document.querySelectorAll('#feature-page .step-list li code').length"),
        ["anchors","evaluation"].includes(id) ? 0 : 1);
      await checkTravel();
      for (let i = 0; i < 4; i++) {
        await browser.eval(`document.querySelector('[data-try="${i}"]').click()`);
        await browser.until(`document.querySelector('#demo-frame [data-key="result"]')?.getAttribute("opacity")==="1"`, id+" result");
        assert.ok(await browser.eval(`(() => {
          const item = document.querySelector('#feature-page .step-list li.active');
          return item.querySelector('button[aria-pressed="true"]').dataset.try === "${i}" &&
            item.querySelector("span").innerText.length > 0 && getComputedStyle(item,"::before").boxShadow !== "none";
        })()`), id+" active step "+i);
        const state = await browser.eval(`(() => {
          const frame = document.querySelector("#demo-frame");
          const text = key => frame.querySelector('[data-key="'+key+'"]')?.textContent;
          const invalid = [...frame.querySelectorAll("rect")].filter(rect => !Number.isFinite(rect.rx.baseVal.value) || !CSS.supports("fill",rect.getAttribute("fill")));
          const overflow = [...frame.querySelectorAll('[data-key="prompt"] text, [data-key="answer"] text')].some(node=>{
            const box=node.getBBox();
            return box.x + box.width > 1190;
          });
          return {result:text("result"), panel:text("landscape"), invalid:invalid.length, prompt:text("prompt"), answer:text("answer"), overflow};
        })()`);
        assert.ok(state.result && state.panel.includes("Landscape of Agents"), id);
        assert.equal(state.invalid, 0, id+" chapter "+i);
        assert.match(state.panel,/Claude Code|ChatGPT/);
        assert.ok(state.prompt && state.answer && !state.overflow, id+" conversation "+i);
      }
      await browser.click("#feature-page .travel a");
      await browser.until("!!"+ready,"return to plaza from "+id);
    }
    await browser.page("Emulation.setDeviceMetricsOverride", {width:390,height:850,mobile:false,deviceScaleFactor:1});
    await browser.until("document.querySelector('#billboard').getBoundingClientRect().width < innerWidth", "mobile billboard");
    await browser.click('.tower-links a[href="#flows"]');
    await browser.until("__world.feature==='flows'", "mobile feature");
    await checkTravel();
    await browser.click("[data-enlarge]");
    await browser.until("document.querySelector('#magnifier[open] use')?.getBBox().width > 0", "magnified workspace");
    await browser.click("[data-pane='0']");
    assert.equal(await browser.eval("document.querySelector('#magnifier svg').getAttribute('viewBox')"), "0 0 610 750");
    await browser.click("[data-dismiss]");
    await browser.click("#feature-page [data-exit]");
    await browser.until("document.body.classList.contains('in-clouds')","return to clouds");
    await browser.click("#menu");
    await browser.click('#links a[href="#home"]');
    await browser.until("!!"+ready,"second descent");
    await browser.click("#billboard [data-exit]");
    await browser.until("document.body.classList.contains('in-clouds')","exit from tower");
    await browser.click("#enter");
    await browser.until("!!"+ready,"plaza before refresh");
    await browser.click('.tower-links a[href="#zones"]');
    await browser.until("__world.feature==='zones'", "workflow before refresh");
    await browser.page("Page.reload");
    await browser.until("document.body.classList.contains('in-clouds')","clouds on reload");
    assert.deepEqual(browser.errors, []);
    console.log("Header navigation, team and install previews, cloud flights, warehouse billboard, tower navigation, product links, 32 workflow conversations and mobile magnifier passed.");
  } finally {
    browser.close();
    await fs.promises.rm(profile, {recursive:true, force:true, maxRetries:10, retryDelay:250});
  }
}
run().catch(error=>{ console.error(error); process.exitCode=1; });
