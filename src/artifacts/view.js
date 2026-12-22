"use strict";

const $=id=>document.getElementById(id);
const now=()=>Math.floor(Date.now()/1000);
const count=n=>n.toLocaleString();
const when=(t,time=false)=>t?new Date(t*1000).toLocaleString(undefined,{month:"short",day:"numeric",year:"numeric",...(time?{hour:"2-digit",minute:"2-digit"}:{})}):"—";
const bytes=n=>{
  const p=n?Math.min(4,Math.floor(Math.log(n)/Math.log(1024))):0;
  return (n/1024**p).toFixed(p===0?0:p>2?2:1)+" "+["B","KiB","MiB","GiB","TiB"][p];
};
const sum=list=>list.reduce((total,i)=>total+i.bytes,0);
function node(tag,text,cls){
  const e=document.createElement(tag);e.textContent=text;if(cls)e.className=cls;return e;
}
function link(text,url){
  const e=node("a",text,"blue");e.href=url;e.target="_blank";e.rel="noreferrer";return e;
}
function cell(tr,...kids){const td=tr.insertCell();td.append(...kids);return td}
let state={},revision=null,items=[],source="all",page=0,sort="created",reverse=true;
let connected=false,locked=false,review=null,signature="",pending=false;
const selected=new Set(),pageSize=50;
const label=s=>s==="local"?"Cache":s==="archive"?"Archive":"GitHub";
const batchLimit=100;
const cutoff=()=>Number($("age").value)*86400;
function eligible(i){
  return i.verified&&i.rid>0&&i.run>0&&i.created>0&&i.created<=now()-cutoff()&&
    ((i.source==="local"&&i.pr>0&&!!i.stamp)||(i.source==="github"&&i.id>0&&i.expires>now()));
}
function blockedReason(i){
  if(i.source==="archive")return "Local main archives are kept on this PC.";
  if(!i.verified||!i.created)return "Protected. Only verified PR packages can be cleaned up.";
  if(i.source==="github"&&i.expires<=now())return "Expired on GitHub. Refresh the inventory.";
  const at=i.created+cutoff();
  if(at>now()){
    if(i.source==="github"&&i.expires<=at)return "Recent. Expires on GitHub "+when(i.expires,true)+" before it qualifies for cleanup.";
    return "Recent. Meets the "+$("age").value+"-day age filter on "+when(at,true)+".";
  }
  return "Protected. The package identity could not be verified.";
}
function cleanupBlock(chosen){
  if(!chosen.length||chosen.length>batchLimit)return "Choose up to 100 files.";
  const first=chosen[0],blocked=chosen.filter(i=>!eligible(i));
  if(blocked.length===1)return blockedReason(blocked[0]);
  if(blocked.length)return blocked.length+" files are ineligible. Only verified PR packages aged "+$("age").value+"+ days qualify.";
  if(!chosen.every(i=>i.source===first.source&&i.repo===first.repo&&i.rid===first.rid))
    return "Choose one repository and storage location for cleanup.";
  if(!connected||!state.updated||now()-state.updated>3900)return "Refresh the inventory before cleanup.";
  if(locked||state.busy)return "Wait for the current operation to finish.";
  if(!state.inventories?.some(p=>p.repo===first.repo&&p.rid===first.rid&&p.managed&&p.complete))
    return "Cleanup requires a complete managed inventory.";
  return "";
}
function notice(text,error=false){
  $("message").textContent=text;
  $("message").hidden=!text;
  $("message").className=error?"error-alert":"green";
}
async function post(data){
  const r=await fetch("/api/artifacts",{method:"POST",headers:{"Content-Type":"application/json","X-STQueue":"artifacts"},body:JSON.stringify(data)});
  const response=await r.json();
  if(!r.ok||response.error)throw Error(response.error||"Action refused");
  return response;
}
function change(){
  page=0;selected.clear();render();
}
function chooseSource(value){
  source=value;
  for(const b of $("sources").children)b.setAttribute("aria-pressed",String(b.dataset.source===source));
  change();
}
function summary(list){
  const local=list.filter(i=>i.source==="local"),remote=list.filter(i=>i.source==="github");
  const eligibleRows=list.filter(eligible),total=sum(list);
  const archive=list.filter(i=>i.source==="archive");
  const datasets=[local,archive,remote,eligibleRows];
  for(const [i,card] of Array.from($("cards").children).entries()){
    const files=datasets[i],size=sum(files),n=count(files.length);
    const loading=i<2?!state.local_at:!state.updated;
    card.querySelector("strong").textContent=loading?"…":bytes(size);
    card.querySelector("small").textContent=loading?"Scanning…":[
      n+" packages · "+count(new Set(files.map(x=>x.runner)).size)+" runners",
      n+" files · "+count(files.length/2)+" pairs",
      n+" unexpired artifacts",
      n+" PR packages · "+$("age").value+"+ days"
    ][i];
    card.querySelector("progress").value=total?100*size/total:0;
    card.querySelector("progress").title=total?Math.round(100*size/total)+"% of listed bytes":"";
    card.setAttribute("aria-pressed",String(i===3?$("ready").checked:!$("ready").checked&&source===card.dataset.pick));
  }
}
const runnerLabel=i=>i.source==="local"&&i.family&&i.family!==i.name?i.family:i.runner;
function storageBreakdown(scope){
  const groups=new Map(),at=state.updated;
  const title=i=>(!$("repo").value?i.repo+" / ":"")+(i.family||i.name);
  let total=0,soon=0;
  for(const i of scope){
    if(i.source!=="github")continue;
    const name=title(i),g=groups.get(name)||{name,size:0,n:0,expires:0};
    g.n++;g.size+=i.bytes;total+=i.bytes;
    if(i.expires>at && i.expires<=at+7*86400){g.expires+=i.bytes;soon+=i.bytes}
    groups.set(name,g);
  }
  const out=$("spaceRows");
  out.replaceChildren();
  $("spaceTotal").textContent=!at?"Reading inventory…":!total?"No files":bytes(total)+" now  ·  "+bytes(total-soon)+" in 7 days";
  if(!at||!total)return;
  function row(...parts){
    const line=node("div",null,"space-row");
    line.append(...parts.map(p=>typeof p==="string"?node("span",p):p));
    out.append(line);
  }
  row("Package","Share","Files","Size","Due ≤ 7d");
  for(const g of [...groups.values()].sort((a,b)=>b.size-a.size)){
    const share=node("div",null,"space-share"),bar=node("progress",null);
    bar.max=total;bar.value=g.size;bar.setAttribute("aria-label",g.name+" share of GitHub bytes");
    const pct=g.size*100/total;
    share.append(bar,node("span",pct>0&&pct<.1?"<0.1%":pct.toFixed(1)+"%"));
    row(g.name,share,count(g.n),bytes(g.size),node("span",g.expires?bytes(g.expires):"—","muted"));
  }
}
function render(){
  const repo=$("repo").value,query=$("search").value.trim().toLowerCase();
  const scope=items.filter(i=>!repo||repo===i.repo);
  const profiles=(state.inventories||[]).filter(p=>!repo||p.repo===repo);
  const manages=profiles.some(p=>p.managed);
  const selectedRepo=repo&&profiles[0];
  const info=selectedRepo?.default_branch?" · "+selectedRepo.default_branch:"";
  $("integration").textContent=!repo?profiles.length+" repositories · "+profiles.filter(p=>p.managed).length+" with managed storage":
    (manages?"Managed storage · PR cache and verified pairs":"Inventory only · GitHub Actions")+info;
  $("cards").classList.toggle("readonly",!manages);
  for(const e of document.querySelectorAll('[data-pick]:not([data-pick="github"]),.ready,#age,#sources,#managedFooter'))e.hidden=!manages;
  if(!manages){source="all";$("ready").checked=false}
  $("review").hidden=!manages;
  $("archiving").hidden=!selectedRepo?.managed;
  $("inventory").classList.toggle("readonly",!manages);
  summary(scope);
  storageBreakdown(scope);
  const saved=new Set(scope.filter(i=>i.source==="archive").map(i=>i.repo+"|"+i.id+"|"+i.stamp));
  const filtered=scope.filter(i=>(source==="all"||i.source===source)&&(!$("ready").checked||eligible(i))&&
    (!query||[i.name,i.repo,runnerLabel(i),i.runner,i.branch,i.sha,i.pr?"#"+i.pr:"",i.run,i.id].join(" ").toLowerCase().includes(query)));
  filtered.sort((a,b)=>(a[sort]-b[sort])*(reverse?-1:1));
  page=Math.max(0,Math.min(page,Math.ceil(filtered.length/pageSize)-1));
  const start=page*pageSize,list=filtered.slice(start,start+pageSize);
  const files=$("files");files.replaceChildren();
  const rows=[];
  function check(i,value){
    if(value&&selected.size<batchLimit)selected.add(i.key);else if(!value)selected.delete(i.key);
  }
  for(const i of list){
    const tr=files.insertRow(),isLocal=i.source==="local",archived=i.source==="archive";
    runInspector.bind(tr,i,()=>items.filter(x=>x.repo===i.repo && x.run===i.run));
    const pick=node("input","");pick.type="checkbox";
    pick.setAttribute("aria-label","Select "+i.name+" run "+i.run);
    rows.push({i,tr,pick});
    pick.onchange=()=>{check(i,pick.checked);updateSelection()};
    tr.addEventListener("click",event=>{
      if(event.target.closest("a,input,button,label,select")||window.getSelection()?.toString())return;
      if(!pick.disabled){check(i,!pick.checked);updateSelection()}
    });
    tr.addEventListener("keydown",event=>{
      if(event.target===tr&&event.key===" "){event.preventDefault();if(!event.repeat)pick.click()}
    });
    cell(tr,pick);
    cell(tr,node("span",label(i.source),"signal "+(isLocal||archived?"green":"blue")),node("small",archived?"Main pair":runnerLabel(i)||"Actions"));
    const name=cell(tr,node("b",i.name),node("small",i.repo));
    name.title=isLocal?runnerLabel(i)+" · "+i.name:i.name+" · ID "+i.id;
    if(archived)name.title=archiveRoot(i)+"\\"+i.run+" · "+i.stamp+" · copied "+when(i.archived_at,true);
    const url="https://github.com/"+i.repo;
    const ref=i.pr?link("#"+i.pr,url+"/pull/"+i.pr):node("span",i.verified?"PR build":i.branch||"—");
    const run=node("small",i.run?"Run "+i.run:"No linked run");
    if(i.run){
      const github=link("↗",url+"/actions/runs/"+i.run);
      github.className="rd-out";github.title="Open run on GitHub";run.prepend(github);
    }
    cell(tr,ref,run).title=i.branch||"";
    const days=Math.floor((now()-i.created)/86400);
    cell(tr,when(i.created),node("small",i.created?(days<=0?"Today":days+"d ago"):"Unknown")).title=when(i.created,true);
    cell(tr,bytes(i.bytes)).title=count(i.bytes)+" bytes";
    cell(tr,archived?"Kept":isLocal&&i.expires<=now()?"Next save":when(i.expires)).title=isLocal?"On the next save after "+when(i.expires,true):when(i.expires,true);
    const ready=eligible(i);
    const status=node("span",ready?"Eligible":!i.verified?"Protected":i.expires<=now()&&!isLocal?"Expired":"Recent",ready?"tag amber":"tag muted");
    status.title=ready?"Verified PR package":blockedReason(i);
    pick.title="Select for inspection · "+status.title;
    if(archived||saved.has(i.repo+"|"+i.id+"|"+i.stamp)){
      status.textContent=archived?"Verified":"Archived";
      status.className="tag green";
      status.title="Protected from cleanup · SHA-256 matched at copy. Use Verify on disk for a fresh check.";
    }
    cell(tr,status);
  }
  if(!list.length){
    const empty=cell(files.insertRow(),state.busy||(!connected?"Connecting…":!scope.length&&selectedRepo?.complete?"No unexpired GitHub artifacts for "+repo+".":!scope.length&&selectedRepo?"Inventory unavailable. Check the scan status.":"No artifacts match these filters."));
    empty.colSpan=manages?8:7;empty.className="empty";
  }
  // Selection is read-only. A cleanup preview must independently qualify every file.
  const candidates=filtered.filter(eligible);
  const oneLocation=new Set(candidates.map(i=>i.repo+"/"+i.source)).size===1;
  function updateSelection(){
    const chosen=[...selected].map(k=>items[k]),first=chosen[0];
    const atLimit=chosen.length>=batchLimit;
    for(const {i,tr,pick} of rows){
      pick.checked=selected.has(i.key);
      pick.disabled=locked||(!pick.checked&&atLimit);
      tr.classList.toggle("chosen",pick.checked);
    }
    const pickedHere=list.filter(i=>selected.has(i.key)).length;
    $("all").disabled=locked||!list.length||(!pickedHere&&atLimit);
    $("all").checked=!!pickedHere&&pickedHere===list.length;
    $("all").indeterminate=!!pickedHere&&!$("all").checked;
    const allowed=chosen.filter(eligible),reason=cleanupBlock(chosen);
    const same=first&&chosen.every(i=>i.source===first.source&&i.repo===first.repo);
    const savings=allowed.reduce((a,i)=>a+(i.source==="github"?i.bytes/1e9*.25*Math.max(0,i.expires-now())/(30*86400):0),0);
    $("selection").textContent=first?chosen.length+" of 100 selected · "+bytes(sum(chosen))+
      (same?" · "+label(first.source)+" · "+first.repo:""):"Select files to total their size. Double-click a run for details.";
    $("reason").textContent=!manages?"Inventory only. Cleanup is unavailable for this repository.":
      !first?"Only eligible PR packages can be removed.":reason||
      "Ready for cleanup review"+(savings?" · ~$"+savings.toFixed(3)+" to expiry":"");
    $("reason").classList.toggle("blocked",!!first&&manages&&!!reason);
    $("review").disabled=!!reason;
    $("keepEligible").hidden=!manages||!allowed.length||allowed.length===chosen.length;
    $("keepEligible").textContent="Keep eligible selected ("+allowed.length+")";
    $("oldest").hidden=!manages||!!first||!oneLocation;
    $("oldest").textContent="Select oldest "+Math.min(batchLimit,candidates.length)+" eligible";
    $("clear").hidden=!first;
    for(const id of ["clear","oldest","keepEligible"])$(id).disabled=locked;
    renderArchive(scope,repo);
  }
  $("all").onchange=()=>{
    const add=$("all").checked&&selected.size<batchLimit;
    for(const i of list)check(i,add);
    updateSelection();
  };
  $("keepEligible").onclick=()=>{
    for(const key of selected)if(!eligible(items[key]))selected.delete(key);
    updateSelection();
  };
  $("oldest").onclick=()=>{
    for(const i of candidates.sort((a,b)=>a.created-b.created).slice(0,batchLimit))check(i,true);
    $("ready").checked=true;
    if(source==="all")source=candidates[0].source;
    for(const b of $("sources").children)b.setAttribute("aria-pressed",String(b.dataset.source===source));
    sort="created";reverse=false;page=0;
    document.querySelector("[data-sort=created]").textContent="Created ↑";
    document.querySelector("[data-sort=bytes]").textContent="Size";
    render();
  };
  updateSelection();
  $("prev").disabled=!page;$("next").disabled=start+pageSize>=filtered.length;
  $("range").textContent=(filtered.length?count(start+1)+"–"+count(start+list.length)+" of ":"")+count(filtered.length)+" files · "+bytes(sum(filtered));
}
async function sync(){
  if(pending)return;
  pending=true;
  try{
    const res=await fetch("/api/artifacts/state");
    if(!res.ok)throw Error();
    const s=await res.json();
    let changed=false;
    if(revision!==s.revision){
      const listing=await (await fetch("/api/artifacts")).json();
      if(listing.revision!==s.revision)return;
      if(revision!==null&&selected.size)notice("Inventory changed. Please review the refreshed list.",true);
      selected.clear();$("confirm").close();review=null;
      items=listing.items.map((item,key)=>({...item,key}));
      revision=s.revision;changed=true;
      const repo=$("repo"),old=repo.value||new URLSearchParams(location.hash.slice(1)).get("repo");
      const names=[...new Set([...(s.inventories||[]).map(p=>p.repo),...items.map(i=>i.repo)])].sort();
      repo.replaceChildren(new Option("All repositories",""),...names.map(n=>new Option(n,n)));
      repo.value=names.includes(old)?old:names.length===1?names[0]:"";
    }
    if(s.result&&s.result!==state.result)notice(s.result,s.result.includes("Stopped"));
    state=s;connected=true;
    $("notes").hidden=!s.notes.length;
    $("notes").textContent=s.notes.length?"Partial inventory · "+s.notes.join(" · "):"";
    $("fresh").className="muted";
    $("fresh").textContent=s.busy||"Last inventory scan · "+when(s.updated,true);
    $("refresh").disabled=!!s.busy||locked;
    const key=[revision,!!s.busy,s.review?.token,s.result,Math.floor(now()/60),locked].join("|");
    if(changed||key!==signature){signature=key;render()}
  }catch{
    signature="";connected=false;$("refresh").disabled=true;
    $("fresh").className="red";
    $("fresh").textContent="Disconnected · Inventory may be stale. Cleanup disabled.";
    $("confirm").close();render();
  }finally{pending=false}
}
$("refresh").onclick=async()=>{
  $("refresh").disabled=true;
  try{await post({action:"Refresh"});notice("");await sync()}catch(e){notice(e.message,true)}
};
for(const b of $("sources").children)b.onclick=()=>chooseSource(b.dataset.source);
for(const b of $("cards").children)b.onclick=()=>{
  $("ready").checked=b.dataset.pick==="ready";chooseSource($("ready").checked?"all":b.dataset.pick);
};
for(const b of document.querySelectorAll("[data-sort]"))b.onclick=()=>{
  reverse=sort===b.dataset.sort?!reverse:true;sort=b.dataset.sort;
  for(const h of document.querySelectorAll("[data-sort]"))h.textContent=(h.dataset.sort==="bytes"?"Size":"Created")+(h===b?(reverse?" ↓":" ↑"):"");
  page=0;render();
};
for(const id of ["search","ready","age"])$(id).oninput=change;
$("repo").onchange=()=>{history.replaceState(null,"",$("repo").value?"#repo="+encodeURIComponent($("repo").value):location.pathname);$("search").value="";$("ready").checked=false;notice("");chooseSource("all")};
$("prev").onclick=()=>{page--;render()};
$("next").onclick=()=>{page++;render()};
$("clear").onclick=()=>{selected.clear();render()};
$("review").onclick=async()=>{
  const ids=[...selected],snap=revision,chosen=ids.map(k=>items[k]);
  if(cleanupBlock(chosen)){render();return}
  locked=true;render();
  try{
    const data=await post({action:"Preview",revision:snap,ids,days:Number($("age").value)});
    if(snap!==revision)throw Error("Inventory changed. Review again.");
    review=data;
    $("scope").textContent=label(data.source)+" · "+data.repo;
    $("warning").textContent="Permanently delete "+data.count+" verified PR packages ("+bytes(data.bytes)+") from "+label(data.source)+"? This cannot be undone. Copies in the other location stay untouched.";
    $("preview").replaceChildren(...chosen.map(i=>{
      const row=node("div","");row.append(node("b",i.name+(i.pr?" · #"+i.pr:"")),node("small",(runnerLabel(i)||"ID "+i.id)+" · Run "+i.run+" · "+when(i.created)+" · "+bytes(i.bytes)));return row;
    }));
    $("remove").disabled=true;$("typed").value="";$("confirm").showModal();$("typed").focus();
  }catch(e){notice(e.message,true)}
  finally{locked=false;render()}
};
$("typed").oninput=()=>{$("remove").disabled=$("typed").value!=="DELETE"||!review||!connected};
$("cancel").onclick=()=>$("confirm").close();
$("confirm").onclose=()=>{review=null;$("typed").value=""};
$("remove").onclick=async()=>{
  if(!review||locked||$("typed").value!=="DELETE"||!connected)return;
  locked=true;$("remove").disabled=true;
  try{
    await post({action:"Confirm",token:review.token,confirmation:$("typed").value});
    selected.clear();notice("Cleanup queued. STQueue will recheck each file.");
  }catch(e){notice(e.message,true)}
  finally{$("confirm").close();locked=false;render();await sync()}
};
sync();setInterval(()=>{if(!document.hidden)sync()},2500);
document.addEventListener("visibilitychange",()=>{if(!document.hidden)sync()});


// Archive reviews never send the PR confirmation action or accept an output path.
const archiveRoot=i=>"%LOCALAPPDATA%\\STQueue\\archives\\"+i.rid+"\\main";
let archiveToken="";
const chosenRuns=new Set();
function archiveAvailable(){
  return connected&&!locked&&!state.busy&&!selected.size&&state.inventories?.some(p=>p.repo===$("repo").value&&p.managed&&p.complete)&&state.updated&&state.notes.length===0;
}
function renderArchive(scope,repo){
  const stats=(state.storage||[]).filter(s=>!repo||s.repo===repo);
  const total=k=>stats.reduce((n,s)=>n+s[k],0);
  const active=connected&&!locked&&!state.busy&&!selected.size;
  const available=archiveAvailable();
  const a=state.review?.repo===repo && state.review.until>now()?state.review:null;
  const days=Number($("age").value);
  const copies=new Set(scope.filter(i=>i.source==="archive").map(i=>i.run));
  const possible=scope.some(i=>i.archive_candidate&&i.created<=now()-days*86400&&!copies.has(i.run));
  $("archiveInfo").textContent=!repo?"Select a repository to review its main builds.":!scope.length?"No builds listed":
    archiveRoot(scope[0])+" · "+days+"+ day review · No automatic deletion";
  $("planArchive").disabled=!available||!possible;
  $("planArchive").textContent=possible?"Review main builds":"No new pairs";
  $("verifyArchive").disabled=!active||!available||!copies.size;
  $("forecast").textContent=state.updated&&!state.notes.length?
    "7d expiry · "+count(total("expiring_week"))+" files · "+bytes(total("expiring_bytes"))+" → "+bytes(total("after_week_bytes"))+" left on GitHub":
    "Waiting for a complete inventory";
  $("duplicates").textContent=count(total("duplicate_payloads"))+" repeat payloads · "+
    count(total("duplicate_github"))+" GitHub duplicates";
  if(a?.token!==archiveToken){
    archiveToken=a?.token||"";
    chosenRuns.clear();
    $("pairRows").replaceChildren();
  }
  $("archivePlan").hidden=!a;
  if(!a)return;
  $("planScope").textContent=a.repo+" · "+a.rows.length+" pairs · "+a.blocked+" protected · "+a.policy.max_gib+" GiB cap";
  function update(){
    const size=a.rows.filter(r=>chosenRuns.has(r.run)).reduce((n,r)=>n+r.bytes,0);
    $("copySize").textContent=chosenRuns.size+(chosenRuns.size===1?" pair · ":" pairs · ")+bytes(size);
    $("copyPairs").disabled=!archiveAvailable()||!chosenRuns.size||a.until<=now();
    $("pairAll").checked=chosenRuns.size===a.rows.length;
    $("pairAll").indeterminate=!!chosenRuns.size&&!$("pairAll").checked;
  }
  if(!$("pairRows").children.length){
    for(const r of a.rows){
      const pick=node("input","");pick.type="checkbox";pick.value=r.run;
      pick.setAttribute("aria-label","Archive both packages for run "+r.run);
      pick.onchange=()=>{if(pick.checked)chosenRuns.add(r.run);else chosenRuns.delete(r.run);update()};
      const row=node("div","");
      runInspector.bind(row,{...r,repo:a.repo,source:"archive",branch:"main"},()=>items.filter(x=>x.repo===a.repo && x.run===r.run));
      row.append(pick,link("Run "+r.run,"https://github.com/"+a.repo+"/actions/runs/"+r.run),
        node("span",r.sha.slice(0,10),"muted"),node("span",when(r.created)),node("span",bytes(r.bytes)));
      $("pairRows").append(row);
    }
    $("pairAll").onchange=()=>{
      chosenRuns.clear();
      for(const box of $("pairRows").querySelectorAll("input")){
        box.checked=$("pairAll").checked;if(box.checked)chosenRuns.add(Number(box.value));
      }
      update();
    };
  }
  update();
}
async function archiveAction(data){
  if(locked||state.busy||!connected)return;
  locked=true;render();
  try{
    await post(data);
    notice("Archive check queued. GitHub files stay in place.");
    await sync();
  }catch(e){notice(e.message,true)}
  finally{locked=false;render()}
}
$("planArchive").onclick=()=>archiveAction({action:"ArchivePlan",repo:$("repo").value,revision,days:Number($("age").value)});
$("verifyArchive").onclick=()=>archiveAction({action:"ArchiveVerify",repo:$("repo").value});
$("copyPairs").onclick=()=>archiveAction({action:"ArchiveCopy",token:archiveToken,runs:Array.from(chosenRuns)});
