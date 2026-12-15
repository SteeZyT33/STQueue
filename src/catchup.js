"use strict";
// Summarize local observations. Only the explicit bookmark action writes to
// browser storage. No agent IDs, request paths, titles or keys are persisted.
window.Catchup=(()=>{
 const DAY=86400;
 const kinds={passed:"Passed",recovered:"Recovered",failed:"Failed",other:"Other"};
 const actions={waiting:"Awaiting review",expired:"Expired",approved:"Approved once",denied:"Denied",superseded:"Replaced",consumed:"Approval released"};
 const changes={expanded:"Access expanded",exposure:"Sensitive indicator",reduced:"Narrower access",review:"Rules changed",unknown:"Evidence missing",evidence:"Evidence updated"};
 const qty=(n,label)=>n+" "+label+(n===1?"":"s");
 const clock=t=>new Date(t*1000).toLocaleTimeString([],{hour:"2-digit",minute:"2-digit",hour12:false});
 const stamp=t=>new Date(t*1000).toLocaleString([],{month:"short",day:"numeric",hour:"2-digit",minute:"2-digit",hour12:false});
 const ago=n=>n<60?"just now":n<3600?Math.floor(n/60)+"m ago":Math.floor(n/3600)+"h "+Math.floor(n%3600/60)+"m ago";
 const el=(tag,cls,...kids)=>{
   const n=document.createElement(tag);n.className=cls;
   for(const k of kids)if(k!==null&&k!==undefined&&k!==false)n.append(k);
   return n;
 };
 const span=(cls,...s)=>el("span",cls,...s);
 const button=(key,cls,fn,...kids)=>{
   const b=el("button",cls,...kids);b.type="button";b.dataset.cu=key;b.onclick=fn;return b;
 };
 let cache=null,pending=false,failedAt=0,generation=0,draw=()=>{},key="",page="",range=0,limit=8;
 let expanded=location.hash==="#catchup",offline=false,undo=null,warning="",last="",scrollKey="",scrollTop=0,notesOpen=false,latest=0;
 function reset(){
   generation++;pending=false;failedAt=0;cache=null;draw=()=>{};key="";page="";last="";
   undo=null;warning="";range=0;limit=8;expanded=false;scrollKey="";scrollTop=0;notesOpen=false;
 }
 function disconnected(){offline=true;draw()}
 const now=()=>Math.floor(Date.now()/1000);
 function refreshHistory(s,load){
   const rev=s.catchup_rev;
   if(!rev||pending||rev===cache?.revision||Date.now()-failedAt<9000)return;
   const session=generation;
   pending=true;
   load().then(v=>{
     if(session!==generation)return;
     if(v?.schema!==1||!Array.isArray(v.runs)||!v.revision||!Number.isSafeInteger(v.seq))throw Error();
     cache=v;failedAt=0;
   }).catch(()=>{if(session===generation)failedAt=Date.now()})
     .finally(()=>{if(session===generation){pending=false;draw()}});
 }
 function bookmarkKey(s,repo){
   // Each host and monitored set has its own SQLite arrival sequence.
   const text=JSON.stringify([s.host?.name,[...s.repos].sort(),repo||"*"]);
   let hash=2166136261;
   for(const c of text)hash=Math.imul(hash^c.charCodeAt(0),16777619);
   return "stq.catchup.1."+(hash>>>0).toString(36);
 }
 function read(){
   try{
     const m=JSON.parse(localStorage.getItem(key));
     if(m&&[m.at,m.agents,m.seq].every(v=>Number.isSafeInteger(v)&&v>=0))return m;
   }catch{}
   return null;
 }
 function store(value){
   try{
     if(value)localStorage.setItem(key,JSON.stringify(value));else localStorage.removeItem(key);
     warning="";return true;
   }catch{warning="Unable to save on this browser. Your last check has not moved.";return false}
 }
 function agentRows(agents,repo,start,end){
   const list=[];
   for(const a of agents){
     if(repo&&a.repo!==repo)continue;
     const source=a.source==="observed"?"Observed":"Self-reported";
     const add=(at,group,name,detail,tone,origin=source)=>{
       if(at>start&&at<=end)list.push({at,group,name,detail,tone,origin,a});
     };
     for(const d of a.drift?.events||[]){
       if(d.kind==="reference")continue;
       add(d.at,"changes",changes[d.kind]||"Permission change",(d.changes||[]).map(c=>c.field+" · "+c.from+" → "+c.to).join(" / "),
          ["expanded","exposure"].includes(d.kind)?"failed":d.kind==="reduced"?"passed":"warn");
     }
     for(const p of a.requests||(a.pause?[a.pause]:[])){
       add(p.released||p.decided||p.created,"requests",actions[p.state]||"File review",p.action+" · "+p.target,
         p.state==="denied"?"failed":p.state==="consumed"?"recovered":"warn","STQueue");
     }
     for(const e of a.events||[])if(a.source==="reported"&&e.action==="done")
       add(e.at,"done","Reported complete",e.pr?"PR #"+e.pr:a.repo,"passed");
     if(a.source==="observed"&&a.state==="turn complete")add(a.seen,"turns","Turn completed",a.pr?"PR #"+a.pr:a.repo,"other");
   }
   return list.sort((a,b)=>b.at-a.at);
 }
 function digest(s,repo,history,mark,hours){
   const end=s.current.time,registry=s.registry||{},first=Math.max(0,end-DAY);
   const since=!!mark&&!hours&&mark.at<=end;
   const start=since?Math.max(first,mark.at):end-(hours||12)*3600;
   const agentStart=since?Math.max(first,mark.agents):start;
   const agentEnd=Math.min(end,registry.time||end);
   const rows=agentRows(registry.agents||[],repo,agentStart,agentEnd);
   const late=since&&history&&mark.seq<=history.seq;
   const runs=(history?.runs||[]).filter(r=>(!repo||r.repo===repo)&&r.end<=end&&r.end>first&&
     (r.end>start||(late&&r.seq>mark.seq)));
   const groups={failed:[],recovered:[],passed:[],other:[]};
   for(const r of runs)(groups[r.outcome]||groups.other).push(r);
   const alerts=Attention.openItems(s.attention,repo);
   const counts=group=>rows.filter(e=>e.group===group).length;
   const denied=rows.filter(e=>e.group==="requests"&&e.name==="Denied").length;
   const partial=!!(history?.capped&&history.oldest>start)||(since&&mark.at<first);
   return {start,end,since,rows,runs,groups,alerts,counts,denied,partial,agentEnd,
     late:runs.filter(r=>r.end<=start).length,scope:since?"Since last check":"Last "+(hours||12)+" hours"};
 }
 function openChange(id){
   expanded=true;page=id;limit=8;draw();
 }
 function link(r,attempt,title){
   if(!/^[\w.-]+\/[\w.-]+$/.test(r.repo)||r.repo.split("/").some(x=>x==="."||x==="..")||
     !Number.isSafeInteger(r.id)||r.id<1||!Number.isSafeInteger(attempt)||attempt<1)return span("",title);
   const a=el("a","cu-ref",title+" ↗");a.href="https://github.com/"+r.repo+"/actions/runs/"+r.id+"/attempts/"+attempt;
   a.target="_blank";a.rel="noreferrer noopener";return a;
 }
 function run(r,repo,start,failures,opt){
   const ref=r.pr?"#"+r.pr:r.branch;
   const heading=[!repo?r.repo:"",ref,"Attempt "+r.attempt,r.end<=start?"Late arrival":""].filter(Boolean).join(" · ");
   const cell=el("div","cu-info",el("b","",r.workflow),span("cu-detail",heading));
   if(window.Lens)cell.append(Lens.button(r));
   if(r.outcome==="failed"){
     const match=failures.find(f=>f.repo===r.repo&&f.run_id===r.id&&f.attempt===r.attempt);
     if(match?.diagnosis)cell.append(button("finding"+r.seq,"cu-finding",()=>opt.finding(match),
       match.job+" · "+match.diagnosis.title+" →"));
   }
   if(r.outcome==="recovered"&&r.previous)cell.append(link(r,r.previous,"Earlier failure · attempt "+r.previous));
   const result=r.outcome==="other"?r.result.replaceAll("_"," "):kinds[r.outcome];
   const time=el("time","cu-when",clock(r.end));time.title=stamp(r.end);
   return el("div","cu-row",time,cell,span("cu-tone "+r.outcome,link(r,r.attempt,result)));
 }
 function plot(data){
   // Equal time bins. Height shows volume. Red caps count failed runs.
   const bins=Array.from({length:24},()=>[0,0]);
   const start=Math.min(data.start,data.runs.at(-1)?.end??data.start);
   const spanTime=Math.max(1,data.end-start);
   for(const r of data.runs){
     const bin=bins[Math.max(0,Math.min(23,Math.floor((r.end-start)*24/spanTime)))];
     bin[0]++;if(r.outcome==="failed")bin[1]++;
   }
   const svg=(tag,attrs)=>{const x=document.createElementNS("http://www.w3.org/2000/svg",tag);
     for(const [k,v] of Object.entries(attrs))x.setAttribute(k,v);return x};
   const graph=svg("svg",{viewBox:"0 0 144 32",class:"cu-spark",role:"img","aria-label":"Recorded runs by time, with failed runs in red"});
   const max=Math.max(1,...bins.map(x=>x[0]));
   bins.forEach(([n,f],i)=>{
     const group=svg("g",{}),h=n?Math.max(3,n/max*30):2;
     const tip=svg("title",{});tip.textContent=stamp(start+i*spanTime/24)+" · "+n+" runs · "+f+" failed";
     group.append(tip,svg("rect",{x:i*6,y:32-h,width:4,height:h,rx:1,fill:n?"#53cfa1":"#365250"}));
     if(f)group.append(svg("rect",{x:i*6,y:32-h,width:4,height:Math.max(3,h*f/n),rx:1,fill:"#ff9088"}));
     graph.append(group);
   });
   return graph;
 }
 function mount(target,s,repo,opt){
   const scope=bookmarkKey(s,repo);
   if(scope!==key){key=scope;range=0;page="";limit=8;undo=null;warning="";last="";notesOpen=false}
   latest=s.current.time;
   offline=false;
   if(!s.catchup_rev)cache=null;
   refreshHistory(s,opt.load);
   const redraw=()=>{
     if(!target.isConnected||scope!==key)return;
     const mark=read(),data=digest(s,repo,cache,mark,range);
     const {start,end,agentEnd,since,alerts,runs,groups,rows,counts,denied,partial}=data;
     const ready=!!cache&&cache.revision===s.catchup_rev;
     const stale=()=>offline||!opt.online()||!!s.current.stale||s.error||!s.github_at||now()-latest>30||!s.registry?.time||
        end-s.registry.time>20||!!s.registry.warning||!!s.diagnostics?.warning;
     const paused=stale(),canMark=ready&&!paused&&!range;
     const mode=page||(alerts.length?"needs":groups.failed.length?"failed":rows.length?"agents":"runs");
     const visible=mode==="agents"?rows:mode==="needs"?alerts:mode==="runs"?runs:groups[mode]||[];
     const items=visible.slice(0,limit);
     const n=counts("done"),turns=counts("turns"),drift=counts("changes"),requests=counts("requests");
     const scopeTime=since?ago(end-start):"First look";
     const label=paused?"Stale snapshot":!ready?(pending?"Syncing…":"History unavailable"):partial?"Limited history":since?scopeTime:"";
     const signature=JSON.stringify([key,cache?.revision,s.catchup_rev,mark,page,expanded,limit,range,label,canMark,warning,undo,
       alerts.map(i=>i.id),rows.map(r=>[r.at,r.name,r.a.key]),runs.length,runs.at(0)?.id,Math.floor(end/60),s.diagnostics?.updated]);
     if(signature===last&&target.firstChild)return;
     last=signature;
     const box=el("section","cu-box"+(opt.phone?" cu-phone":""));
     box.setAttribute("aria-label","Catch up");
     const heading=el("div","cu-heading",el("strong","",data.scope),span("cu-period"+(!ready||partial||paused?" cu-amber":""),label||"Catch up"));
     const summary=el("div","cu-totals");
     for(const id of ["passed","recovered","failed"]){
       const v=groups[id].length;
       summary.append(el("div","cu-stat "+(v?id:""),el("b","",cache?v:"—"),span("",kinds[id])));
     }
     const open=button("expand","cu-open",()=>{expanded=!expanded;draw()},heading,summary);
     open.setAttribute("aria-expanded",String(expanded));
     if(cache)open.append(plot(data));
     const signal=denied?denied+" denied":drift?qty(drift,"permission change"):n?n+" reported done":turns?qty(turns,"completed turn"):requests?qty(requests,"file review"):groups.other.length?qty(groups.other.length,"other run"):"";
     if(signal)open.append(span("cu-signal"+(denied?" cu-red":drift?" cu-amber":""),signal));
     open.append(span("cu-arrow",expanded?"−":"+"));
     box.append(open);
     if(expanded){
       const controls=el("div","cu-controls");
       const ranges=el("div","cu-ranges");
       for(const [id,label] of [[0,mark?"Since check":"Default"],[1,"1h"],[12,"12h"],[24,"24h"]]){
         if(!mark&&id===12)continue;
         const b=button("range"+id,"",()=>{range=id;page="";limit=8;draw()},id===0&&!mark?"12h":label);
         b.setAttribute("aria-pressed",String(range===id));ranges.append(b);
       }
       controls.append(ranges,span("cu-interval",stamp(start)+" – "+stamp(end)));
       box.append(controls);
       const tabs=el("div","cu-tabs");
       for(const [id,label,value] of [["needs","Needs You",alerts.length],["failed","Failed",groups.failed.length],["runs","Runs",runs.length],["agents","Agents",rows.length]]){
         const b=button("tab"+id,"",()=>openChange(id),label,span("",!cache&&["runs","failed"].includes(id)?"—":value));
         b.setAttribute("aria-pressed",String(mode===id));tabs.append(b);
       }
       box.append(tabs);
       const list=el("div","cu-list");
       if(mode==="runs"){
         const filters=el("div","cu-outcomes");
         for(const [id,text] of Object.entries(kinds)){
           const b=button("type"+id,id,()=>{page=page===id?"runs":id;limit=8;draw()},groups[id].length+" "+text.toLowerCase());
           filters.append(b);
         }
         list.append(filters);
       }else if(mode==="needs")list.append(el("p","cu-hint","Open now, including earlier items. Checking in keeps them open."));
       else if(mode==="agents"){
         const highlights=[n&&n+" reported complete",turns&&qty(turns,"turn")+" finished",drift&&qty(drift,"permission change"),requests&&qty(requests,"file review")].filter(Boolean);
         if(highlights.length)list.append(el("p","cu-hint",highlights.join(" · ")));
       }else if(mode==="failed")list.append(el("p","cu-hint","Latest completed attempts. A new retry may still be running."));
       else list.append(button("back","cu-back",()=>openChange("runs"),"← All runs · "+kinds[mode]));
       for(const [i,v] of items.entries()){
         if(mode==="needs")list.append(button("item"+i,"cu-row",()=>opt.attention(v.id),
           span("cu-tag "+v.kind,v.kind),span("cu-info",el("b","",v.title),span("cu-detail",[v.repo,v.pr?"#"+v.pr:"",v.source].filter(Boolean).join(" · "))),span("cu-arrow","›")));
         else if(mode==="agents")list.append(button("item"+i,"cu-row",()=>opt.agent(v.a.key),span("cu-when",clock(v.at)),
           span("cu-info",el("b","cu-tone "+v.tone,v.name),span("cu-detail",v.detail),span("cu-detail",v.a.id+" · "+v.origin)),span("cu-arrow","›")));
         else list.append(run(v,repo,start,s.diagnostics?.failures||[],opt));
       }
       if(!visible.length)list.append(el("p","cu-empty",mode==="needs"?"No open items in this snapshot.":mode==="agents"?"No recent agent milestones recorded.":!ready?"Waiting for local history.":"No matching run results recorded."));
       if(visible.length>limit)list.append(button("more","cu-more",()=>{limit+=15;draw()},"Show more · "+(visible.length-limit)+" remaining"));
       box.append(list);
       const id=[scope,mode,range,mark?.at].join("/");
       if(scrollKey!==id){scrollTop=0;scrollKey=id}
       list.onscroll=()=>{if(list.isConnected&&scrollKey===id)scrollTop=list.scrollTop};
       const notes=[];
       if(data.late)notes.push(qty(data.late,"late arrival")+" ended before the last check.");
       if(partial)notes.push("Only the most recent available history within 24 hours is shown.");
       if(paused||!ready)notes.push("Check-in is paused until the collector syncs.");
       if(s.registry?.truncated)notes.push("Limited to 80 priority agents.");
       if(mark?.at>end)notes.push("Last check is ahead of the collector clock.");
       if(warning)notes.push(warning);
       if(notes.length)box.append(el("div","cu-warn",notes.join(" ")));
       const actions=el("div","cu-actions");
       const foot=el("div","cu-foot",el("span","",range?"Viewing a fixed window":since?"Checked "+stamp(mark.at):"No previous check"),
         el("small","","This browser · "+(repo?"Selected repository":"All repositories")));
       if(undo&&JSON.stringify(mark)===JSON.stringify(undo.next))actions.append(button("undo","cu-undo",()=>{
          if(JSON.stringify(read())===JSON.stringify(undo.next)&&store(undo.before)){undo=null;range=0;page=""}
          draw()
       },"Undo"));
       if(!range){
         const save=button("save","cu-save",()=>{
           if(!canMark||stale()||scope!==key||!cache||cache.revision!==s.catchup_rev||JSON.stringify(mark)!==JSON.stringify(read())){last="";draw();return}
           const next={at:latest,agents:agentEnd,seq:cache.seq};
           if(store(next)){undo={before:mark,next};page="";limit=8}
           draw();
         },"Mark caught up");
         save.disabled=!canMark;actions.append(save);
       }else actions.append(button("return","cu-undo",()=>{range=0;page="";draw()},"Return to check-in"));
       box.append(el("div","cu-bottom",foot,actions));
       const details=el("details","cu-note",el("summary","","What’s counted?"),
         el("p","","Each workflow run counts once, by its latest recorded result. Recovered means an earlier attempt failed and a later one passed. Other includes cancellations and skips. Red in the chart marks failures."),
         el("p","","Run history spans up to 24 hours. Agent counts use each agent’s latest 6 changes, 6 file requests and 8 activity reports. A completed turn can be part of an unfinished task. Missed polls and reports may leave gaps."),
         el("p","","Mark caught up saves your place for this selection. It does not approve requests, close issues or acknowledge permission changes."));
       details.open=notesOpen;details.ontoggle=()=>{if(details.isConnected)notesOpen=details.open};box.append(details);
     }
     const focused=document.activeElement?.dataset?.cu;
     target.replaceChildren(box);
     const list=box.querySelector(".cu-list");if(list)list.scrollTop=scrollTop;
     if(focused)for(const b of box.querySelectorAll("[data-cu]"))if(b.dataset.cu===focused)b.focus({preventScroll:true});
   };
   draw=redraw;redraw();
 }
 window.addEventListener("storage",e=>{if(e.key===key){undo=null;draw()}});
 return {mount,disconnected,reset};
})();
