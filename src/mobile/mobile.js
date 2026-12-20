"use strict";
const byId=id=>document.getElementById(id);
const main=byId("screen"), sheet=byId("detail"), pane=byId("details");
const local=location.hostname==="127.0.0.1";
const tailnet=location.protocol==="https:"&&location.hostname.endsWith(".ts.net")&&location.port==="8443";
const linkPattern=/^[a-f0-9]{32}\.[a-f0-9]{64}$/;
let pairing="";
if (!local&&!tailnet) {
  const pieces=location.hash.slice(1).split(".");
  const scanned=pieces.slice(0,2).join(".");
  if(linkPattern.test(scanned)){
    if(pieces.length===3&&/^[a-f0-9]{64}$/.test(pieces[2])) Decisions.pair(pieces[2]);
    if(pieces.length===3&&/^pi-[a-f0-9]{64}$/.test(pieces[2]))PhoneAI.pair(pieces[2].slice(3));
    pairing=scanned;
    try{sessionStorage.setItem("stqPair",scanned)}catch{}
    history.replaceState(null,"",location.pathname);
  }else{
    try{pairing=sessionStorage.getItem("stqPair")||""}catch{}
  }
}
const unhex=s=>Uint8Array.from(s.match(/../g),x=>parseInt(x,16));
async function readEvidence(path){
 if(!/^\/(catchup|locate\/\d+|investigate\/\d+\/\d+|graph\/\d+|review\/\d+|releases\/\d+)$/.test(path))throw Error();
 const [token,raw]=pairing.split(".");
 const r=await fetch(path,{cache:"no-store",credentials:"omit",headers:local?{}:{Authorization:"Bearer "+token},signal:AbortSignal.timeout(path==="/catchup"?8000:60000)});
 if(!r.ok)throw Error();
 if(local)return r.json();
 const packet=new Uint8Array(await r.arrayBuffer());
 const opened=nacl.secretbox.open(packet.slice(24),packet.slice(0,24),unhex(raw));
 if(!opened)throw Error();
 return JSON.parse(new TextDecoder().decode(opened));
}
window.Lens?.mobile(readEvidence);
const now=()=>Math.floor(Date.now()/1000);
const dur=s=>s==null?"—":s>=3600?Math.floor(s/3600)+"h "+Math.floor(s/60)%60+"m":String(Math.floor(s/60)).padStart(2,"0")+":"+String(s%60).padStart(2,"0");
const endTime=t=>t?new Date(t*1000).toLocaleTimeString([],{hour:"2-digit",minute:"2-digit"}):"—";
const pct=n=>n==null?"—":n+"%";
const failed=s=>["failure","cancelled_by_error","timed_out","startup_failure","action_required"].includes(s);
const tone=s=>failed(s)?"bad":s==="success"?"green":s==="in_progress"?"green":"muted";
const text=s=>({success:"Passed",failure:"Failed",timed_out:"Timed out",cancelled:"Cancelled",in_progress:"Running",queued:"Waiting",waiting:"Waiting",pending:"Pending"})[s]||String(s||"Unknown").replaceAll("_"," ");
const key=j=>j.repo+"/"+j.id;
let board=null,page="queue",filter="runs",repo="",selection=null,returnTo=null;
let timer,busy=false,connected=false;
function el(tag,cls,...kids){
 const node=document.createElement(tag);
 if(cls)node.className=cls;
 node.append(...kids.filter(k=>k!=null));
 return node;
}
const span=(s,c="")=>el("span",c,s);
const row=(a,b,c="")=>el("div","row "+c,a,b);
const label=(s,c="")=>span(s,"mono "+c);
const sub=s=>span(s,"sub");
const caption=s=>el("p","caption",s);
const title=s=>el("div","title",el("h1","",s));
const section=(s,n)=>row(el("h2","",s),n==null?null:span(n,"count"),"section");
const empty=s=>el("p","blank",s);
const arrow=()=>span("›","chevron");
const kv=(k,v)=>row(span(k),span(v),"kv");
const match=j=>!repo||j.repo===repo;
const shown=j=>j.pr?"#"+j.pr:j.branch;
function button(cls,action,...content){
 const n=el("button",cls,...content);
 n.type="button";n.onclick=action;return n
}
function bar(n,label,late=false){
 const p=el("progress",late?"late":"");p.setAttribute("aria-label",label);
 p.max=100;p.value=Math.min(100,Math.max(0,n));return p;
}
function urlLink(url,caption){
 try{
  const u=new URL(url);
  if(u.origin!=="https://github.com"||u.username||u.password)return null;
  const a=el("a","",caption+" ↗");a.href=u.href;a.rel="noreferrer noopener";a.target="_blank";return a;
 }catch{return null}
}
function repository(){
 if(board.repos.length===1)return el("div","repo",board.repos[0]);
 const select=el("select");select.setAttribute("aria-label","Repository");
 select.add(new Option("All repositories",""));
 for(const r of board.repos)select.add(new Option(r,r));
 select.value=repo;
 select.onchange=()=>{repo=select.value;render()};
 return el("div","repo",select)
}
function pools(){
 const group=(os,p)=>{
  const slots=el("div","slots");
  for(let i=0;i<Math.min(p.total,80);i++)slots.append(el("i",i<p.busy?"working":i<p.busy+p.offline?"offline":""));
  return el("div","pool",row(os,label(p.busy+" / "+p.total+" busy")),slots,sub(p.offline?p.offline+" offline":p.idle+" idle"));
 };
 return el("div","pools",group("Linux",board.capacity.linux),group("Windows",board.capacity.windows));
}
function active(){return [...new Map(board.runners.filter(r=>r.job).map(r=>[key(r.job),r.job])).values()]}
function job(j,child=false){
 const running=j.status==="in_progress", done=Boolean(j.end);
 const status=running?j.progress:done?text(j.status):"Waiting";
 const shade=running?j.progress==="late"?"warn":"green":done?tone(j.status):"warn";
 const reason=running?j.eta==="-"?dur(j.duration_s)+" elapsed":j.eta.startsWith("+")?j.eta+" over":j.eta+" left":done?dur(j.duration_s):dur(j.wait_s)+" wait";
 const ref=shown(j);
 const meta=el("span","sub",span(ref,"branch")," · ",Focus.runnerLabel(j,board.runners));
 const b=button("job",()=>openRecord(j,false,child),row(span(j.job,"name"),label(status,shade)),row(meta,span(reason,"time muted")));
 if(running)b.append(bar(j.percent,j.progress==="late"?"Over historical median":"Progress "+j.progress,j.progress==="late"));
 return b;
}
function groups(){
 const entries=new Map();
 for(const j of [...active(),...board.waiting,...board.jobs].filter(match)){
  if(!j.pr)continue;
  const k=j.repo+"#"+j.pr;
  if(!entries.has(k))entries.set(k,{k,repo:j.repo,pr:j.pr,url:j.pr_url,branch:j.branch,checks:[],sha:j.sha});
  const g=entries.get(k);
  if(g.sha===j.sha&&!g.checks.some(x=>x.workflow===j.workflow&&x.job===j.job))g.checks.push(j)
 }
 return [...entries.values()]
}
function counts(g){
 const stats=new Map();
 for(const j of g.checks){
  const s=j.status==="in_progress"?"Running":!j.end?"Waiting":text(j.status);
  stats.set(s,(stats.get(s)||0)+1);
 }
 return [...stats].map(([state,n])=>n+" "+state.toLowerCase()).join(" · ")
}
let usagePeriod="week";
const usageScope=()=>board.usage?.scopes.find(s=>s.repo===repo);
const localShare=w=>w.local_pct==null?"—":w.local_pct.toFixed(2)+"%";
const goalColor=w=>w.on_target==null?"muted":w.on_target?"green":"warn";
function usagePanel(){
 const s=usageScope(), w=s?.[usagePeriod];
 if(!w)return;
 const periods=el("div","usage-period");
 for(const [range,caption] of [["day","24h"],["week","7d"],["month","MTD"]]){
   const btn=button("",()=>{usagePeriod=range;render()},caption);
   btn.setAttribute("aria-pressed",String(usagePeriod===range));periods.append(btn);
 }
 main.append(section("Actions usage"),repository(),
  el("div","group",row(nameTag("Local runtime"),label(localShare(w)+" / "+board.usage.target_pct+"% goal",goalColor(w))),
   periods,
   kv("Local jobs",w.local_jobs+" · "+dur(w.local_s)),kv("GitHub jobs",w.hosted_jobs+" · "+dur(w.hosted_s)),
   kv("GitHub compute est.",w.compute_usd==null?"—":"$"+w.compute_usd.toFixed(3)),
   kv("Artifacts now",s.artifact_month_usd==null?"—":"$"+s.artifact_month_usd.toFixed(2)+"/mo est."),
   kv("Priced minutes",w.priced_minutes),kv("Budget blocked",w.blocked),
   sub(w.free_jobs+" free hosted · "+w.unpriced_jobs+" unpriced · "+w.unassigned+" unassigned · "+w.missing_attempts+" runs without jobs"),
   w.top_hosted?caption((w.top_hosted.compute_usd?"Highest estimated job cost":"Longest free hosted job")+" · "+w.top_hosted.job+" · "+w.top_hosted.reason+" · $"+w.top_hosted.compute_usd.toFixed(3)):null,
   caption("Sampled by completion time. USD before allowances. Storage assumes constant GitHub inventory. Cache excluded.")));
}
let homeMode="brief";
function renderQueue(){
 const tabs=el("div","fq-tabs");
 for(const [mode,name] of [["brief","Daily brief"],["live","Live board"],["details","Details"]]){
   const tab=button("",()=>{homeMode=mode;render()},name);
   tab.setAttribute("aria-pressed",String(mode===homeMode));tabs.append(tab);
 }
 main.append(tabs);
 if(homeMode==="details"){renderDetails();return}
 const target=el("div","");
 main.append(repository(),target);
 Focus.mount(target,board,{
   repo,live:homeMode==="live",offline:!connected,job:j=>openRecord(j),
   board:()=>{homeMode="live";render()},
   open:(id,direct)=>{Attention.select(id,repo,!direct);go("attention")}
 });
}
function renderDetails(){
 const inFlight=active().filter(match),wait=board.waiting.filter(match);
 const offline=board.runners.filter(r=>!r.online&&match(r)).length;
 const n=repo?inFlight.length:board.current.busy;
 const queued=repo?wait.length:board.current.waiting;
 const heading=el("h1","",el("em","",String(n))," running · "+queued+" waiting");
 main.append(el("div","title",heading),repository());
 const counts=Attention.count(board.attention,repo);
 if(counts.open||counts.later)main.append(button("needStrip",()=>go("attention"),
   row(nameTag("Inbox"),label(counts.open+" open  ›")),sub(counts.summary)));
 const recap=el("div","");main.append(recap);
 Catchup.mount(recap,board,repo,{phone:true,online:()=>connected,
   finding:f=>openRecord(f),
   agent:id=>{Agents.select(id);Agents.audit(id);go("agents")},
   attention:id=>{Attention.select(id,repo);go("attention")},
   load:()=>readEvidence("/catchup")});
 if(window.Lens)main.append(Lens.tools(board.repos.indexOf(repo),board.repos.length));
 if(board.registry)main.append(Agents.entry(board.registry,()=>go("agents")));
 if(board.repos.length>1)main.append(caption("Shared capacity across all repositories"));
 main.append(pools());
 const u=usageScope()?.week;
 if(u)main.append(button("review",()=>{usagePeriod="week";go("health")},
   row(nameTag("Local runtime · 7d"),label(localShare(u)+" / "+board.usage.target_pct+"% goal  ›",goalColor(u)))));
 const recent=board.diagnostics?.failures.filter(match)||[];
 if(recent.length)main.append(button("review",()=>{filter="failed";go("history")},
  row(nameTag("Review failures"),label(recent.length+" recorded  ›","warn"))));
 if(offline)main.append(button("issue",()=>go("health"),row(nameTag(offline+" runner"+(offline===1?"":"s")+" offline"),arrow())));
 const bad=board.jobs.find(j=>match(j)&&failed(j.status)&&board.current.time-j.end<3600);
 if(bad)main.append(button("issue",()=>openRecord(bad),row(nameTag(bad.job+" failed"),label(shown(bad)+" ›")),sub("Recent failure · "+endTime(bad.end)+" · "+bad.workflow)));
 main.append(section("In progress",inFlight.length));
 for(const j of inFlight)main.append(job(j));
 if(!inFlight.length)main.append(empty(n?"Matching jobs to runners…":"No active jobs on this selection."));
 main.append(section("Waiting",queued));
 for(const j of wait)main.append(job(j));
 if(!wait.length)main.append(empty(queued?"Waiting for a fresh queue snapshot.":"Queue clear"));
 if(queued>wait.length)main.append(caption("Showing the oldest "+wait.length+" jobs."));
 const idle=board.runners.filter(r=>match(r)&&!r.job&&!r.busy&&r.online);
 if(idle.length){
  main.append(section("Idle runners",idle.length));
  for(const r of idle){
   const last=board.jobs.find(j=>j.runner===r.name&&j.repo===r.repo&&(j.runner_id==null||j.runner_id===r.id));
   main.append(last?button("entry",()=>openRecord(last),row(nameTag(r.display||r.name),label(text(last.status),tone(last.status))),sub("Last · "+last.job+" · "+endTime(last.end))):kv(r.display||r.name,r.os+" · Idle"))
  }
 }
}
function nameTag(s){return span(s,"name")}
function renderPRs(){
 const list=groups();
 main.append(title("Pull requests"),repository(),caption("Latest sampled checks for each PR commit"));
 for(const g of list){
  const err=g.checks.some(j=>failed(j.status));
  const pending=g.checks.some(j=>!j.end);
  main.append(button("group",()=>openPr(g),
     row(label("#"+g.pr,"blue"),label(err?"Failed checks":pending?"In progress":"Completed",err?"bad":pending?"green":"muted")),
     nameTag(g.branch),sub(g.repo+" · "+g.sha.slice(0,8)),row(sub(counts(g)),arrow(),"foot")));
 }
 if(!list.length)main.append(empty("No pull requests in this sample."));
}
function renderHistory(){
 main.append(title("History"),repository());
 const tabs=el("div","switch");
 for(const [k,label] of [["runs","Runs"],["jobs","Jobs"],["failed","Failures"]]){
  const b=button("",()=>{filter=k;render()},label);
  b.setAttribute("aria-pressed",String(k===filter));tabs.append(b)
 }
 main.append(tabs);
 const runs=filter==="runs";
 const di=board.diagnostics;
 const list=(runs?board.runs:filter==="failed"&&di?di.failures:board.jobs).filter(j=>match(j)&&(filter!=="failed"||failed(j.status)));
 if(filter==="failed"&&di){
   main.append(caption("Latest failed jobs · "+(di.persistent?"SQLite":"Session")+" · "+di.jobs+" jobs recorded"));
   if(di.pending||di.missing)main.append(caption(di.pending+" scans pending · "+di.missing+" attempts without job details"));
   if(di.warning)main.append(caption(di.warning));
 }
 let date="";
 for(const j of list){
   const day=new Date(j.end*1000).toLocaleDateString([],{weekday:"short",month:"short",day:"numeric"});
   if(day!==date){date=day;main.append(section(day))}
   const result=runs?j.result:j.status;
   main.append(button("entry",()=>openRecord(j,runs),row(nameTag(runs?j.workflow:j.job),label(text(result),tone(result))),
       j.diagnosis?span(j.diagnosis.title+(j.similar?" · "+j.similar+" similar":""),"caseLabel"):null,
       sub([endTime(j.end),shown(j),dur(j.duration_s),runs?j.repo.split("/").pop():j.workflow].join(" · "))));
 }
 if(!list.length)main.append(empty("No matching records in the recent sample."));
}
function artifacts(){
 const a=board.artifacts||{groups:[],notes:[]};
 const groups=a.groups.filter(match);
 const bytes=n=>n>=1073741824?(n/1073741824).toFixed(2)+" GiB":n===0?"0 B":(n/1048576).toFixed(1)+" MiB";
 const sum=(list,key)=>list.reduce((n,g)=>n+g[key],0);
 main.append(title("Artifacts"),repository(),caption(a.busy||("This PC "+endTime(a.local_at)+" · GitHub "+endTime(a.updated))));
 for(const note of a.notes)main.append(caption(note));
 const size=sum(groups,"bytes"),ready=sum(groups,"reclaim");
 const managed=(a.inventories||[]).filter(match).some(i=>i.managed);
 if(!managed)main.append(caption("Inventory only · GitHub Actions"));else
 main.append(el("div","group",row(nameTag("Eligible for cleanup"),label(bytes(ready),"warn")),
   bar(size?100*ready/size:0,"Eligible share",false),sub(sum(groups,"ready")+" verified PR packages · 7+ days")));
 const storage=(a.storage||[]).filter(match);
 if(storage.length)main.append(el("div","group",row(nameTag("GitHub expiring in 7d"),label(bytes(sum(storage,"expiring_bytes")),"green")),
    sub(sum(storage,"expiring_week")+" files · "+bytes(sum(storage,"after_week_bytes"))+" remaining with no new uploads"),
    sub(sum(storage,"duplicate_payloads")+" duplicate archived packages · "+sum(storage,"duplicate_github")+" duplicate GitHub files")));
 for(const source of (managed?["archive","local","github"]:["github"])){
   const rows=groups.filter(g=>g.source===source);
   main.append(section(source==="local"?"Runner caches":source==="archive"?"Local archive":"GitHub Actions",bytes(sum(rows,"bytes"))));
   if(!rows.length)main.append(empty(a.busy?"Scanning…":"No files listed"));
   for(const g of rows)main.append(el("div","group",row(nameTag(g.name),label(bytes(g.bytes),"green")),
    sub(g.count+" files · "+g.ready+" eligible · "+g.repo)));
 }
 if(managed)main.append(caption("Read-only. Open Artifacts on the PC to review and remove packages."));
}
function health(){
 const c=board.current,k=board.capacity;
 const status=isOld()?"Check":text(k.advice);
 main.append(title("Host health"),caption(board.host.name+" · All repositories"),
    el("div","group",row(nameTag("Parallel capacity"),label(status.toUpperCase(),status==="ready"?"green":"warn")),
    caption(isOld()?"No fresh status available":k.reason),pools()));
 function meter(name,v,detail){
   main.append(el("div","metric",row(nameTag(name),span(pct(v),"num")),v==null?null:bar(v,name+" "+pct(v),v>=85),sub(detail)));
 }
 meter("CPU",c.cpu_pct,pct(k.cpu_avg_pct)+" average · "+k.samples+" recent samples");
 meter("Memory",c.ram_used_pct,c.ram_free_mib==null?"Unavailable":(c.ram_free_mib/1024).toFixed(1)+" GiB free");
 meter("Disk active",c.disk_busy_pct,(c.disk_free_gib??"—")+" GiB free · R "+(c.read_mib_s??"—")+" / W "+(c.write_mib_s??"—")+" MiB/s");
 main.append(kv("WSL memory",board.host.wsl_memory||"—"));
 usagePanel();
 if(board.diagnostics){
   const checks=board.diagnostics.doctor;
   const flags=checks.filter(c=>c.state!=="pass").length;
   main.append(section("Runner Doctor",isOld()?"Stale":flags?flags+" to review":"Live"));
   for(const c of checks)main.append(el("div","probe",row(nameTag(c.name),label(c.state.toUpperCase(),c.state==="pass"?"green":"warn")),sub(c.detail)));
   if(board.diagnostics.warning)main.append(caption(board.diagnostics.warning));
 }else main.append(kv("WSL",board.host.wsl||"Checking"),kv("Docker",board.host.docker||"—"));
 const services=board.service_health;
 if(services?.rows?.length){
   const stale=isOld()||!services.fresh||Date.now()/1000-services.at>150;
   const flagged=r=>!["healthy","parked"].includes(r.status);
   main.append(section("Local services",stale?"Stale":services.rows.filter(flagged).length+" to review"));
   for(const r of [...services.rows].sort((a,b)=>Number(flagged(b))-Number(flagged(a)))){
     const detail=[r.repo,r.service?.state,r.profile,...r.issues].filter(Boolean).join(" · ");
     main.append(el("div","probe",row(nameTag(r.display),label(stale?"STALE":r.status.toUpperCase(),stale?"warn":r.status==="error"?"red":flagged(r)?"warn":"green")),sub(detail)))
   }
 }
 const m=board.maintenance;
 if(m){
   main.append(section("Maintenance",m.fresh&&!isOld()?m.rules.length+" monitored":"Waiting for data"));
   for(const lane of m.lanes)main.append(el("div","group",row(nameTag(lane.repo),label(lane.matching+" matched","green")),
      sub(lane.slots?lane.busy+" busy · "+lane.online+"/"+lane.slots+" online · "+lane.unmatched+" unmatched":"No local runners · "+lane.queued+" queued")));
   for(const rule of m.rules)main.append(el("div","group",row(nameTag(rule.name),label(rule.mode,rule.phase==="paused"?"bad":"warn")),sub(rule.reason+" · Until "+endTime(rule.until))));
   if(m.parked.length)main.append(caption("Parked by STQ · "+m.parked.map(p=>p.name).join(", ")));
 }
 main.append(section("Runners",board.runners.length));
 for(const r of board.runners)main.append(row(nameTag(r.display||r.name),label(!r.online?"Offline":r.busy?"Busy":"Idle",!r.online?"bad":r.busy?"green":"muted"),"kv"));
 main.append(el("p","soft","STQueue · Read only · "+board.version));
}
function go(next){if(sheet.open)sheet.close();page=next;scrollTo(0,0);render()}
function render(){
 if(!board)return;
 const bell=byId("needBell"),paused=Focus.pausedCount(board,repo);
 bell.hidden=!board.attention;
 bell.querySelector("span").textContent=paused||"";
 bell.setAttribute("aria-label","Inbox"+(paused?" · "+paused+" paused":""));
 bell.setAttribute("aria-pressed",String(page==="attention"));
 if(!["attention","agents"].includes(page))main.replaceChildren();
 for(const b of document.querySelectorAll("nav button")){
  if(b.dataset.page===page)b.setAttribute("aria-current","page");else b.removeAttribute("aria-current")
 }
 if(page==="attention"){
   Attention.mount(main,board.attention,{phone:true,repo,onChange:render,agent:id=>{Agents.select(id);go("agents")},back:()=>go("queue"),setRepo:r=>{repo=r;render()}});
 }else if(page==="agents"){
   Agents.mount(main,board.registry,{phone:true,trees:board.worktrees,back:()=>go("queue")});
 }else ({queue:renderQueue,prs:renderPRs,history:renderHistory,health,artifacts,work:renderWork})[page]();
}
function show(title,body){
 liveDetail=null;
 byId("dialog-kind").textContent=title;
 pane.replaceChildren(...body.filter(Boolean));
 if(!sheet.open)sheet.showModal();
 sheet.scrollTop=0;
}
function openPr(g){
 selection={type:"pr",value:g};returnTo=null;
 show("Pull request #"+g.pr,[el("h2","",g.branch),caption(g.repo+" · "+g.sha.slice(0,8)),section("Checks",g.checks.length),
    ...g.checks.map(j=>job(j,true)),el("div","links",urlLink(g.url,"View PR"))])
}
function openRecord(j,run=false,child=false){
 if(child)returnTo=selection?.value;
 else returnTo=null;
 selection={type:run?"run":"job",value:j};
 const status=j.result||j.status;
 const list=[el("h2","",run?j.workflow:j.job),caption((run?j.repo:j.workflow+" · "+j.repo)),row(nameTag(text(status)),label(j.end?dur(j.duration_s):j.status==="in_progress"?j.progress:dur(j.wait_s)+" wait",tone(status)),"stack")];
 const findings=board.diagnostics?.failures||[];
 if(window.Lens&&j.end&&j.attempt)list.push(Lens.button(j));
 if(run&&failed(status)){
   const jobs=findings.filter(f=>f.repo===j.repo&&f.run_id===j.id&&f.attempt===j.attempt);
   for(const f of jobs)list.push(button("review",()=>openRecord(f),row(nameTag(f.job),arrow()),sub(f.diagnosis.title)));
 }
 const finding=!run&&findings.find(f=>f.repo===j.repo&&f.id===j.id);
 if(finding){
   const d=finding.diagnosis;
   const proof=el("div","finding",row(nameTag(d.title),label(d.confidence==="Pending"?"Pending":d.confidence+" confidence","warn")),
       span("Evidence · "+d.source,"label"),el("p","proof",d.evidence),span("Next check","label"),el("p","",d.next));
   const ai=finding.ai,answer=ai?.deep||ai?.quick;
   if(answer)proof.append(span("Local AI · "+(ai.deep?"27B":"9B")+" · verify against evidence","label"),
      el("p","proof",answer.why),el("p","","Check · "+answer.check));
   PhoneAI.attach(proof,finding);
   if(d.source!=="pending")proof.append(handoffControl(finding.handoff,finding));
   list.push(proof);
 }
 if(j.status==="in_progress"){
  list.push(bar(j.percent,"Estimated progress",j.progress==="late"));
  if(j.eta&&j.eta!=="-")list.push(caption(j.eta.startsWith("+")?j.eta+" beyond median":j.eta+" remaining · "+j.sample_count+" timing samples"));
 }
 if(j.step&&!run)list.push(el("div","step",span(failed(status)?"Failed step":j.end?"Result":"Current step","label"),j.step));
 list.push(kv("Branch",j.branch+(j.base?" → "+j.base:"")),kv("Commit",j.sha.slice(0,12)));
 if(run)list.push(kv("Attempt",j.attempt));else list.push(kv("Runner",Focus.runnerLabel(j,board.runners)),kv("Queue time",dur(j.wait_s)),kv("Runtime",dur(j.duration_s)));
 if(j.end)list.push(kv("Ended",new Date(j.end*1000).toLocaleString()));
 const links=el("div","links",urlLink(j.url,run?"GitHub run":"GitHub job"));
 if(j.pr)links.append(urlLink("https://github.com/"+j.repo+"/pull/"+j.pr,"PR #"+j.pr));
 list.push(links);
 if(returnTo)list.push(button("blue",()=>openPr(returnTo),"‹ All checks for #"+returnTo.pr));
 show(run?"Workflow run":"Job details",list);
}
byId("close").onclick=()=>sheet.close();
sheet.addEventListener("click",e=>{if(e.target===sheet&&e.clientY<sheet.getBoundingClientRect().top)sheet.close()});
sheet.onclose=()=>{selection=null;returnTo=null;liveDetail=null};
for(const b of document.querySelectorAll("nav button"))b.onclick=()=>go(b.dataset.page);
byId("needBell").onclick=()=>go(page==="attention"?"queue":"attention");
function isOld(){return !connected||!board||board.current.stale||now()-board.current.time>30}
function banner(msg){
 byId("notice").hidden=!msg;byId("notice").textContent=msg||""
}
function stamp(){
 const status=byId("sync"),stale=isOld();
 status.className=stale?"warn":"green";
 const age=board?Math.max(0,now()-board.github_at):0;
 status.textContent=!connected?"Offline":!board?.github_at?"Starting":stale?"Stale":"Live · "+(age<60?age+"s":Math.floor(age/60)+"m")+" ago";
}
function unpaired(){
 PhoneAI.reset();Decisions.reset();Catchup.reset();
 window.Lens?.reset();
 byId("needBell").hidden=true;Attention.reset();Agents.reset();
 connected=false;board=null;stamp();
 if(sheet.open)sheet.close();
 pane.replaceChildren();
 try{sessionStorage.removeItem("stqPair")}catch{}
 pairing="";
 document.querySelector("nav").hidden=true;
 main.replaceChildren(el("div","unpaired",title("Connect your iPhone"),caption("On your PC, open the STQueue pairing page. Scan the current QR code with Camera while on the same trusted Wi-Fi.")));
}
async function poll(){
 if(busy)return;
 if(!local&&!tailnet&&!linkPattern.test(pairing)){unpaired();return}
 clearTimeout(timer);busy=true;
 let invalid=false;
 try{
  if(tailnet&&!linkPattern.test(pairing)){
    const r=await fetch("/tail-session",{method:"POST",credentials:"omit",cache:"no-store",body:new TextEncoder().encode("view"),
      headers:{"Content-Type":"application/octet-stream","X-STQueue":"tail-session"},signal:AbortSignal.timeout(7000)});
    const access=r.ok?await r.text():"";
    if(!linkPattern.test(access))throw Error("Unavailable");
    pairing=access;
  }
  const [token,raw]=pairing.split(".");
  const control=new AbortController();
  const alarm=setTimeout(()=>control.abort(),8000);
  let r;
  try{r=await fetch("/feed",{cache:"no-store",credentials:"omit",headers:local?{}:{Authorization:"Bearer "+token},signal:control.signal})} finally{clearTimeout(alarm)}
  if(r.status===403){
    if(tailnet){pairing="";PhoneAI.reset();throw Error("Reconnect")}
    invalid=true;unpaired();return
  }
  if(!r.ok)throw Error("No collector");
  let next;
  if(local)next=await r.json();
  else{
   const packet=new Uint8Array(await r.arrayBuffer());
   const opened=nacl.secretbox.open(packet.slice(24),packet.slice(0,24),unhex(raw));
   if(!opened){invalid=true;unpaired();return}
   next=JSON.parse(new TextDecoder().decode(opened));
  }
  if(next.schema!==1||!next.current||!next.runners)throw Error("Bad data");
  connected=true; board=next;
  Decisions.render(board.registry,pairing);
  if(!board.repos.includes(repo))repo="";
  stamp();
  banner(board.notices[0]||(isOld()?"Waiting for fresh runner data.":""));
  if(sheet.open&&liveDetail){
    const a=board.agent_activity?.find(x=>x.repo===liveDetail.repo&&x.branch===liveDetail.branch&&x.pr===liveDetail.pr);
    const old=pane.querySelector('.agentTrail');
    const check=board.worktrees?.find(r=>r.repo===liveDetail.repo)?.tasks.find(t=>t.branch===liveDetail.branch&&t.local)?.checkout;
    if(old&&a)old.replaceWith(Activity.timeline(a,liveDetail.owner,false,check));
    else if(old)old.textContent='Agent feed unavailable.';
  }
  if(document.activeElement?.tagName!=="SELECT"&&!sheet.open)render();
 }catch(e){
  connected=false;stamp();
  Decisions.offline();
  Catchup.disconnected();
  banner(tailnet?"Connection lost. Check Tailscale and the PC. Approvals are paused.":"Connection lost. Check Wi-Fi and the STQueue collector. Showing the last snapshot.");
  if(board&&(page==="health"||page==="queue"))render();
 }finally{
  busy=false;
  if(!invalid&&!document.hidden)timer=setTimeout(poll,5000);
 }
}
sheet.addEventListener("close",render);
document.addEventListener("visibilitychange",()=>{clearTimeout(timer);if(!document.hidden)poll()});
byId("refresh").onclick=poll;
setInterval(stamp,1000);
poll();

let workView="trees",liveDetail=null;
function workEdges(r,t){const id=Activity.key(t);return r.flags.filter(f=>f.left===id||f.right===id)}
function workName(r,id){
 const t=r.tasks.find(t=>Activity.key(t)===id);
 return t?.pr?"#"+t.pr:id
}
function workDetail(r,t){
 const c=t.checkout||{}, [agent,origin]=Activity.source(t);
 const hits=workEdges(r,t), n=t.pr||c.number;
 const body=[el("h3","",t.name==="Local checkout"?t.branch:t.name),el("p","workRef",t.branch+"  ·  "+t.sha),
   kv("Owner",agent+" · "+origin),kv(Activity.status(t),Activity.age(t.at||t.updated)),
   kv("Location",t.local?"This PC":"GitHub PR"),kv("Paths",String(t.count))];
 if(t.signal)body.splice(1,0,Activity.timeline(t.signal,agent,false,c));
 if(t.local)body.push(kv("Last Git scan",!t.known?"Unknown":t.edits?t.edits+" edits":"Clean"),kv(c.base||"Base",c.behind==null?"Unknown":c.behind+" behind · "+c.ahead+" ahead"),kv("Status",c.pr_state||"Unknown"));
 if(c.pr_state==="blocked")body.push(caption("Check required reviews and CI on the PR."));
 if(c.pr_state==="conflicting")body.push(caption("GitHub reports a merge conflict with the base branch."));
 if(c.locked||c.detached||c.prunable)body.push(caption(c.locked?"Checkout locked":c.detached?"Detached HEAD":"Check the folder on the PC."));
 if(n)body.push(urlLink("https://github.com/"+r.repo+"/pull/"+Number(n),"View PR #"+n));
 if(t.ci?.length)body.push(section("Current jobs",t.ci.length),...t.ci.map(j=>job(j)));
 if(hits.length)body.push(section("Connections",hits.length),...hits.map(f=>workFlag(r,f)));
 show(n?"Pull request #"+n:"Worktree",body);
 if(t.signal)liveDetail={repo:r.repo,branch:t.branch,pr:t.signal.pr,owner:agent};
}
function workFlag(r,f){
 const label=f.level==="overlap"?"Shared paths":f.level==="review"?"Review":"Conflict";
 return button("workFlag severity-"+f.level,()=>{
   const body=[el("h3","",f.why)];
   for(const [id,role] of [[f.left,f.from],[f.right,f.to]]){
     const t=r.tasks.find(t=>Activity.key(t)===id);
     if(t)body.push(button("sideLink",()=>workDetail(r,t),row(span(workName(r,id),"green"),arrow()),sub((role?role+" · ":"")+t.branch+" @ "+t.sha)));
   }
   body.push(section("Next step"),caption(f.next));
   show(label,body)
 },row(span(label,"flagName"),span(workName(r,f.left)+" ↔ "+workName(r,f.right),"mono")),el("p","",f.why));
}
function renderWork(){
 const data=(board.worktrees||[]).filter(match);
 main.append(title("Worktrees"),repository());
 if(window.Lens)main.append(Lens.tools(board.repos.indexOf(repo),board.repos.length));
 if(board.registry)main.append(Agents.entry(board.registry,()=>go("agents")));
 const tabs=el("div","switch");
 for(const [k,s] of [["trees","Checkouts"],["map","Agent map"],["flags","Conflicts"]]){
   const b=button("",()=>{workView=k;render()},s);
   b.setAttribute("aria-pressed",workView===k);tabs.append(b)
 }
 main.append(tabs);
 if(!data.length)main.append(empty("Waiting for a worktree scan on the PC."));
 for(const r of data){
   Activity.jobs(r,board);
   const trees=r.tasks.filter(t=>t.local), flags=r.flags;
   if(data.length>1)main.append(section(r.repo));
   const needs=flags.filter(f=>f.level!=="overlap").length;
   const metric=(value,name,tone)=>el("div","",span(value,"mono "+tone),sub(name));
   main.append(el("div","workStats",metric(trees.length,"Local","green"),metric(r.tasks.filter(t=>t.pr).length,"Open PRs",""),metric(needs,"Cross-PR flags",flags.some(f=>f.level==="conflict")?"bad":needs?"flagWarn":"green")));
   main.append(row(span("READ ONLY"),span((r.partial?"Partial · ":"")+"Scanned "+Activity.age(r.checked),now()-r.checked>420||r.partial?"flagWarn":"")));
   main.lastElementChild.classList.add("scanLine");
   if(workView==="trees"){
     main.append(section("On this PC",trees.length));
     if(!trees.length)main.append(empty("No local checkout found."));
     for(const t of trees){
       const c=t.checkout||{},[who,src]=Activity.source(t),pr=c.number||t.pr;
       const warn=c.pr_state==="blocked"||c.locked||!t.known||t.edits||c.detached;
       const state=c.locked?"locked":c.pr_state==="base"?(c.behind===0&&c.ahead===0?"current":"base"):c.pr_state;
       const tag=(pr?"#"+pr+" · ":"")+(state||"unknown");
      main.append(button("workCard",()=>workDetail(r,t),
        row(span(tag,c.pr_state==="conflicting"?"bad":warn?"flagWarn":"green"),arrow()),
        el("strong","",t.branch),row(span((!t.known?"Unknown":t.edits?t.edits+" edits":"Clean")+" · "+t.sha,"mono"),span(c.behind==null?"No base":c.behind+" ↓  "+c.ahead+" ↑","mono")),
        sub((src==="no owner"?who:who+" · "+src)+" · "+Activity.age(t.updated)+(t.ci?.length?' · '+t.ci.length+' jobs':''))));
     }
     main.append(caption("↓ Behind the cached base   ↑ Branch-only commits"));
   }else if(workView==="map"){
     main.append(section("Agent activity"));
     const trails=el("div","phoneTrails");Activity.refresh(trails,r,board.agent_activity,true);main.append(trails);
     main.append(caption("Tap a branch for its timeline and connections."));
     const plot=el("div","phonePlot");main.append(plot);
     Activity.map(plot,r,t=>workDetail(r,t));
     main.append(caption("Only linked agents show tool events. Other times come from PRs, commits and check-ins."));
   }else{
     main.append(section("Conflicts & reviews",needs));
     if(!needs)main.append(empty(r.partial?"No conflicts found in this partial scan.":"No conflicts or reviews flagged."));
     for(const f of flags.filter(f=>f.level!=="overlap"))main.append(workFlag(r,f));
     const shared=flags.filter(f=>f.level==="overlap");
     if(shared.length)main.append(section("Shared paths",shared.length),caption("Shared files alone don’t imply a disagreement."),...shared.map(f=>workFlag(r,f)));
   }
 }
}
