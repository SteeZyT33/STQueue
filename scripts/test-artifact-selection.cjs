// Optional UI regression test. Use Playwright and Chrome. Every request is intercepted.
const assert = require("node:assert/strict");
const { chromium } = require("playwright");
const { resolve } = require("node:path");

const now = Math.floor(Date.now()/1000), day = 86400;
const repo = "example/build", readOnly = "example/other";
const state = { revision:"fixture", updated:now, local_at:now, notes:[], inventories:[
  { repo, rid:1, managed:true, complete:true },
  { repo:readOnly, rid:2, managed:false, complete:true }
]};
function artifact(id, overrides={}) {
  return { repo, rid:1, id, name:"package-"+id, source:"github", run:id+80,
    created:now-10*day, expires:now+4*day, bytes:1024, verified:true, ...overrides };
}
const items = [
  artifact(1,{created:now-day, verified:false}),
  artifact(2,{created:now-2*day}),
  artifact(3,{source:"local", stamp:"t", pr:7,runner:"runner-win",family:"STQ-DEV01-WIN-01"}),
  artifact(4,{repo:readOnly, rid:2, verified:false}),
  artifact(5,{source:"archive",verified:false}),
  ...Array.from({length:112},(_,i)=>artifact(6+i))
];
const assets = new Map([
  ["/artifacts","artifacts/index.html"],["/artifacts.js","artifacts/view.js"],
  ["/artifacts.css","artifacts/style.css"],["/style.css","style.css"],["/inspect.js","inspect.js"]
]);

(async()=>{
  const browser=await chromium.launch({channel:"chrome",headless:true});
  try {
    const page=await browser.newPage({viewport:{width:1250,height:820}});
    page.setDefaultTimeout(5000);
    const errors=[], previews=[];
    page.on("pageerror",e=>errors.push(e.message));
    await page.route("**/*",route=>{
      const req=route.request(), path=new URL(req.url()).pathname;
      if(req.method()!=="GET"){
        const data=req.postDataJSON();
        if(path!=="/api/artifacts"||data.action!=="Preview"){
          errors.push("Unexpected write");return route.abort();
        }
        previews.push(data.ids);
        return route.fulfill({json:{repo,source:"github",bytes:1024,count:1,token:"fixture"}});
      }
      if(assets.has(path))return route.fulfill({path:resolve(__dirname,"../src",assets.get(path))});
      if(path==="/api/artifacts/state")return route.fulfill({json:state});
      if(path==="/api/artifacts")return route.fulfill({json:{revision:state.revision,items}});
      return route.fulfill({status:404});
    });
    await page.goto("http://fixture.invalid/artifacts");
    const pick=id=>page.getByRole("checkbox",{name:"Select package-"+id+" run "+(id+80),exact:true});
    const reason=()=>page.locator("#reason").textContent();
    const review=page.locator("#review");
    await pick(1).check();
    assert.match(await reason(),/Protected/);
    assert(await review.isDisabled());
    await pick(1).uncheck();
    await page.getByText("package-2",{exact:true}).click();
    assert(await pick(2).isChecked());
    assert.match(await reason(),/Recent/);
    await pick(6).check();
    assert.match(await page.locator("#selection").textContent(),/2 of 100 selected.*2.0 KiB/);
    assert(await review.isDisabled());
    await page.locator("#keepEligible").click();
    assert(await pick(6).isChecked()&&!await pick(2).isChecked());
    const localRow=pick(3).locator("xpath=ancestor::tr");
    assert.match(await localRow.innerText(),/STQ-DEV01-WIN-01/);
    assert.doesNotMatch(await localRow.innerText(),/runner-win/);
    await pick(3).check();
    assert.match(await reason(),/one repository and storage/);
    assert(await review.isDisabled());
    await pick(3).uncheck();
    await review.click();
    await page.locator("#confirm[open]").waitFor();
    assert.deepEqual(previews,[[5]]);
    assert(await page.locator("#remove").isDisabled());
    await page.locator("#cancel").click();
    await page.locator("#clear").click();
    await pick(5).check();
    assert.match(await reason(),/archives/);
    assert(await review.isDisabled());
    await page.locator("#clear").click();
    await page.getByText("package-1",{exact:true}).dblclick();
    await page.getByRole("button",{name:"Close run details"}).click();
    await page.locator("#repo").selectOption(readOnly);
    await pick(4).press("Space");
    assert(await pick(4).isChecked());
    assert(await review.isHidden());
    await page.locator("#repo").selectOption(repo);
    await page.locator("[data-source=github]").click();
    await page.locator("#ready").check();
    for(let n=0;n<2;n++){
      await page.locator("#all").check();
      await page.locator("#next").click();
    }
    assert.match(await page.locator("#selection").textContent(),/100 of 100/);
    assert(await page.locator("#files input").first().isDisabled());
    await page.locator("#clear").click();
    await page.locator("#oldest").click();
    assert.match(await page.locator("#selection").textContent(),/100 of 100/);
    await page.setViewportSize({width:390,height:844});
    assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    state.revision="updated";
    await page.waitForFunction(()=>document.getElementById("clear").hidden);
    assert(await review.isDisabled());
    assert.deepEqual(errors,[]);
    console.log("Artifact selection, eligibility, limits, run details and revision reset passed.");
  } finally { await browser.close() }
})().catch(error=>{console.error(error);process.exitCode=1});
