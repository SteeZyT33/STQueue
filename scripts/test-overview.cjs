// Optional regression checks with Playwright and Chrome. No collector, credentials or network needed.
const assert = require("node:assert/strict");
const { chromium } = require("playwright");
const { resolve } = require("node:path");
const origin="http://127.0.0.1:47871",repo="example/build",other="example/web";
const now=Math.floor(Date.now()/1000);
const job={repo,id:23,run_id:45,attempt:1,workflow:"CI",job:"Compile",status:"in_progress",
  runner:"Worker",runner_id:1,sha:"f".repeat(40),pr:12,branch:"test",percent:51,progress:"~51%",duration_s:120,
  wait_s:12,eta:"~01:56",url:"https://github.com/example/build/actions/runs/45/job/23"};
const review={id:"risk",kind:"decision",intent:"review",source:"Agent access",repo,since:now,
  title:"Review access · Agent",evidence:"Broad access",next:"Check the scope"};
function disk(pr,overrides={}){
  return {id:"item"+pr,repo,since:now-60,kind:"recovery",pr,source:"GitHub Actions",title:"test failed",
    sha:job.sha,run_id:10,author:"writer",evidence:"Private checkout /home/runner/secret · @untrusted",workflow:"CI",next:"Check the volume",pr_url:"https://github.com/example/build/pull/"+pr,
    jobs:[{id:pr,name:"test",runner:"GitHub Actions "+pr,confidence:"High",diagnosis:"Disk space exhausted",
      url:"https://github.com/example/build/actions/runs/10/job/"+pr,...overrides}]};
}
function fixture(){
  const repos=[repo,other];
  return {schema:1,github_at:now,repos,audit_saved:true,notices:[],jobs:[],runs:[],
    agent_counts:{paused:0},current:{time:now,busy:1,waiting:1,cpu_pct:23,ram_used_pct:40,disk_busy_pct:0},
    attention:{schema:1,checked:now,github_at:now,repos,notes:[other+" · Waiting for the PR scan."],
      reporting:{enabled:[],recent:[]},investigations:{cases:[{repo,pr:1,fresh:true}]},
      items:[review,disk(2),{...disk(1,{lead:{test:"test_build.py::test_path",previous_green:{run_id:9,same_commit:true}}}),investigation:{same_test:[{pr:9,agent:"codex-dev"}],owner:{agent:"claude-lab",expires:now+900}}},disk(3,{self_hosted:true}),disk(4,{confidence:"Low"}),
        {...disk(5),repo:other}]},
    runners:[{id:1,repo,name:"Worker",display:"STQ-DEV01-WIN-01",busy:true,online:true,os:"Windows",job}],
    running:[job,{...job,repo:other,id:24,runner:"GitHub Actions 312"}],
    job_totals:{[repo]:{running:1,waiting:1},[other]:{running:1}},
    waiting:[{...job,id:25,status:"queued",runner:""}]};
}
const assets={
  "/attention":"attention/index.html","/attention.js":"attention/view.js","/attention.css":"attention/style.css",
  "/theme.css":"theme.css","/focus.js":"attention/focus.js","/focus.css":"attention/focus.css","/trace.css":"worktrees/trace.css",
  "/mobile.js":"mobile/mobile.js","/mobile.css":"mobile/mobile.css","/nacl.js":"mobile/vendor/nacl-fast.min.js",
  "/decisions.js":"mobile/decisions.js","/activity.css":"worktrees/activity.css","/activity.js":"worktrees/activity.js",
  "/agents.js":"registry/view.js","/agent-audit.js":"registry/audit.js","/agents.css":"registry/style.css",
  "/preflight.css":"registry/preflight.css","/preflight.js":"registry/preflight.js","/preflight.json":"registry/policy.json"
};
async function check(browser,phone){
  const state=fixture(),errors=[],writes=[];
  let ticket=0;
  const auto=[];
  const width=phone?390:1024;
  const page=await browser.newPage({viewport:{width,height:830}});
  page.on("pageerror",e=>errors.push(e.message));
  page.setDefaultTimeout(4500);
  await page.route("**/*",route=>{
    const req=route.request(),url=new URL(req.url()),p=url.pathname;
    if(!phone&&url.origin===origin&&p==="/api/pr-reports"&&req.method()==="POST"){
      const data=req.postDataJSON();
      auto.push(data);
      if(req.headers()["x-stqueue"]!=="pr-reports")errors.push("Missing scope for PR reports");
      if(data.action==="preview")return route.fulfill({json:{preview:"Example finding for #1",posted:false}});
      const enabled=data.action==="enable";
      const policy={repo:data.repo,since:now};
      state.attention.reporting.enabled=enabled?[policy]:[];
      return route.fulfill({json:{enabled,policy}});
    }
    if(!phone&&url.origin===origin&&p==="/api/handoff"&&req.method()==="POST"){
      const data=req.postDataJSON();
      writes.push(data);
      if(req.headers()["x-stqueue"]!=="handoff")errors.push("Missing scope header");
      if(data.action==="preview"){
        const prefix=data.route==="author"?"@writer ":data.route==="mention"?"@"+data.login+" ":"";
        return route.fulfill({json:{repo,pr:data.pr,sha:data.sha,sender:"maintainer",author:"writer",
          branch:"topic",private:false,comment:prefix+data.message,assign:data.route.startsWith("assign")?data.login:null,
          token:"fixture-"+(++ticket)}});
      }
      return route.fulfill({json:{posted:true,comment_id:55,assigned:false,warning:"Assignment not confirmed."}});
    }
    if(url.origin!==origin||req.method()!=="GET"){
      errors.push("Unexpected request: "+req.method()+" "+p);
      return route.abort();
    }
    if(p==="/api/status"||p==="/feed")return route.fulfill({json:state});
    if(p==="/api/locate/1"||p==="/locate/1"){
      const node={path:"lib/worker.py",line:14,symbol:"start",role:"traceback",commit:job.sha};
      return route.fulfill({json:{job_id:1,repo,revision:job.sha,base:"b".repeat(40),run_id:10,pr:1,attempt:1,partial:false,shared:true,
        summary:"Temporary root suspected",socket_bytes_estimate:114,next:"Replay with a shorter path.",
        failed_tests:["test_path","test_open"],trace:[node],candidates:[{sha:job.sha,in_base:true,site:node}]}})
    }
    if(p==="/api/attention")return route.fulfill({json:state.attention});
    if(p==="/")return route.fulfill({path:resolve("src",phone?"mobile/phone.html":"index.html")});
    const file=assets[p]||(/^\/[\w-]+\.(js|css)$/.test(p)&&p.slice(1));
    if(!file)return route.fulfill({status:404});
    return route.fulfill({path:resolve("src",file)});
  });
  const find=selector=>page.locator(selector);
  const fits=async()=>assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  const home=async()=>{await page.goto(origin);await find(phone?".fq-jump":".bd-row").first().waitFor();await fits()};
  try{
    await home();
    if(phone){
      assert.match(await find(".fq-top").innerText(),/5 items need a look/);
      assert.match(await find(".fq-jump").innerText(),/2 running · 1 queued/);
      assert.equal(await find(".fq-item").count(),4);
    }else assert.equal(await find(".bd-row").count(),5);
    await find(phone?".repo select":"#repo").selectOption(repo);
    assert.equal(await find(".fq-note").count(),0);
    await find(phone?".fq-jump":"#liveLink").click();
    await find(".fq-live").waitFor();
    await fits();
    assert.equal(await find(".fq-run").count(),2);
    assert.match(await find(".fq-top").innerText(),/1 job running/);
    const liveCard=find(".fq-run").first();
    assert.match(await liveCard.innerText(),/STQ-DEV01-WIN-01/);
    assert.doesNotMatch(await liveCard.innerText(),/Worker/);
    assert.equal(await liveCard.locator("[title]").first().getAttribute("title"),"GitHub · Worker");
    const names=await page.evaluate(({job,runners,other})=>[
      Focus.runnerLabel({...job,repo:other},runners),
      Focus.runnerLabel({...job,runner_id:99},runners),
      Focus.runnerLabel({...job,runner:"GitHub Actions 312"},runners),
      Focus.runnerLabel({...job,runner:"",pool:"Windows"},runners),
      Focus.runnerLabel({...job,runner_display:"STQ-DEV01-WIN-02"},[])
    ],{job,runners:state.runners,other});
    assert.deepEqual(names,["Worker","Worker","GitHub Actions 312","Windows","STQ-DEV01-WIN-02"]);
    await find(".fq-run").first().press("Enter");
    await find("dialog[open]").first().waitFor();
    await page.keyboard.press("Escape");
    const claimed=find(".fq-item").filter({hasText:"2 test runs"});
    assert.match(await claimed.innerText(),/1\/2 claimed.*claude-lab/i);
    await claimed.click();
    await find(".fq-refs").waitFor();
    if(phone){
      assert.equal(await find(".prh-auto").count(),0);
    }else{
      await find(".prh-auto").click();
      const config=find("#prh-dialog");
      await config.getByRole("button",{name:"Preview only"}).click();
      await config.getByText("Example finding for #1").waitFor();
      assert.deepEqual(auto,[{action:"preview",repo,pr:1}]);
      await config.getByRole("button",{name:"Enable for future failures"}).click();
      await config.getByRole("button",{name:"Disable reports"}).click();
      await config.getByText("Off · Manual PR handoff is still available").waitFor();
      assert.deepEqual(auto.slice(1),[{action:"enable",repo},{action:"disable",repo}]);
      await page.keyboard.press("Escape");
      await config.waitFor({state:"detached"});
    }
    await fits();
    assert.equal(await find(".fq-refs button").count(),2);
    await find(".fq-refs button").first().click();
    assert.match(await find(".na-meta").innerText(),/claude-lab/);
    assert.match(await find(".na-meta").innerText(),/#9 · codex-dev/);
    assert.match(await find(".na-proof").innerText(),/test_build.py::test_path.*Previous pass #9/);
    assert.match(await find(".na-primary").getAttribute("href"),/job\/1$/);
    await find(".na-proof .lx-locate").click();
    await find("#stq-lens .lx-locator").waitFor();
    assert.match(await find(".lx-rank").innerText(),/In base/);
    assert.match(await find(".lx-site").innerText(),/start/);
    assert.match(await find(".lx-site a").first().getAttribute("href"),/blob\/f{40}\/lib\/worker.py#L14/);
    assert.ok(await find("#stq-lens .lx-body").evaluate(n=>n.scrollWidth<=n.clientWidth+1));
    await page.keyboard.press("Escape");
    await find("#stq-lens").waitFor({state:"hidden"});
    if(phone){
      assert.equal(await find(".prh-launch").count(),0);
      assert.equal(await page.getByText("Copy PR draft",{exact:true}).count(),1);
    }else{
      await find(".prh-launch").click();
      const dialog=find("#prh-dialog");
      const text=await dialog.locator("textarea").inputValue();
      assert.match(text,/actions\/runs\/10\/job\/1/);
      assert.match(text,/Disk space exhausted/);
      assert.doesNotMatch(text,/@untrusted|secret/);
      assert.equal(writes.length,0);
      await dialog.locator("select").selectOption("author");
      await dialog.locator(".prh-primary").click();
      await dialog.locator("pre").waitFor();
      assert.equal(await dialog.locator("pre").innerText(),"@writer "+text);
      assert.match(await dialog.innerText(),/Public repository/);
      await dialog.getByText("Edit",{exact:true}).click();
      await dialog.locator("select").selectOption("assign");
      await dialog.locator("input").fill("helper");
      await dialog.locator(".prh-primary").click();
      await dialog.getByText("Post and assign",{exact:true}).waitFor();
      assert.deepEqual(writes.map(w=>w.action),["preview","preview"]);
      await dialog.getByText("Post and assign",{exact:true}).click();
      await dialog.getByText("Comment posted",{exact:true}).waitFor();
      assert.match(await dialog.innerText(),/Assignment not confirmed/);
      assert.deepEqual(writes[2],{action:"send",token:"fixture-2"});
      assert.equal(await dialog.locator('a[href*="issuecomment-55"]').count(),1);
      await dialog.getByText("Close",{exact:true}).click();
      await find(".prh-launch").click();
      await dialog.locator("select").selectOption("assign_only");
      assert.equal(await dialog.locator("textarea").isVisible(),false);
      await dialog.locator("input").fill("helper");
      await dialog.locator(".prh-primary").click();
      await dialog.getByText("Add assignee",{exact:true}).waitFor();
      assert.equal(writes[3].message,"");
      await page.keyboard.press("Escape");
      assert.equal(writes.length,4);
    }
    await find(".fq-back").click();
    await find(".fq-refs button").last().click();
    await find(".na-snooze").click();
    await find(".na-tab.later").click();
    assert.match(await find(".na-head").innerText(),/1 item in 1 group/);
    if(phone)await find(".na-list .fq-item").click();
    await find(".na-snooze").click();
    assert.match(await find(".na-head").innerText(),/5 items in 4 groups/);
    state.attention.items.push({...review,id:"hold",intent:"approval",title:"Action paused"});
    state.agent_counts.paused=1;
    await home();
    if(phone){
      assert.match(await find(".fq-top").innerText(),/1 agent approval waiting/);
      assert.match(await find(".fq-hero").innerText(),/Action paused/);
    }else{
      assert.match(await find(".bd-row").first().innerText(),/Action paused/);
      assert.match(await find(".bd-why").innerText(),/An agent is waiting for your approval/);
    }
    assert.equal(await find(phone?"#needBell span":"#needCount").innerText(),phone?"1":"1 paused");
    state.current.stale=true;
    await home();
    assert.match(await find(phone?".fq-top":".bd-verdict").innerText(),phone?/Status unconfirmed/:/This data is out of date/);
    const entry={repo,id:"INC-example",title:"Pytest failure",test:"test_example.py::test_build_with_unusual_paths_on_windows",
      workflow:"CI",job:"build",jobs:3,runs:3,prs:2,active:[],history:[],bins:[0,0,0,0,2,1,0],last:now,since:now-3600,state:"history"};
    const failed={sha:"a".repeat(40),end:now-900,job_id:88,run_id:45,attempt:1};
    const passed={sha:"b".repeat(40),end:now-300,job_id:90,run_id:46,attempt:1};
    const pair={failed,passed,pr:2,status:"candidate",reviewed:0};
    const retry={...pair,passed:{...passed,sha:failed.sha},status:"retry"};
    const data={...state.attention,incident_history_persistent:true,stale:false,investigations:{available:true},
      incidents:[{...entry,resolutions:{total:2,candidates:1,verified:0,retries:1,pairs:[pair,retry]}},
                 {...entry,id:"INC-other",jobs:7}]};
    await page.evaluate(({phone,data})=>{
      const root=document.createElement("div");document.body.prepend(root);
      Attention.select(null,"",false,true);
      const render=()=>Attention.mount(root,data,{phone,onChange:render,setRepo:()=>{},back:()=>{}});
      render();
    },{phone,data});
    const outcome=page.getByLabel("Resolution history",{exact:true});
    assert.match(await page.locator(".inc-strip").innerText(),/10 matched failures/);
    await outcome.selectOption("candidate");
    assert.match(await page.locator(".inc-strip").innerText(),/3 matched failures/);
    if(phone)await page.locator(".inc-item").click();
    assert.equal(await page.locator(".inc-step a").count(),2);
    assert.equal(await page.locator(".inc-links a[href*='/compare/']").count(),1);
    assert.equal(await page.locator(".inc-review-btn").count(),phone?0:1);
    if(!phone){
      await page.locator(".inc-review-btn").click();
      assert.equal(await page.locator(".inc-action").isEnabled(),false);
      await page.locator(".inc-review select").selectOption("test");
      assert.equal(await page.locator(".inc-action").isEnabled(),true);
      await page.keyboard.press("Escape");
    }
    await outcome.selectOption("all");
    if(phone)await page.locator(".inc-item").first().click();
    await page.locator(".inc-next").click();
    assert.match(await page.locator(".inc-pair").innerText(),/same SHA/);
    assert.equal(await page.locator(".inc-review-btn").count(),0);
    assert.deepEqual(errors,[]);
    console.log((phone?"Phone":"Desktop")+" brief, board, inbox, PR handoff, snooze and resolution history passed");
  }finally{
    if(errors.length)console.error(errors);
    await page.close();
  }
}
(async()=>{
  const browser=await chromium.launch({channel:"chrome",headless:true});
  try{await check(browser,false);await check(browser,true)}
  finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
