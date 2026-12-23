// Optional browser checks for the Board with Playwright. No collector, credentials or network needed.
const assert=require("node:assert/strict");
const {readFileSync}=require("node:fs");
const {resolve,extname}=require("node:path");
const {chromium}=require("playwright");
const origin="http://127.0.0.1:47871",api="example/api",web="example/web",src=resolve(__dirname,"../src");
const now=()=>Math.floor(Date.now()/1000);
const files={"/":"index.html","/attention.js":"attention/view.js","/focus.js":"attention/focus.js","/focus.css":"attention/focus.css",
  "/plex-mono-400.woff2":"fonts/plex-mono-400.woff2","/plex-mono-700.woff2":"fonts/plex-mono-700.woff2","/vt323.woff2":"fonts/vt323.woff2"};
const types={".html":"text/html",".js":"text/javascript",".css":"text/css",".woff2":"font/woff2"};
const csp="default-src 'self'; base-uri 'none'; object-src 'none'; form-action 'none'";

function failure(pr,test,extra={}){
  const run=800+pr,job={id:run*10,name:"unit tests",run_id:run,attempt:1,runner:"w1",self_hosted:true,step:"Run tests",
    url:`https://github.com/${api}/actions/runs/${run}/job/${run*10}`,confidence:"Medium",diagnosis:test?"Pytest failure":"Inconclusive",
    lead:{test,signals:["assertion failed"],previous_green:pr===43?{run_id:700,same_commit:true}:null}};
  return {id:"item"+pr,kind:"recovery",source:"GitHub Actions",repo:api,pr,pr_url:`https://github.com/${api}/pull/${pr}`,sha:"f".repeat(40),
    branch:"topic-"+pr,run_id:run,attempt:1,workflow:"CI",title:"unit tests failed",evidence:"1 failed pytest case.",next:"Inspect the test.",
    since:now()-60*pr,url:`https://github.com/${api}/actions/runs/${run}/attempts/1`,jobs:[job],...extra};
}
const run=(repo,outcome,extra={})=>({repo,workflow:"CI",branch:"main",pr:null,end:now()-600,id:1,attempt:1,outcome,result:outcome==="failed"?"failure":"success",...extra});
function fixture(items=[],runs=[run(api,"passed"),run(web,"passed")]){
  const repos=[api,web],t=now(),pool={busy:0,idle:1,offline:0,total:1,unclaimed:1,waiting:0};
  return {status:{version:"test",schema:1,github_at:t,repos,audit_saved:true,notices:[],error:false,series:[],jobs:[],runs:[],waiting:[],running:[],
    host:{name:"PC"},agent_counts:{paused:0},catchup_rev:"r1",job_totals:{},capacity:{advice:"ready",reason:"Room for another build",samples:3,linux:pool,windows:pool},
    current:{time:t,cpu_pct:38,ram_used_pct:61,disk_busy_pct:4,disk_free_gib:212,waiting:0,stale:false},
    runners:[{id:1,repo:api,name:"w1",online:true,busy:false,os:"Windows"}],
    attention:{schema:1,checked:t,github_at:t,stale:false,repos,notes:[],items}},
    catchup:{schema:1,revision:"r1",seq:1,runs}};
}
async function open(browser,data,width=1280){
  const page=await browser.newPage({viewport:{width,height:900}});
  page.errors=[];page.data=data;page.down=false;page.setDefaultTimeout(4500);
  page.on("pageerror",e=>page.errors.push(e.message));
  page.on("console",m=>{if(/Content Security Policy/.test(m.text()))page.errors.push(m.text())});
  await page.route("**/*",route=>{
    const url=new URL(route.request().url());
    if(url.origin!==origin)return route.abort();
    if(url.pathname.startsWith("/api/")){
      if(page.down)return route.abort();
      const json=url.pathname==="/api/status"?page.data.status:url.pathname==="/api/catchup"?page.data.catchup:{};
      return route.fulfill({json});
    }
    const file=files[url.pathname]||url.pathname.slice(1);
    try{return route.fulfill({body:readFileSync(resolve(src,file)),contentType:types[extname(file)],headers:{"content-security-policy":csp}})}
    catch{return route.fulfill({status:404})}
  });
  await page.goto(origin+"/");
  return page;
}
const heading=(page,text)=>page.waitForFunction(t=>document.querySelector("#board h1")?.textContent===t,text);
const tests={
  async "groups the same test and ranks the shared one first"(b){
    const other=failure(44,null),page=await open(b,fixture([other,failure(43,"tests/a.py::test_name"),failure(47,"tests/a.py::test_name")]));
    await heading(page,"Main is green. 2 problems need you.");
    assert.deepEqual(await page.locator(".bd-row b").allTextContents(),["test_name","unit tests failed"]);
    assert.match(await page.locator(".bd-verdict p").textContent(),/^Start here: test_name fails on #43 and #47\.$/);
    assert.equal(await page.locator(".bd-why h3").textContent(),"The same test failed on 2 PRs.");
    assert.equal(await page.locator(".bd-job a").count(),2);
    await page.fill(".bd-prompt input","why #44");await page.keyboard.press("Enter");
    assert.equal(await page.locator(".bd-why h3").textContent(),"STQ could not identify the cause.");
    await page.fill(".bd-prompt input","999");await page.keyboard.press("Enter");
    assert.match(await page.locator(".bd-prompt output").textContent(),/No open problem matches/);
    return page;
  },
  async "keeps selection and keyboard focus while polling"(b){
    const page=await open(b,fixture([failure(43,"a.py::one"),failure(44,"a.py::two")]));
    await page.locator(".bd-row").nth(1).click();
    page.data.status.current.cpu_pct=77;page.data.status.attention.items[0].evidence="Changed";
    await page.getByText("77%").waitFor();
    assert.equal(await page.evaluate(()=>document.activeElement.className),"bd-row");
    assert.equal(await page.locator(".bd-row[aria-pressed=true] b").textContent(),"two");
    return page;
  },
  async "shows Go build only when everything was checked"(b){
    const page=await open(b,fixture());
    await heading(page,"Go build.");
    page.data.status.catchup_rev="r2";
    await heading(page,"No alarms.");
    assert.match(await page.locator(".bd-clear").textContent(),/Run history is not up to date/);
    page.data.catchup.revision="r2";
    await heading(page,"Go build.");
    page.data.status.attention.notes=[api+" · Waiting for the PR scan."];
    await heading(page,"No alarms.");
    page.data.status.runners[0].online=false;
    await page.waitForFunction(()=>!document.querySelector(".bd-clear h1"));
    return page;
  },
  async "counts runners that share an ID in different repositories"(b){
    const data=fixture();
    data.status.runners.push({id:1,repo:web,name:"w2",online:true,busy:false,os:"Linux"});
    const page=await open(b,data);
    await heading(page,"Go build.");
    assert.match(await page.locator(".bd-clear").textContent(),/2 of 2 online/);
    return page;
  },
  async "never reports green without a result"(b){
    const page=await open(b,fixture([],[run(api,"passed")]));
    await heading(page,"No alarms.");
    assert.match(await page.locator(".bd-clear").textContent(),/No result in the last 24 hours for web/);
    return page;
  },
  async "reports a red default branch, ignoring cancelled runs"(b){
    const page=await open(b,fixture([failure(0,null,{pr:null,branch:"main"})],
      [run(api,"passed",{end:now()-900}),run(api,"failed"),run(api,"other",{result:"cancelled",end:now()-60}),run(web,"passed")]));
    await heading(page,"Main is red in api. One problem needs you.");
    return page;
  },
  async "keeps the last snapshot when the collector stops"(b){
    const page=await open(b,fixture([failure(43,"a.py::one")]));
    await page.locator(".bd-row").waitFor();page.down=true;
    await heading(page,"STQ is disconnected.");
    assert.equal(await page.locator(".bd-row b").textContent(),"one");
    page.down=false;page.data.status.current.time=now();
    await heading(page,"Main is green. One problem needs you.");
    return page;
  },
  async "marks stale data and never clears it"(b){
    const data=fixture();data.status.attention.stale=true;
    const page=await open(b,data);
    await heading(page,"This data is out of date.");
    return page;
  },
  async "asks for a repository when none is monitored"(b){
    const data=fixture();data.status.repos=[];data.status.attention.repos=[];
    const page=await open(b,data);
    await heading(page,"Add a repository to start.");
    return page;
  },
  async "snoozing hides the problem and says so"(b){
    const page=await open(b,fixture([failure(43,"a.py::one")]));
    await page.getByRole("button",{name:"Snooze 1h"}).click();
    await heading(page,"Main is green. Nothing new needs you.");
    assert.equal(await page.locator(".bd-link").textContent(),"1 snoozed");
    return page;
  },
  async "fits a phone and hands over to the other pages"(b){
    const page=await open(b,fixture([failure(43,"a.py::one")]),390);
    await page.locator(".bd-row").waitFor();
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    await page.click("#liveLink");await page.locator("#focus .fq-shell").waitFor();
    assert.equal(await page.locator("#board").isVisible(),false);
    await page.click("#detailsLink");await page.locator("#fullDashboard").waitFor();
    await page.click("#briefLink");await page.locator(".bd-row").waitFor();
    return page;
  },
  async "Details opens on the failures and Inbox splits unrelated ones"(b){
    const data=fixture([failure(44,null),failure(43,"a.py::one"),failure(47,"a.py::one")]),end=now()-90000;
    const job=(id,name)=>({id:id*10,run_id:id,attempt:1,repo:api,job:name,workflow:"CI",branch:"topic",pr:43,sha:"f".repeat(40),
      runner:"w1",status:"failure",result:"failure",duration_s:60,end,step:"Run tests",url:`https://github.com/${api}/actions/runs/${id}/job/${id}0`,
      diagnosis:{title:name+" broke",confidence:"High",source:"log",evidence:"1 failed",next:"Inspect it."},similar:0});
    const failures=[job(901,"first"),job(902,"second")];
    Object.assign(data.status,{jobs:failures,runs:failures,job_totals:{},diagnostics:{persistent:true,jobs:2,runs:2,pending:0,missing:0,warning:"",doctor:[],failures}});
    const page=await open(b,data);
    await page.locator(".bd-row").first().waitFor();
    await page.click("#detailsLink");
    await page.locator("#caseDetails h2",{hasText:"first broke"}).waitFor();
    await page.locator("#caseList button").nth(1).click();
    assert.match(await page.locator("#caseDetails").innerText(),/second broke/);
    assert.equal(await page.locator("dialog[open]").count(),0);
    const date=new Date(end*1000),day=[date.getMonth()+1,date.getDate()].map(n=>String(n).padStart(2,"0")).join("/");
    const row=page.locator("#completed tr").first();
    assert.ok((await row.innerText()).includes(day));
    await row.locator("td").last().click();
    await page.locator("#runDetails[open]").waitFor();
    const groups=await page.evaluate(items=>Focus.groups(items).map(g=>[g.title,g.rows.length]),data.status.attention.items);
    assert.deepEqual(groups.sort(),[["one",2],["unit tests failed",1]]);
    return page;
  }
};
(async()=>{
  const browser=await chromium.launch();let bad=0;
  try{
    await Promise.all(Object.entries(tests).map(async([name,test])=>{
      try{const page=await test(browser);assert.deepEqual(page.errors,[]);console.log("ok   "+name)}
      catch(e){bad++;console.log("FAIL "+name+"\n"+e.message)}
    }));
  }finally{await browser.close()}
  process.exitCode=bad?1:0;
})();
