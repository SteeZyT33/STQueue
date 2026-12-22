"use strict";
const $ = id => document.getElementById(id);
let state, archive = [], mode = "runs", period = 5, lastAudit = 0, lastBoard = "", lastTable = "";
let repoInitialized=false;
document.getElementById("releases").onclick=()=>Lens.releases(state?.repos.indexOf($("repo").value)??-1,state?.repos.length??0);
const now = () => Math.floor(Date.now()/1000);
const clock = s => s ? new Date(s*1000).toLocaleTimeString("en-GB",{hour12:false}) : "—";
const shortDate = s => {const d=new Date(s*1000);return pad(d.getMonth()+1)+"/"+pad(d.getDate())+" "+pad(d.getHours())+":"+pad(d.getMinutes())};
const pad = n => String(n).padStart(2,"0");
function duration(s) {
  if(s == null) return "—";
  if(s>=3600) return Math.floor(s/3600)+"h"+pad(Math.floor(s/60)%60);
  return pad(Math.floor(s/60))+":"+pad(s%60);
}
const pct = p => p == null ? "—" : p+"%";
const suffix = s => s && s.length>22 ? "…/"+s.slice(-19).replace(/^.*\//,"") : s;
const tone = r => r==="success" ? "ok" : runInspector.isFailure(r) ? "fail" : "muted";
const savedRepo = () => {try{return localStorage.getItem("stq.repo")||""}catch{return ""}};
const inRepo = x => !$("repo").value || x.repo===$("repo").value;
const el = (tag,text,cls) => {
  const x = document.createElement(tag);
  if(text!=null) x.textContent = text;
  if(cls) x.className = cls;
  return x;
};
function link(text,url,title,cls) {
  const ok = typeof url==="string" && url.startsWith("https://github.com/");
  const a=el(ok?"a":"span",text,cls);
  a.title = title || text;
  if(ok){a.href=url;a.target="_blank";a.rel="noreferrer";}
  return a;
}
function cell(row,...items) {
  const td = row.insertCell();
  td.append(...items);
  return td;
}
function empty(body,n,label){
  const td=cell(body.insertRow(),label);
  td.colSpan=n;td.className="empty";
}
function ref(j) {
  return j.pr ? link("#"+j.pr,"https://github.com/"+j.repo+"/pull/"+j.pr,j.repo+" · "+j.branch,"blue") :
    link(suffix(j.branch),null,j.branch,"muted clip");
}
function drawChart(id,key,longKey,color,label) {
  const canvas=$(id), ctx=canvas.getContext("2d");
  const dpr=window.devicePixelRatio||1;
  const width=canvas.clientWidth, height=canvas.clientHeight;
  canvas.width=Math.round(width*dpr); canvas.height=Math.round(height*dpr);
  if(!width||!height) return;
  ctx.scale(dpr,dpr);
  const end=state.current.time, start=end-period*60;
  const history = period===5?state.series:archive;
  const points=history.filter(s=>s.time>=start&&s.time<=end).map(s=>[s.time,s[period===5?key:longKey]]);
  points.push([end,state.current[key]]);
  ctx.strokeStyle="#3a2c10";ctx.lineWidth=1;
  ctx.beginPath();
  for(let i=0;i<5;i++){const y=3+(height-6)*i/4;ctx.moveTo(0,y);ctx.lineTo(width,y)}
  for(let i=1;i<8;i++){const x=width*i/8;ctx.moveTo(x,3);ctx.lineTo(x,height-3)}
  ctx.stroke();
  const grad=ctx.createLinearGradient(0,0,0,height);
  grad.addColorStop(0,color+"53");grad.addColorStop(1,color+"05");
  const line=segment=>{
    if(!segment.length)return;
    const first=segment[0],last=segment.at(-1);
    ctx.beginPath();ctx.moveTo(...first);
    for(const p of segment)ctx.lineTo(...p);
    ctx.lineWidth=1.65;ctx.strokeStyle=color;ctx.stroke();
    ctx.lineTo(last[0],height-2);ctx.lineTo(first[0],height-2);ctx.closePath();ctx.fillStyle=grad;ctx.fill();
    ctx.beginPath();ctx.arc(...last,2.4,0,Math.PI*2);ctx.fillStyle=color;ctx.fill();
  };
  let seg=[],prev=0;
  for(const [t,val] of points) {
    if(val==null||t-prev>(period===5?8:95)){line(seg);seg=[]}
    if(val!=null)seg.push([2+(width-5)*(t-start)/(end-start),3+(height-6)*(1-val/100)]);
    prev=t;
  }
  line(seg);
  const vals=points.map(p=>p[1]).filter(v=>v!=null);
  canvas.title=label+" · "+vals.length+" samples"+(vals.length?" · peak "+pct(Math.max(...vals)):"");
  canvas.onmousemove=e=>{
    const at=start+(e.offsetX/width)*(end-start);
    const hit=points.reduce((a,b)=>Math.abs(a[0]-at)<Math.abs(b[0]-at)?a:b);
    canvas.title=Math.abs(hit[0]-at)<(period===5?6:70)?clock(hit[0])+" · "+label+" "+pct(hit[1]):"No observation";
  };
}
function renderMetrics(){
  const {host,current:c,capacity:k}=state;
  $("machine").textContent=host.name;
  $("cpu").textContent=pct(c.cpu_pct);
  $("memory").textContent=pct(c.ram_used_pct);
  $("disk").textContent=pct(c.disk_busy_pct);
  $("cpuNote").textContent=pct(k.cpu_avg_pct)+" avg · "+k.samples+" samples";
  $("memoryNote").textContent=c.ram_free_mib==null?"No sample":(c.ram_free_mib/1024).toFixed(1)+" GiB free";
  $("diskNote").textContent=(c.disk_free_gib??"—")+" GiB free";
  $("resourceNote").textContent=period===5?"Live · 5s samples":"1 min averages · recorded while open";
  drawChart("cpuLine","cpu_pct","cpu_avg_pct","#ffb224","CPU");
  drawChart("memoryLine","ram_used_pct","ram_avg_pct","#f4efe2","Memory");
  drawChart("diskLine","disk_busy_pct","disk_avg_pct","#7f9dff","Disk active");
  $("host").replaceChildren(el("span","WSL · "+(host.wsl||"checking")+"   "+(host.wsl_memory||"")),
    el("span","Docker · "+(host.docker||"checking"),host.docker==="active"?"green":"amber"),
    el("span","Disk · R "+(c.read_mib_s??"—")+" / W "+(c.write_mib_s??"—")+" MiB/s"));
  $("advice").textContent=k.advice;
  $("advice").className="state "+(k.advice==="ready"?"live":k.advice);
  $("pools").replaceChildren();
  for(const [os,p] of [["Linux",k.linux],["Windows",k.windows]]){
    const row=el("div",null,"pool"),cells=el("div",null,"cells");
    for(let i=0;i<Math.min(80,p.total);i++)cells.append(el("span",null,i<p.busy?"on":i<p.busy+p.offline?"off":""));
    row.title=p.busy+" busy · "+p.idle+" idle · "+p.offline+" offline · "+p.unclaimed+" unclaimed";
    row.append(el("b",os),cells,el("span",p.idle+"/"+p.total+" idle","free"),el("span",p.waiting+" queued",p.waiting?"amber":"wait"));
    $("pools").append(row);
  }
  $("reason").textContent=k.reason;
  $("build").textContent="STQueue "+state.version+" · All pools shown for capacity";
}
function renderRows(){
  const all=state.runners.filter(inRepo);
  const count=all.filter(r=>r.busy).length;
  const offline=all.filter(r=>!r.online).length;
  const idle=all.length-count-offline;
  $("busy").textContent=count+" / "+all.length+" busy";
  $("fleet").replaceChildren(el("span",idle+" idle","muted"),el("span",offline+" offline",offline?"red":"muted"));
  const runners=$("runners");runners.replaceChildren();
  for(const r of all){
    const row=runners.insertRow(),j=r.job;
    row.classList.toggle("error-row",!r.online);
    const name=el("div",null,"signal "+(!r.online?"red":j?"live":r.busy?"amber":"muted"));
    name.append(el("span",r.display||r.name,"runner"));name.title=r.repo+" · "+r.name+" · "+r.os;
    if(!$("repo").value&&state.repos.length>1)cell(row,name,el("small",r.repo.split("/").pop(),"muted"));else cell(row,name);
    if(!j){
      const last=state.jobs.find(v=>v.runner===r.name&&v.repo===r.repo&&(v.runner_id==null||v.runner_id===r.id));
      cell(row,el("span",!r.online?"Offline":r.busy?"Assigning…":"Idle",!r.online?"red":"muted"),
        el("small",last?"Last · "+last.job:r.os));
      if(last){
        runInspector.bind(row,last);
        cell(row,ref(last),el("small",last.pr?suffix(last.branch):last.sha.slice(0,8)));
        cell(row,link("Last: "+last.status,last.url,"Last job · "+last.step,"muted"));
        cell(row,el("span",duration(last.duration_s),"muted"),el("small",shortDate(last.end)));
      }else{for(let i=0;i<3;i++)cell(row,"")}
      continue;
    }
    const title=j.repo+" · "+j.workflow+" / "+j.job+"\n"+j.step+"\n"+j.branch+" · "+j.sha;
    runInspector.bind(row,j);
    cell(row,link("↗",j.url,"Open GitHub job","rd-out"),j.job,el("small",j.workflow)).title=title;
    cell(row,ref(j),el("small",j.pr?suffix(j.branch):j.sha.slice(0,8))).title=j.branch+(j.base?" → "+j.base:"");
    const progress=el("progress");progress.max=100;progress.value=j.percent;
    const td=cell(row,j.progress,progress);
    td.className=j.progress==="late"?"amber":"green";
    td.title=j.step+(j.median_s?" · baseline "+duration(j.median_s)+" · n="+j.sample_count:"");
    cell(row,duration(j.duration_s),el("small",j.eta)).title=j.step;
  }
  if(!all.length)empty(runners,5,state.github_at?($("repo").value?"No self-hosted runners here. Use Manage runners to install one.":"No self-hosted runners registered"):"Reading GitHub Actions…");
  const waiting=state.waiting.filter(inRepo);
  $("nqueue").textContent=waiting.length;
  $("oldest").textContent=waiting.length?"Oldest "+duration(waiting[0].wait_s):"";
  const queue=$("queue");queue.replaceChildren();
  for(const j of waiting){
    const row=queue.insertRow();
    runInspector.bind(row,j);
    cell(row,el("span",j.pool,"muted"));cell(row,link("↗",j.url,"Open GitHub job","rd-out"),j.job).title=j.workflow+" · "+j.branch;
    cell(row,ref(j));cell(row,el("span",suffix(j.branch),"muted"));cell(row,el("span",duration(j.wait_s),j.wait_s>300?"amber":""));
  }
  if(!waiting.length)empty(queue,5,state.current.stale?"Waiting for a fresh snapshot":"Queue clear");
}
let diagnosticView="cases", selectedCase="", lastCases="", lastChecks="";
function toggleDiagnostic(view){
  diagnosticView=diagnosticView===view?"":view;
  for(const [key,btn,panel] of [["cases","casesBtn","caseView"],["doctor","doctorBtn","doctorView"]]){
    $(btn).setAttribute("aria-expanded",String(diagnosticView===key));
    $(panel).hidden=diagnosticView!==key;
  }
  renderDiagnostics();
}
$("casesBtn").onclick=()=>toggleDiagnostic("cases");
$("doctorBtn").onclick=()=>toggleDiagnostic("doctor");
const caseKey=f=>f.repo+"/"+f.id;
function showFinding(f){
  f=state?.diagnostics?.failures.find(row=>caseKey(row)===caseKey(f))||f;
  const d=f.diagnosis, pane=$("caseDetails");
  selectedCase=caseKey(f);
  for(const b of $("caseList").children)b.setAttribute("aria-pressed",String(b.dataset.case===selectedCase));
  const title=el("div",null,"bar");
  title.append(el("h2",d.title),el("span",d.confidence==="Pending"?"Pending":d.confidence+" confidence","sub"));
  const meta=[f.repo,f.workflow,f.runner_display||f.runner||"Unassigned",f.branch,f.sha.slice(0,8)].join(" · ");
  const action=el("div",null,"case-tools");
  if(d.source!=="pending")action.append(handoffControl(f.handoff,f));
  if(window.Lens)action.append(Lens.button(f));
  action.append(link("GitHub job ↗",f.url,f.job,"blue"));
  if(f.pr)action.append(ref(f));
  pane.replaceChildren(title,el("p",meta,"muted"),el("h3","Failed step","red"),el("p",f.step,"failed-step"),
    el("h3","Evidence · "+d.source),el("p",d.evidence,"proof"),el("h3","Next check"),el("p",d.next));
  pane.append(action);
}
function renderDiagnostics(){
  const d=state?.diagnostics;if(!d)return;
  const failures=d.failures.filter(inRepo), alerts=d.doctor.filter(c=>c.state!=="pass").length;
  $("stored").textContent=(d.persistent?"SQLite":"Session")+" · "+d.jobs.toLocaleString()+" jobs · "+d.runs.toLocaleString()+" attempts";
  $("casesBtn").textContent="Failures · "+failures.length;
  $("casesBtn").classList.toggle("has-errors",failures.length>0);
  $("doctorBtn").textContent="Runner Doctor · "+(!d.doctor.length?"Starting":alerts?alerts+" to review":"All clear");
  $("doctorBtn").classList.toggle("attention",alerts>0);
  const note=[d.warning,d.pending?d.pending+" jobs awaiting evidence":"",d.missing?d.missing+" failed attempts without job details":""].filter(Boolean).join(" · ");
  $("diagNote").textContent=note;$("diagNote").hidden=!note;
  if(diagnosticView==="doctor"){
    const stamp=JSON.stringify(d.doctor);
    if(stamp===lastChecks)return;
    lastChecks=stamp;
    const view=$("doctorView");
    view.replaceChildren(el("p","Current collector checks across all repositories. Historical failures are evaluated separately.","muted"));
    for(const c of d.doctor){
      const row=el("div",null,"probe");
      const broken=runInspector.isFailure(c.state)||c.state==="warn"&&["Docker","Runner fleet","Runner routing","WSL"].includes(c.name);
      row.append(el("span",c.state.toUpperCase(),"signal "+(c.state==="pass"?"green":broken?"red":"amber")),el("b",c.name),el("span",c.detail));
      view.append(row);
    }
  }
  if(diagnosticView!=="cases")return;
  const stamp=JSON.stringify(failures.map(f=>[caseKey(f),f.diagnosis,f.similar]));
  if(stamp===lastCases)return;
  lastCases=stamp;
  const list=$("caseList");list.replaceChildren();
  if(!failures.length){$("caseDetails").replaceChildren(el("p","No recorded failures for this selection."));return}
  for(const f of failures){
    const b=el("button");b.type="button";b.dataset.case=caseKey(f);
    const pr=f.pr?"#"+f.pr:f.branch;
    b.append(el("span",f.job),el("span",pr,"blue"),el("small",f.diagnosis.title+" · "+shortDate(f.end)));
    b.title=f.workflow+" · "+new Date(f.end*1000).toLocaleString();
    b.onclick=()=>showFinding(f);list.append(b);
    runInspector.bind(b,f);
  }
  showFinding(failures.find(f=>caseKey(f)===selectedCase)||failures[0]);
}
function renderLog(){
  const rows=mode==="runs"?state.runs:mode==="failed"&&state.diagnostics?state.diagnostics.failures:state.jobs.filter(j=>mode!=="failed"||tone(j.status)==="fail");
  const body=$("completed");body.replaceChildren();
  $("logTitle").textContent=mode==="runs"?"Workflow":"Job";
  for(const j of rows.filter(inRepo)){
    const row=body.insertRow(), result=j.result||j.status,cls=tone(result);
    row.classList.toggle("error-row",cls==="fail");
    const title=j.repo+" · "+j.workflow+(j.job?" / "+j.job:"")+" · "+j.branch+"\n"+result+" · "+new Date(j.end*1000).toLocaleString()+(j.step?"\n"+j.step:"");
    const a=link("↗",j.url,"Open on GitHub","rd-out");
    const icon=el("span",cls==="ok"?"✓":cls==="fail"?"×":"–","result "+cls);
    icon.setAttribute("aria-label",result);
    cell(row,el("span",shortDate(j.end),"muted"));
    if(j.diagnosis){
      const inspect=el("button","ⓘ","inspect rd-out");
      inspect.title="Show diagnosis";
      inspect.onclick=()=>{
        if(diagnosticView!=="cases")toggleDiagnostic("cases");
        showFinding(j);$("diagnostics").scrollIntoView({block:"nearest"});
      };
      cell(row,inspect,icon,j.job);
    }else cell(row,a,icon,j.job||j.workflow);
    cell(row,ref(j));cell(row,duration(j.duration_s));row.title=title;
    runInspector.bind(row,j);
  }
  if(!body.rows.length)empty(body,4,mode==="failed"?"No failures in this sample":"No completed records yet");
}
let usageRange="week", lastUsage="";
const share=p=>p==null?"—":p.toFixed(2)+"%";
const money=(n,digits)=>n==null?"—":"$"+n.toFixed(digits);
function renderUsage(){
  const u=state?.usage;
  const scope=u?.scopes.find(s=>s.repo===$("repo").value);
  const w=scope?.[usageRange];
  const stamp=JSON.stringify([scope?.repo,u?.as_of,u?.storage_at,usageRange,w]);
  if(stamp===lastUsage)return;
  lastUsage=stamp;
  $("localPct").textContent=share(w?.local_pct);
  $("localPct").className=w?.on_target==null?"muted":w.on_target?"green":"amber";
  $("goal").textContent=w?" / "+u.target_pct+"% goal"+(w.on_target===false?" · below":""):" Sampling";
  $("jobMix").textContent=w?w.local_jobs+" local · "+w.hosted_jobs+" GH"+(w.unknown_jobs?" · "+w.unknown_jobs+" ?":""):"—";
  $("sampleNote").textContent=w&&(w.missing_attempts||w.missing_time||w.unknown_jobs)?"· partial":"";
  $("compute").textContent=money(w?.compute_usd,3)+(w?.unpriced_jobs?" *":"");
  $("pace").textContent=scope?.artifact_month_usd==null?"—":money(scope.artifact_month_usd,2)+"/mo";
  const stats=$("usageStats");
  stats.replaceChildren();
  $("coverage").textContent=w?"":"Waiting for local job history.";
  $("assumptions").textContent="";
  const hosted=$("topHosted");
  hosted.replaceChildren();
  hosted.hidden=!w?.top_hosted;
  if(!w)return;
  const top=w.top_hosted;
  if(top){
    const a=el("a",top.job+" ↗");
    a.href="https://github.com/"+top.repo+"/actions/runs/"+top.run_id+"/job/"+top.id;
    a.target="_blank";a.rel="noreferrer";
    hosted.append(top.compute_usd?"Highest estimated job cost · ":"Longest free hosted job · ",a,
      " · "+top.reason+" · "+duration(top.duration_s)+" · "+money(top.compute_usd,3));
  }
  for(const [k,v,flag] of [
    ["Local time",duration(w.local_s)],["GitHub time",duration(w.hosted_s)],
    ["Local jobs",share(w.local_job_pct)],["Priced minutes",w.priced_minutes],
    ["Free hosted",w.free_jobs],["Budget blocked",w.blocked,w.blocked],
    ["Unassigned",w.unassigned],["Unpriced",w.unpriced_jobs,w.unpriced_jobs]
  ]){
    const stat=el("div");stat.append(el("h3",k),el("b",v,flag?"amber":""));stats.append(stat);
  }
  const date=t=>new Date(t*1000).toLocaleString();
  $("coverage").textContent=(w.first_end?"Observed completions from "+date(w.first_end)+" to "+date(u.as_of):"No assigned jobs recorded in this period")+
    " · "+w.missing_attempts+" run attempts without job records · "+w.missing_time+" jobs without measurable time · "+w.unknown_jobs+" unknown runners ("+duration(w.unknown_s)+").";
  $("assumptions").textContent=[
    "Share uses recorded seconds on assigned jobs, including retries. Blocked and unassigned jobs are excluded.",
    w.assumed_private?w.assumed_private+" jobs assumed private because visibility was unavailable.":"",
    w.unpriced_jobs?"* Unknown runners, unsupported prices or missing durations can make the estimate incomplete.":"",
    scope.artifact_bytes==null?"Storage needs a complete recent inventory.":(scope.artifact_bytes/1e9).toFixed(2)+" GB on GitHub as of "+date(u.storage_at)+"."
  ].filter(Boolean).join(" ");
}
for(const btn of $("usageRange").querySelectorAll("button")){
  btn.onclick=()=>{
    usageRange=btn.dataset.range;
    for(const b of $("usageRange").querySelectorAll("button"))b.setAttribute("aria-pressed",String(b===btn));
    renderUsage();
  };
}
$("costInfo").onclick=()=>{
  const details=$("usageDetails");
  details.hidden=!details.hidden;
  $("costInfo").setAttribute("aria-expanded",String(!details.hidden));
  $("costInfo").textContent=details.hidden?"Details ↓":"Details ↑";
};
// Tables are rebuilt on every snapshot. Put keyboard focus back on the same run.
function keepFocus(render){
  const key=document.activeElement?.dataset.row,table=document.activeElement?.closest("tbody");
  render();
  if(key&&table&&!document.activeElement?.dataset.row)
    [...table.rows].find(row=>row.dataset.row===key)?.focus({preventScroll:true});
}
function showPage(){
  const live=location.hash==="#live";
  const detailed=!!location.hash&&!live&&!["#brief","#repositories","#runners"].includes(location.hash);
  const board=!live&&!detailed;
  document.body.classList.toggle("bd-on",board);
  $("board").hidden=!board;$("focus").hidden=!live;
  return {live,detailed};
}
function refresh(){
  if(!state)return;
  const filter=$("repo").value;
  const artifactLink=document.querySelector('a[href^="/artifacts"]');if(artifactLink)artifactLink.href="/artifacts"+(filter?"#repo="+encodeURIComponent(filter):"");
  const strip=$("stqMaintStrip"),sessions=(state.maintenance?.rules||[]).filter(inRepo),parked=(state.maintenance?.parked||[]).filter(inRepo);
  strip.hidden=!(sessions.length||parked.length);
  strip.textContent="Maintenance  /  "+sessions.length+" monitored · "+parked.length+" parked"+(sessions.some(w=>w.phase==="paused")?" · check paused services":"")+"    →";
  // A typed link from the Rust viewer can open a draft, never submit a review.
  const request=/^#handoff\/([1-9]\d*)$/.exec(location.hash);
  if(request&&state.diagnostics?.updated){
    history.replaceState(null,"","#details");
    const found=state.diagnostics?.failures?.find(f=>String(f.id)===request[1]);
    const draft=prDraft(found);
    if(draft)PrHandoff.open(draft);
    else PrHandoff.unavailable();
  }
  const {live,detailed}=showPage();
  $("fullDashboard").hidden=!detailed;
  for(const id of ["briefLink","liveLink","detailsLink"]){
    if(id===(detailed?"detailsLink":live?"liveLink":"briefLink"))$(id).setAttribute("aria-current","page");
    else $(id).removeAttribute("aria-current");
  }
  $("inboxLink").href="/attention"+(filter?"#repo="+encodeURIComponent(filter):"");
  const paused=Focus.pausedCount(state,filter);
  $("needCount").textContent=paused?paused+" paused":"";
  const inbox=(id,direct)=>{location.href="/attention#"+new URLSearchParams({repo:filter,[direct?"item":"group"]:id})};
  if(!detailed&&!live){
    Board.mount($("board"),state,{
      repo:filter,inbox:id=>inbox(id,true),manage:()=>$("fleetOpen").click(),add:()=>$("repoAdd").click(),
      live:()=>{location.hash="live"},details:()=>{location.hash="details"}
    });
    return;
  }
  if(live){
    Focus.mount($("focus"),state,{
      repo:filter,live,job:runInspector.show,
      manage:()=>$("fleetOpen").click(),
      open:inbox
    });
    return;
  }
  Catchup.mount($("catchup"),state,filter,{
    online:()=>!!state,
    finding:f=>{
      selectedCase=caseKey(f);
      if(diagnosticView!=="cases")toggleDiagnostic("cases");else renderDiagnostics();
      showFinding(f);
      $("diagnostics").scrollIntoView({block:"start"});
    },
    attention:id=>{location.href="/attention#"+new URLSearchParams({repo:filter,item:id})},
    agent:key=>{location.href="/agents#audit&agent="+encodeURIComponent(key)},
    load:async()=>{
      const r=await fetch("/api/catchup",{cache:"no-store",signal:AbortSignal.timeout(6000)});
      if(!r.ok)throw Error();
      return r.json();
    }
  });
  const stamp=[state.github_at,state.current.time,filter].join("/");
  if(stamp!==lastTable){keepFocus(renderRows);lastTable=stamp}
  renderDiagnostics();
  const index=[state.github_at,filter,mode,state.diagnostics?.updated,state.diagnostics?.pending].join("/");
  renderUsage();
  if(index!==lastBoard){keepFocus(renderLog);lastBoard=index}
  renderMetrics();
}
function syncClock(){
  $("time").textContent=clock(now());
  if(!state)return;
  const stale=state.current.stale||now()-state.current.time>8;
  $("sync").className="state "+(stale?"amber":"live");
  $("sync").textContent=!state.github_at?"Connecting":stale?"Stale data":"Live · "+Math.max(0,now()-state.github_at)+"s ago";
  if(stale){$("advice").textContent="Check";$("advice").className="state amber";$("reason").textContent="Waiting for fresh host and GitHub data"}
}
async function poll(){
  try{
    const res=await fetch("/api/status",{cache:"no-store",signal:AbortSignal.timeout(4000)});
    if(!res.ok)throw Error();
    state=await res.json();
    $("machine").textContent=state.host?.name||"LOCAL";
    if(!repoInitialized&&Array.isArray(state.repos)){
      repoInitialized=true;
      if(!state.repos.length&&!location.hash)document.getElementById("repoAdd").click()
      if(location.hash==="#runners"){history.replaceState(null,"","/");$("fleetOpen").click()}
    }
    if($("repo").options.length!==state.repos.length+1||state.repos.some((s,i)=>$("repo").options[i+1]?.value!==s)){
      const previous=$("repo").value||savedRepo();
      $("repo").replaceChildren(new Option("All repositories",""),...state.repos.map(r=>new Option(r,r)));
      if(state.repos.length===1)$("repo").selectedIndex=1;
      else if(state.repos.includes(previous))$("repo").value=previous;
      window.dispatchEvent(new Event("stq-repos"));
    }
    const notes=state.notices.slice();
    if(!state.audit_saved)notes.push("Audit file unavailable");
    if(state.error&&!notes.length)notes.push("GitHub sync incomplete");
    $("alert").classList.toggle("error-alert",!!state.error||!state.audit_saved);
    $("alert").hidden=!notes.length;$("alert").textContent=notes.join(" · ");
    refresh();syncClock();
  }catch(e){
    $("alert").classList.add("error-alert");
    $("alert").hidden=false;$("alert").textContent="Dashboard disconnected. Keep STQueue running to resume updates.";
    $("sync").textContent="Disconnected";$("sync").className="state red";
    $("advice").textContent="Check";$("advice").className="state amber";$("reason").textContent="No current data";
    $("focus").replaceChildren();
    $("needCount").textContent="";
    $("stqMaintStrip").hidden=true;
    state=null;lastTable="";lastBoard="";Catchup.disconnected();Board.disconnected();
  }
  if((period!==5 || !$("breakdown").hidden) && now()-lastAudit>30)loadAudit();
  setTimeout(poll,document.hidden?10000:2000);
}
async function loadAudit(){
  try{lastAudit=now();const r=await fetch("/api/audit");archive=(await r.json()).minutes;refresh();renderAudit()}catch{lastAudit=0}
}
function renderAudit(){
  const groups=new Map();
  for(const sample of archive){
    if(sample.stale||sample.time<now()-86400)continue;
    const id=sample.linux.busy+"-"+sample.windows.busy;
    if(!groups.has(id))groups.set(id,[]);
    groups.get(id).push(sample);
  }
  const tbody=$("observations");tbody.replaceChildren();
  for(const rows of [...groups.values()].sort((a,b)=>b.at(-1).time-a.at(-1).time)){
    const latest=rows.at(-1);
    const row=tbody.insertRow();
    const stats=k=>{
      const vals=rows.filter(m=>m[k+"_avg_pct"]!=null&&m[k+"_peak_pct"]!=null);
      if(!vals.length)return "—";
      const avg=vals.reduce((n,m)=>n+m[k+"_avg_pct"],0)/vals.length;
      return pct(Math.round(avg))+" / "+pct(Math.max(...vals.map(m=>m[k+"_peak_pct"])));
    };
    const ram=rows.map(m=>m.ram_min_mib).filter(m=>m!=null);
    for(const x of [latest.linux.busy,latest.windows.busy,rows.length,stats("cpu"),stats("disk"),
        ram.length?(Math.min(...ram)/1024).toFixed(1)+" GiB":"—",Math.max(...rows.map(m=>m.waiting)),clock(latest.time)])cell(row,String(x));
  }
  if(!tbody.rows.length)empty(tbody,8,"Collecting the first minute of observations…");
}
$("openAudit").onclick=()=>{
  const p=$("breakdown");p.hidden=!p.hidden;
  $("openAudit").setAttribute("aria-expanded",String(!p.hidden));
  $("openAudit").textContent=p.hidden?"Load history ↓":"Load history ↑";
  if(!p.hidden){renderAudit();loadAudit()}
};
for(const key of ["mode","period"])$(key).addEventListener("click",e=>{
  const btn=e.target.closest("button");if(!btn)return;
  for(const b of $(key).children)b.setAttribute("aria-pressed",String(b===btn));
  if(key==="mode"){mode=btn.dataset.mode;$("completed").closest(".tablewrap").scrollTop=0}
  else{period=Number(btn.dataset.period);if(period!==5)loadAudit()}
  refresh();syncClock();
});
$("repo").onchange=()=>{try{localStorage.setItem("stq.repo",$("repo").value)}catch{}refresh()};
$("manageLink").onclick=()=>$("fleetOpen").click();
document.addEventListener("click",e=>{
  if(!e.target.closest("#tools")||e.target.closest("#tools button,#tools a"))$("tools").open=false;
});
document.addEventListener("keydown",e=>{
  if(e.key==="Escape"&&$("tools").open){$("tools").open=false;$("tools").querySelector("summary").focus()}
});
window.addEventListener("hashchange",()=>{lastTable="";lastBoard="";refresh()});
window.addEventListener("resize",()=>{if(state&&!$("fullDashboard").hidden)renderMetrics()});
showPage();setInterval(syncClock,1000);poll();

/* Local PC service manager. No shell, credentials or paths pass through the form. */
(()=>{
 const dlg=$("fleetManager"),repo=$("fmRepo"),os=$("fmPlatform"),slot=$("fmSlot");
 let info={},snapshot={},review=null,locked=false,seq=0,timer;
 const node=(type,text,cls)=>{const n=document.createElement(type);n.textContent=text;if(cls)n.className=cls;return n};
 const action={start:"Start",stop:"Stop",install:"Install",remove:"Remove",maintenance:"Maintenance",provision:"Dependencies"};
 let maintenance=false,lastTick="",lastInfo=0;
 const titles={after:"Stop after job",balance:"Balance",drain:"Drain",recover:"Recover",resume:"Resume parked"};
 let view="services";
 function panel(use){
   view=use===true?"maintenance":use||"services";
   maintenance=view==="maintenance";
   for(const [k,b,body] of [["services","fmServices","fmServiceBody"],["health","fmHealth","fhPanel"],["templates","fmTemplates","ftPanel"],["maintenance","fmMaintenance","fmSession"]]){
     $(b).setAttribute("aria-pressed",String(view===k));$(body).hidden=view!==k;
   }
   $("fmPicker").hidden=view==="templates";$("fmLog").hidden=view==="templates";
   notice();renderWatch();diagnostics();if(view==="templates")shelf();
   dlg.scrollTop=0
 }
 $("fmTemplates").onclick=()=>panel("templates");
 $("fmHealth").onclick=()=>panel("health");

 const toolNames={git:"Git",node:"Node.js",python:"Python",rust:"Rust",pwsh:"PowerShell 7",dotnet:".NET",java:"Java"};
 const buttons=(text,fn,cls="")=>{const b=node("button",text,cls);b.type="button";b.onclick=fn;return b};
 const items=()=>info.library?.items||[],links=()=>info.library?.links||[];
 const baseLabel=platform=>platform==="LINUX"?"stq-linux":"stq-win";
 const base=platform=>({platform,id:0,name:platform==="LINUX"?"Linux base":"Windows base",tools:[],labels:[],disk_gib:0,ram_gib:0});
 const toolList=v=>v.map(k=>toolNames[k]||k).join(", ");
 const labelsFor=item=>[baseLabel(item.platform),...item.labels].join(", ");
 const requirements=item=>[toolList(item.tools),item.disk_gib?item.disk_gib+" GiB disk":"",item.ram_gib?item.ram_gib+" GiB RAM":""].filter(Boolean).join("  ·  ")||"No additional requirements";
 const field=$("ftSelect");
 let editing=null,filter=false,healthKey="",shelfKey="",lastSelect="";
 function selected(){
   return items().find(v=>v.platform===os.value&&v.id===Number(field.value))
 }
 function options(){
   const key=JSON.stringify([os.value,info.library?.revision,info.library?.unavailable]);
   if(lastSelect===key)return;
   lastSelect=key;
   const keep=selected()?.id||0;
   field.replaceChildren(...[base(os.value),...items().filter(v=>v.platform===os.value)].map(v=>new Option(v.name,v.id)));
   field.value=String(keep)
 }
 function checks(item,box){
   const data=info.health,h=data?.hosts?.find(v=>v.platform===item.platform);
   const bad=!data?.fresh||!h||now()-data.at>150||h.error;
   const misses=bad?[]:item.tools.filter(v=>!h.tools.includes(v));
   const needs=[bad?null:misses.length?"Missing "+toolList(misses):"",
    !bad&&item.disk_gib&&(h.disk??-1)<item.disk_gib?"Need "+item.disk_gib+" GiB free disk":"",
    !bad&&item.ram_gib&&(h.memory??-1)<item.ram_gib?"Need "+item.ram_gib+" GiB RAM":""].filter(Boolean);
   const issue=bad?(h?.error||"Refresh checks in Health"):needs.join(" · ");
   box.className="ft-check "+(issue?"amber":"green");
   box.textContent=issue||"Host checks passed · "+requirements(item);
   return !!issue
 }
 field.onchange=()=>suggest();
 async function change(edit,message,revision=info.library?.revision){
   if(locked)return;
   const n=++seq;busy(true);notice("Saving on this PC…");
   try{
     const out=await api({action:"templates",revision,edit});
     if(n!==seq||!dlg.open)return;
     Object.assign(info,out);editing=null;busy(false);healthKey=shelfKey="";
     draw();notice(message);dlg.scrollTop=0;
   }catch(e){
     if(n!==seq||!dlg.open)return;
     busy(false);notice(e.message,true);dlg.scrollTop=0;
     if(!editing){healthKey=shelfKey="";draw()}
   }
 }
 function openEditor(item,copy=false){
   editing={id:copy?0:item.id,revision:info.library.revision};
   $("ftTitle").textContent=editing.id?"Edit template":"New template";
   $("ftName").value=copy?item.name+" copy":item.name;
   $("ftOS").value=item.platform;
   $("ftLabels").value=item.labels.join(", ");
   $("ftDisk").value=item.disk_gib;$("ftRam").value=item.ram_gib;
   $("ftTools").replaceChildren();
   for(const key of info.library.tools){
     const label=node("label",""),input=node("input","");
     input.type="checkbox";input.value=key;input.checked=item.tools.includes(key);
     label.append(input,toolNames[key]||key);$("ftTools").append(label)
   }
   notice();shelf();preview();dlg.scrollTop=0;$("ftName").focus();$("ftName").select()
 }
 function draft(){
   return {id:editing.id,name:$("ftName").value.trim(),platform:$("ftOS").value,
      labels:$("ftLabels").value.toLowerCase().split(",").map(s=>s.trim()).filter(Boolean),
      tools:Array.from($("ftTools").querySelectorAll("input:checked"),el=>el.value),
      disk_gib:Number($("ftDisk").value),ram_gib:Number($("ftRam").value)}
 }
 function preview(){
   if(!editing)return;
   const item=draft(),count=links().filter(l=>l.template===item.id).length;
   $("ftBase").textContent="Always adds "+baseLabel(item.platform)+" · up to 5 comma-separated labels"+(count?" · "+count+" comparisons affected":"");
   checks(item,$("ftPreview"))
 }
 $("ftEditor").oninput=preview;
 $("ftEditor").onsubmit=e=>{e.preventDefault();if(editing)change({kind:"save",item:draft()},"Template saved. Existing services are unchanged.",editing.revision)};
 $("ftNew").onclick=()=>openEditor({...base(os.value),name:"",disk_gib:20,ram_gib:2});
 $("ftCancel").onclick=()=>{editing=null;shelfKey="";notice();shelf()};
 // Host provisioning and runner registration are separately reviewed changes.
 function missingFor(item){
    const h=info.health,host=h?.hosts?.find(r=>r.platform===item.platform);
    if(!host||host.error||!h.fresh||now()-h.at>150)return null;
    return item.tools.filter(t=>!host.tools.includes(t))
 }
 function updateTools(){
   for(const row of $("ftItems").querySelectorAll("[data-tools]")){
     const item=items().find(i=>i.id===Number(row.dataset.tools));if(!item)continue;
     const missing=missingFor(item),mark=row.querySelector("span"),button=row.querySelector("button");
     mark.textContent=!missing?"Refresh Health to check tools":missing.length?"Missing · "+toolList(missing):"Required tools detected";
     mark.className=missing&&!missing.length?"green":"amber";
     button.hidden=!missing?.length
   }
 }
 function resetPackages(){
   $("fpReview").hidden=true;$("fmExpiry").hidden=false;$("fmCheck").hidden=false;$("fmApply").hidden=false
 }
 function packageClock(){
    const d=review?.dependencies;if(!d)return;
    const left=Math.max(0,d.until-now());
    $("fpTime").textContent=left?"Review valid for "+Math.floor(left/60)+":"+String(left%60).padStart(2,"0"):"Expired · review again";
    validate()
 }
 setInterval(packageClock,1000);
 function packageRows(container,list){
    container.replaceChildren();
    for(const entry of list){
       const row=node("details","","fp-row"),head=node("summary","");
       head.append(node("b",entry.name),node("code",entry.version));row.append(head,node("small","SHA-256 · "+entry.sha256));
       container.append(row)
    }
 }
 async function prepare(item){
    if(locked||!item?.id)return;
    const n=++seq;busy(true);notice("Checking package versions and dependencies…");dlg.scrollTop=0;
    try{
       const v=await api({action:"prepare",template:item.id,platform:item.platform,revision:info.library.revision});
       if(n!==seq||!dlg.open)return;
       const d=v.dependencies,roots=d.packages.filter(p=>p.direct),deps=d.packages.filter(p=>!p.direct);
       review=v;
       $("fmBrowse").hidden=true;$("fmReview").hidden=false;$("fpReview").hidden=false;$("fmExpiry").hidden=true;
       $("fmAction").textContent="Install missing tools";
       const dl=$("fmSummary");dl.replaceChildren();
       for(const [k,val] of [["Host",info.machine+" / "+d.host],["Template",d.template.name],["Missing",toolList(d.missing)],["Source",d.source]])dl.append(node("dt",k),node("dd",val));
       $("fpCount").textContent=d.packages.length+" new package"+(d.packages.length===1?"":"s");
       $("fpExtras").open=false;$("fpExtras").hidden=!deps.length;
       $("fpExtraCount").textContent=deps.length+" supporting package"+(deps.length===1?"":"s");
       packageRows($("fpRoots"),roots);packageRows($("fpDependencies"),deps);
       $("fpBlocked").hidden=!d.blocked;$("fpBlocked").textContent=d.blocked||"";
       $("fmImpact").textContent="These versions install for the entire "+d.host+" environment, across repositories. Expand a package to check its SHA-256. STQ rechecks before installation. Partial installs can remain if a later step fails. Runner registration stays separate."+(d.template.platform==="WIN"?" Windows may request administrator approval. Existing services may need a restart to see PATH changes.":" APT runs as root in this guest.");
       $("fmCheck").hidden=!!d.blocked;$("fmApply").hidden=!!d.blocked;
       $("fmCheckText").textContent="Type "+d.confirmation+" to request approval on this PC";
       $("fmTyped").value="";$("fmTyped").placeholder=d.confirmation;
       $("fmApply").textContent="Review on PC";$("fmApply").className="fm-ok";
       notice();busy(false);packageClock();dlg.scrollTop=0
    }catch(e){
       if(n!==seq||!dlg.open)return;
       review=null;busy(false);draw();notice(e.message,true);dlg.scrollTop=0
    }
 }
 $("fpResolve").onclick=()=>prepare(selected());
 function useTemplate(item){
   os.value=item.platform;options();field.value=String(item.id);panel(false);suggest(true);
   $("fmInstaller").scrollIntoView({block:"nearest"});field.focus({preventScroll:true})
 }
 function confirmInline(box,text,ok,fn){
   const bar=node("div","","ft-actions");
   bar.append(node("strong",text),buttons("Cancel",()=>{shelfKey="";shelf()}),buttons(ok,fn,"fm-danger"));
   box.replaceChildren(bar)
 }
 function shelf(){
   $("ftEditor").hidden=!editing;$("ftShelf").hidden=!!editing;
   if(editing){preview();return}
   const key=JSON.stringify(info.library||null);
   if(key===shelfKey){updateTools();return}
   shelfKey=key;
   const root=$("ftItems");root.replaceChildren();
   const unavailable=!info.library||info.library.unavailable;
   $("ftNew").disabled=unavailable;
   if(unavailable){root.append(node("p","Template storage is unavailable. Check the collector and its data folder.","amber"));return}
   for(const item of [...items(),base("LINUX"),base("WIN")]){
     const card=node("article","","ft-card"),head=node("div","","ft-head"),actions=node("div","","ft-actions");
     head.append(node("strong",item.name),node("span",(item.platform==="WIN"?"Windows":"Linux")+(item.id?"":" · built in"),"ft-eyebrow"));
     card.append(head,node("code",labelsFor(item)),node("small",requirements(item)));
     if(item.id&&item.tools.length){
       const prep=node("div","","fp-missing");prep.dataset.tools=item.id;
       prep.append(node("span",""),buttons("Review dependencies →",()=>prepare(item)));card.append(prep)
     }
     const attached=links().filter(l=>l.template===item.id);
     if(attached.length){
       const detail=node("details","");
       detail.append(node("summary",attached.length+" linked comparison"+(attached.length===1?"":"s")));
       for(const l of attached){
         const row=node("div","","ft-actions");
         row.append(node("small",l.repo+" / "+Focus.runnerLabel({repo:l.repo,runner:l.registered},snapshot.runners)),buttons("Detach",()=>confirmInline(row,"Remove comparison?","Detach",
           ()=>change({kind:"forget",rid:l.rid,registered:l.registered},"Comparison detached."))));
         detail.append(row)
       }
       card.append(detail)
     }
     actions.append(buttons("Use for install",()=>useTemplate(item),"fm-ok"));
     if(item.id)actions.append(buttons("Edit",()=>openEditor(item)));
     actions.append(buttons("Duplicate",()=>openEditor(item,true)));
     if(item.id&&!attached.length)actions.append(buttons("Delete",()=>confirmInline(actions,"Delete "+item.name+"?","Delete template",
       ()=>change({kind:"delete",id:item.id},"Template deleted.")),"ft-remove"));
     card.append(actions);root.append(card)
   }
   updateTools()
 }
 const needsAttention=r=>!["healthy","parked"].includes(r.status);
 function diagnostics(){
   const data=info.health||{},rows=(data.rows||[]).filter(r=>r.repo===repo.value);
   const alerts=rows.filter(needsAttention).length;
   $("fmHealthCount").textContent=alerts?"· "+alerts:"";
   if(view!=="health")return;
   $("fhStamp").textContent=data.checking?"Reading services…":data.at?(data.fresh?"Checked ":"Stale · ")+new Date(data.at*1000).toLocaleTimeString()+" · every 90s":"Waiting for first sample";
   $("fhScan").disabled=locked||!!data.checking;
   $("fhFilter").setAttribute("aria-pressed",String(filter));
   const key=JSON.stringify([repo.value,data.hosts,rows,info.library?.revision,filter,data.fresh]);
   if(key===healthKey)return;
   healthKey=key;
   const cards=$("fhHosts");cards.replaceChildren();
   for(const h of data.hosts||[]){
     const card=node("div","","fh-host");
     card.append(node("b",h.platform==="WIN"?"Windows":info.distro||"WSL"),node("small",h.error||((h.disk??"—")+" GiB disk · "+(h.memory??"—")+" GiB RAM free"),h.error?"amber":""));
     if(!h.error)card.append(node("small",toolList(h.tools)||"No system tools detected"));
     cards.append(card)
   }
   const list=$("fhList"),open=new Map(Array.from(list.querySelectorAll("details[open]"),d=>[d.dataset.ref,d.querySelector("select")?.value]));
   list.replaceChildren();
   $("fhCount").textContent=rows.length+" local  /  "+rows.filter(r=>r.status==="healthy").length+" healthy  /  "+alerts+" to check";
   if(!rows.length)list.append(node("p","No verified local bindings for this repository yet. Check the Services list for external runners."));
   else if(filter&&!alerts)list.append(node("p","All local services are healthy or intentionally parked."));
   const rank={error:0,review:1,unknown:2,parked:3,healthy:4};
   for(const r of rows.sort((a,b)=>rank[a.status]-rank[b.status]||a.display.localeCompare(b.display))){
     if(filter&&!needsAttention(r))continue;
     const row=node("details","","fh-row"),head=node("summary",""),s=r.service;
     row.dataset.ref=r.repo+"/"+r.id;row.open=open.has(row.dataset.ref);
     const mark=node("span",r.status,"fh-state "+(r.status==="error"?"red":r.status==="healthy"?"green":r.status==="parked"?"muted":"amber"));
     head.append(mark,node("b",r.display),node("small",s?.state||"—"),node("small",r.fresh?(r.online?"Online":"Offline"):"Unknown"));
     row.append(head);
     const body=node("div","","fh-detail");
     body.append(node("code",s?.name||r.registered));
     if(s)body.append(node("small",[s.pid?"PID "+s.pid:"No PID","Startup "+s.startup,s.account_ok?"Account matches":"Account mismatch",s.path_ok?"Path matches":"Path mismatch",s.restarts?s.restarts+" restarts":""].filter(Boolean).join(" · ")));
     const compatible=items().filter(t=>t.platform===r.platform);
     if(compatible.length){
        const form=node("div","","ft-actions"),select=node("select","");
        select.setAttribute("aria-label","Compare "+r.display+" with template");
        select.append(new Option("Service checks only","0"),...compatible.map(t=>new Option(t.name,t.id)));
        const old=open.get(row.dataset.ref);
        select.value=old&&compatible.some(v=>v.id===Number(old))?old:String(r.template||0);
        form.append(select,buttons("Compare",()=>change({kind:"compare",repo:r.repo,runner:r.id,id:Number(select.value)},"Comparison saved. GitHub labels and services are unchanged.")));
        body.append(form,node("small","Comparison follows this repository and registration name. It changes diagnostics only."))
     }else body.append(buttons("Create a template",()=>{panel("templates");openEditor({...base(r.platform),name:""})}));
     row.append(body);list.append(row);
     if(r.profile||r.issues.length){
       const note=node("div",[r.profile,...r.issues].filter(Boolean).join(" · "),"fh-note "+(r.status==="error"?"red":r.issues.length?"amber":"muted"));
       list.append(note)
     }
   }
 }
 $("fhFilter").onclick=()=>{filter=!filter;diagnostics()};
 $("fhScan").onclick=async()=>{
   const n=seq;$("fhScan").disabled=true;
   try{
     const data=await api({action:"inspect"});
     if(n!==seq||!dlg.open)return;
     info.health=data.health;diagnostics()
   }catch(e){if(n===seq){notice(e.message,true);$("fhScan").disabled=false}}
 };
 const all=()=>$("fmHostScope").checked;
 function renderWatch(){
   const m=snapshot.maintenance;
   $("fmCount").textContent=m?.rules?.length?"· "+m.rules.length:"";
   if(!maintenance)return;
   const current=snapshot.current||{},cap=snapshot.capacity||{};
   const live=$("fmLive"),queues=$("fmQueues"),active=$("fmActive");
   live.replaceChildren();queues.replaceChildren();active.replaceChildren();
   const fresh=!!m?.fresh&&now()-current.time<15;
   const tag=!fresh?"Waiting for data":({ready:"Headroom available",watch:"Limited headroom",hold:"High load",check:"Sampling"})[m.load]||"Sampling";
   const stat=node("div","","fm-stat");
   stat.append(node("b",tag,!fresh||m.load!=="ready"?"amber":"green"),node("span",m?.checked?"GitHub · "+duration(Math.max(0,now()-m.checked))+" ago":"Checking GitHub"));
   live.append(stat);
   const data=node("div","","fm-stats");
   for(const [title,value,unit] of [["CPU · 1m",cap.cpu_avg_pct,"%"],["Free RAM",current.ram_free_mib==null?null:(current.ram_free_mib/1024).toFixed(1)," GiB"],["Disk · 1m",cap.disk_avg_pct,"%"],["Free disk",current.disk_free_gib," GiB"]]){
      const item=node("div","");item.append(node("small",title),node("b",value==null?"—":value+unit));data.append(item)
   }
   live.append(data);
   if(!fresh||m.load!=="ready")live.append(node("p",!fresh?"Changes are paused until a complete poll arrives.":m.reason));
   const byGroup=new Map();
   for(const w of m?.rules||[]){
      if(!byGroup.has(w.group))byGroup.set(w.group,[]);
      byGroup.get(w.group).push(w)
   }
   for(const [group,rows] of byGroup){
      const w=rows[0],box=node("div","","fm-watch"),top=node("div","","fm-stat");
      const btn=node("button","End session");
      btn.disabled=locked||info.running;
      btn.onclick=async()=>{
         if(locked)return;
         busy(true);
         try{await api({action:"cancel",group});await load(repo.value)}
         catch(e){busy(false);notice(e.message,true);draw()}
      };
      top.append(node("b",titles[w.mode]+" · "+rows.length+" runner"+(rows.length===1?"":"s")),btn);
      box.append(top,node("small","Ends "+new Date(w.until*1000).toLocaleTimeString()+" · Ending leaves services in their current state."));
      for(const r of rows){
         const item=node("div","","fm-task");item.append(node("b",r.name),node("span",r.reason,r.phase==="paused"?"red":r.phase==="busy"?"amber":""));
         item.title=r.repo+" · "+r.changes+" changes";box.append(item)
      }
      active.append(box)
   }
   if(m?.parked?.length)active.append(node("p","Parked on this PC · "+m.parked.map(p=>p.name).join(" · "),"fm-parked"));
   for(const l of m?.lanes||[]){
      const row=node("div","","fm-lane"+(repo.value===l.repo?" fm-focus":""));
      const detail=node("div","");
      detail.append(node("b",l.repo.split("/").pop()),node("small",l.slots?l.busy+" busy · "+l.online+"/"+l.slots+" online":"No local runners"));
      detail.title=l.repo;
      const q=node("div","");
      q.append(node("b",l.matching+" matched",l.matching?"green":""),node("small",l.unmatched?l.unmatched+" unmatched":l.matching?"Oldest "+duration(l.oldest_s):"Queue clear"));
      row.append(detail,q);queues.append(row)
   }
   const scope=r=>all()||r.repo===repo.value;
   const included=(snapshot.runners||[]).filter(r=>scope(r)&&r.binding&&r.online);
   const parked=(m?.parked||[]).filter(scope);
   const covered=(m?.rules||[]).some(scope);
   for(const btn of $("fmModes").children){
      const has=btn.dataset.mode==="resume"?parked.length:included.length;
      btn.disabled=!!(locked||info.running||!fresh||!has||covered||has>32)
   }
   const text=covered?"End the active session before changing this scope.":!included.length&&!parked.length?"No eligible local runners in this scope. Add one under Services.":included.length+" online · "+parked.length+" parked · "+(all()?"all repositories":repo.value);
   $("fmScopeNote").textContent=text;
 }
 async function schedule(mode,id=0){
   if(locked)return;
   const n=++seq;busy(true);notice("Preparing maintenance review…");
   try{
      const v=await api({action:"schedule",repo:!id&&all()?"":repo.value,id,mode});
      if(n!==seq||!dlg.open)return;
      review=v;const r=v.review;
      $("fmBrowse").hidden=true;$("fmReview").hidden=false;
      $("fmAction").textContent=titles[r.mode]+" · "+r.targets.length+" runner"+(r.targets.length===1?"":"s");
      const summary=$("fmSummary");summary.replaceChildren();
      for(const p of r.targets)summary.append(node("dt",p.target.display),node("dd",p.repo+" · #"+p.id));
      const win=r.targets.some(p=>p.target.platform==="WIN");
      $("fmImpact").textContent=r.detail+" Approval covers only these services for up to 8 hours or until this collector exits. End the session in Maintenance."+(win?" Windows may prompt for elevation on each change.":"");
      $("fmCheckText").textContent="Type "+r.confirmation+" to continue";
      $("fmTyped").value="";$("fmTyped").placeholder=r.confirmation;
      $("fmApply").textContent="Review on PC";$("fmApply").className="fm-ok";
      notice();busy(false);validate();$("fmTyped").focus()
   }catch(e){if(n===seq){busy(false);draw();notice(e.message,true)}}
 }
 $("fmMaintenance").onclick=()=>panel(true);
 $("fmServices").onclick=()=>panel(false);
 $("fmHostScope").onchange=renderWatch;
 for(const btn of $("fmModes").children)btn.onclick=()=>schedule(btn.dataset.mode);
 $("stqMaintStrip").onclick=()=>{panel(true);$("fleetOpen").click()};
 setInterval(async()=>{
    if(!dlg.open||review||locked||document.hidden||!state?.runners)return;
    const n=seq;
    if(now()-lastInfo>=5){
      lastInfo=now();
      try{
        const next=await api();if(n!==seq||locked||review||!dlg.open)return;
        const changed=next.running||next.last?.at!==info.last?.at;
        if(changed&&!editing){await load(repo.value);return}
        info.health=next.health;
        if(!editing&&next.library?.revision!==info.library?.revision){
          info.library=next.library;shelfKey="";if(view==="templates")shelf()
        }
        diagnostics();suggest();updateTools();if(editing)preview()
      }catch{if(n===seq){notice("Disconnected. Refresh to review runner state.",true);busy(true);$("fmRefresh").disabled=false}return}
    }
    if(n!==seq||locked||review||!dlg.open)return;
    const key=JSON.stringify([state.github_at,state.maintenance?.rules,state.maintenance?.fresh]);
    snapshot=state;
    if(lastTick!==key){
       lastTick=key;
       const saved=slot.value;draw();slot.value=saved;suggest();
    }else if(maintenance)renderWatch()
 },3000);

 function notice(message="",bad=false){
   const line=$("fmNotice");line.hidden=!message;line.textContent=message;line.className=bad?"red":"green";
 }
 function busy(on){
   locked=on;
   for(const b of dlg.querySelectorAll("button:not(#fmClose),select,input"))b.disabled=on;
 }
 async function api(body){
   const r=await fetch("/api/fleet",body?{method:"POST",headers:{"Content-Type":"application/json","X-STQueue":"fleet"},body:JSON.stringify(body)}:{cache:"no-store"});
   const v=await r.json();if(!r.ok||v.error)throw new Error(v.error||"Runner manager unavailable.");return v;
 }
 const proposed=n=>"STQ-"+info.machine+"-"+os.value+"-"+String(n).padStart(2,"0");
 const taken=n=>info.reserved?.includes(proposed(n))||snapshot.runners.some(r=>(r.display||r.name).toUpperCase()===proposed(n));
 function suggest(reset=false){
   if(!snapshot.runners)return;
   options();
   const template=selected();
   $("ftChecks").hidden=!template;
   const blocked=template&&checks(template,$("ftChecks"));
   $("fpResolve").hidden=!template||!missingFor(template)?.length;
   if(reset){let n=1;while(n<=99&&taken(n))n++;slot.value=n>99?"":n}
   const n=Number(slot.value),invalid=!Number.isInteger(n)||n<1||n>99;
   const reason=invalid?"Choose a slot from 01 to 99":taken(n)?"Already allocated on this host":os.value==="LINUX"&&!info.distro?"WSL unavailable":"";
   $("fmProposed").textContent=(invalid?"":proposed(n)+"  ·  ")+(reason||((os.value==="LINUX"?info.distro:"Windows")+" / "+labelsFor(template||base(os.value))));
   $("fmProposed").className=reason?"amber":"green";
   $("fmInstall").disabled=locked||!repo.value||!!reason||!!blocked||info.running||snapshot.current?.stale;
 }
 function draw(){
   const rows=snapshot.runners.filter(r=>r.repo===repo.value).sort((a,b)=>(a.display||a.name).localeCompare(b.display||b.name));
   $("fmHost").textContent="STQ / "+info.machine+"   ·   LOCAL PC";
   $("fmTotals").textContent=rows.length+" registered   /   "+rows.filter(r=>r.busy).length+" busy   /   "+rows.filter(r=>!r.online).length+" offline";
   const box=$("fmList");box.replaceChildren();
   if(!rows.length)box.append(node("p",snapshot.current?.stale?"Waiting for fresh data.":"No self-hosted runners for this repository. Hosted runs still appear in History."));
   for(const r of rows){
     const row=node("div","","fm-line"),name=node("div","");
     const status=!r.online?"Offline":r.busy?"Busy":"Idle";
     name.append(node("b",r.display||r.name),node("small",[r.binding?.legacy?"GitHub · "+r.name:r.os,...(r.labels||[]).filter(l=>!/^(self-hosted|linux|windows|x64)$/i.test(l))].join(" · ")));
     row.append(node("span",status,!r.online?"red":r.busy?"green":"muted"),name);
     const rule=snapshot.maintenance?.rules?.find(w=>w.repo===r.repo&&w.id===r.id);
     if(rule){
        const btn=node("button",titles[rule.mode]);btn.onclick=()=>panel(true);row.append(btn);
     }else if(r.busy&&r.online&&r.binding){
        const btn=node("button","Stop after job");
        btn.disabled=!!(info.running||!snapshot.maintenance?.fresh);
        btn.onclick=()=>schedule("after",r.id);row.append(btn)
     }else if(!r.binding)row.append(node("small","External"));
     else for(const op of (r.online?["stop"]:r.binding.legacy?["start"]:["start","remove"])){
        const btn=node("button",action[op],op==="remove"?"fm-danger":"");
        btn.disabled=!!(info.running||r.busy||snapshot.current?.stale);
        if(r.busy)btn.title="Wait for the current job to finish";
        btn.onclick=()=>plan({op,id:r.id});row.append(btn)
     }
     box.append(row)
   }
   const history=$("fmEvents");history.replaceChildren();
   for(const e of info.events||[])history.append(node("p",new Date(e.at*1000).toLocaleString()+" · "+e.plan.repo+" / "+e.plan.op+" "+e.plan.target.display+(e.plan.versions?.length?" · "+e.plan.versions.join(", "):"")+" · "+e.status,e.ok?"":"red"));
   if(!history.children.length)history.append(node("p","No changes recorded yet."));
   suggest(true);renderWatch();diagnostics();if(view==="templates")shelf();
 }
 function result(){
   const e=info.last;
   if(!e?.plan||(e.plan.op!=="provision"&&e.plan.repo!==repo.value&&!info.running)){notice();return}
   notice(action[e.plan.op]+" "+e.plan.target.display+" · "+e.status,e.ok===false)
 }
 async function load(prefer){
   const n=++seq;review=null;clearTimeout(timer);
   $("fmBrowse").hidden=false;$("fmReview").hidden=true;resetPackages();
   busy(true);notice("Checking fleet…");
   try{
     const [m,s]=await Promise.all([api(),fetch("/api/status",{cache:"no-store"}).then(r=>r.json())]);
     if(n!==seq||!dlg.open)return;
     info=m;snapshot=s;
     repo.replaceChildren(...s.repos.map(r=>new Option(r,r)));
     if(s.repos.includes(prefer))repo.value=prefer;
     busy(false);draw();result();
     if(info.running){busy(true);timer=setTimeout(()=>load(repo.value),2400)}
   }catch(e){if(n===seq){notice(e.message,true);$("fmRefresh").disabled=false}}
 }
 function validate(){
   const r=review?.review||review?.dependencies;
   $("fmApply").disabled=locked||!review||!!r?.blocked||(r||review.plan).until<=now()||$("fmTyped").value!==(r?r.confirmation:review.plan.target.display)
 }
 async function plan(fields){
   if(locked)return;
   const n=++seq;busy(true);notice("Verifying repository access and runner state…");
   try{
     const v=await api({action:"plan",repo:repo.value,...fields});
     if(n!==seq||!dlg.open)return;
     review=v;const p=v.plan;
     $("fmBrowse").hidden=true;$("fmReview").hidden=false;
     $("fmAction").textContent=action[p.op]+" "+p.target.display;
     const summary=$("fmSummary");summary.replaceChildren();
     const linux=p.target.platform==="LINUX";
     for(const [k,value] of [["Repository",p.repo],["Machine",info.machine+" / "+p.distro],["GitHub name",p.registered],p.op==="install"?["GitHub labels",labelsFor(p.template||base(p.target.platform))]:["Registration","#"+p.id]]){
        summary.append(node("dt",k),node("dd",value))
     }
     if(p.template)summary.append(node("dt","Template"),node("dd",p.template.name),node("dt","Preflight"),node("dd",requirements(p.template)));
     $("fmImpact").textContent=({install:"Workflow code from this repository will run on this PC. Only install for trusted workflows. STQ verifies the download and creates a dedicated service account. "+(linux?"WSL must be running. Docker access is excluded.":"Windows will request administrator approval."),
     start:"Start this service and accept jobs for this repository.",stop:"Stop this service after an idle check. New jobs may queue. A host restart can start the service again.",
     remove:"Remove this stopped service and its GitHub registration. Files stay on disk and the slot cannot be reused until manually cleared."})[p.op];
     $("fmCheckText").textContent="Confirm runner name";
     $("fmTyped").value="";$("fmTyped").placeholder=p.target.display;
     $("fmApply").textContent=action[p.op]+" on PC";$("fmApply").className=p.op==="remove"?"fm-danger":"fm-ok";
     notice();busy(false);validate();$("fmTyped").focus()
   }catch(e){if(n===seq){busy(false);draw();notice(e.message,true)}}
 }
 $("fmTyped").oninput=validate;
 $("fmApply").onclick=async()=>{
    validate();if($("fmApply").disabled)return;
    const n=++seq;busy(true);
    try{const policy=!!review.review;await api({action:review.dependencies?"provision":policy?"authorize":"apply",token:review.token,confirm:$("fmTyped").value});if(n===seq){if(policy)panel(true);await load(repo.value)}}
    catch(e){if(n===seq){review=null;notice(e.message,true);$("fmBack").disabled=false}}
 };

 $("fleetOpen").onclick=()=>{dlg.showModal();load($("repo").value)};
 $("fmClose").onclick=()=>dlg.close();
 dlg.addEventListener("close",()=>{editing=null;shelfKey=healthKey="";filter=false;$("fmHostScope").checked=false;panel(false);seq++;review=null;clearTimeout(timer);$("fmTyped").value=""});
 $("fmRefresh").onclick=$("fmBack").onclick=()=>load(repo.value);
 $("fmInstall").onclick=()=>plan({op:"install",os:os.value,slot:Number(slot.value),...(selected()?{template:selected().id,revision:info.library.revision}:{})});
 repo.onchange=()=>{$("fmHostScope").checked=false;draw();result()};os.onchange=()=>suggest(true);slot.oninput=()=>suggest();
})();
