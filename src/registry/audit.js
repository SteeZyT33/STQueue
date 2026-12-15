"use strict";
// A read-only projection of the current registry. Only the live pause card can
// make decisions. No request token, command or credential goes into the index.
window.createAgentAudit=({el,span,btn,title,site,when,delta,labels,refresh})=>{
 const states={
   waiting:["Waiting","amber","Awaiting a decision. The hook can time out or disconnect."],
   approved:["Approved once","blue","Approved on a paired phone. STQueue has not released the approval to the hook yet."],
   consumed:["Released","mint","STQueue released a one-time approval. File execution is unverified."],
   denied:["Denied","red","A paired phone denied this request. STQueue withheld approval."],
   expired:["Expired","amber","The request timed out or lost contact with the hook. No approval was released."],
   superseded:["Replaced","amber","The agent report or file scope changed before release. No approval was released."]
 };
 const reasons={read:"Read outside scope",write:"Write outside scope",both:"Read and write outside scope"};
 const source=a=>a.source==="observed"?"Observed":"Self-reported";
 const clock=new Intl.DateTimeFormat([], {month:"short",day:"numeric",year:"numeric",hour:"2-digit",minute:"2-digit",second:"2-digit",hour12:false,timeZoneName:"short"});
 const date=new Intl.DateTimeFormat([],{weekday:"short",month:"short",day:"numeric",year:"numeric"});
 const long=t=>clock.format(t*1000);
 const op=p=>({read:"Read file",edit:"Edit file",write:"Write file"})[p.action]||"File request";
 const requests=a=>a.requests||(a.pause?[a.pause]:[]);
 const count=a=>requests(a).length+(a.events||[]).length+(a.drift?.events||[]).length;
 function records(agents){
   const out=[];
   for(const a of agents){
     for(const p of requests(a)){
       const [status,tone,info]=states[p.state]||["Unknown","amber","Status unavailable."];
       out.push({a,p,kind:"requests",at:p.released||p.decided||p.created,who:"STQueue",status,tone,info,
        name:op(p),detail:p.target,reason:reasons[p.reason]||"Rule not recorded"});
     }
     for(const d of a.drift?.events||[]){
       const review=d.kind==="reference";
       const tone=["expanded","exposure"].includes(d.kind)?"red":d.kind==="reduced"?"mint":review?"blue":"amber";
       out.push({a,d,kind:"changes",at:d.at,who:review?"STQueue":source(a),status:"Policy",tone,name:labels[d.kind]||"Policy update",
         detail:review?"Earlier changes reviewed":d.changes.map(c=>c.field+" · "+c.from+" → "+c.to).join("  /  "),
         info:review?"The PC saved a comparison reference. Access stayed the same.":"Detected at the recorded time. A permission describes possible access."});
     }
     for(const r of a.events||[]){
       const linked=a.source==="observed",fail=linked&&r.outcome==="failed";
       const items=linked?r.resources||[]:(r.touches||[]).map(title);
       out.push({a,r,kind:"activity",at:r.at,who:source(a),name:title(r.action),detail:items.join(" · "),pr:linked?a.pr:r.pr,
         status:!linked?"Report":fail?"Failed":r.outcome==="finished"?"Completed":"Recorded",tone:fail?"red":linked?"plain":"blue",
         info:linked?"Linked tool result. Only selected paths are recorded.":"The agent supplied this update. Operating system access is unverified."});
     }
   }
   return out.filter(e=>Number.isFinite(e.at)&&e.at>0).sort((a,b)=>b.at-a.at);
 }
 let active=false,owner="",kind="all",query="",limit=30,expanded="";
 function reset(){active=false;owner="";kind="all";query="";limit=30;expanded=""}
 function update(){limit=30;expanded="";refresh()}
 function open(id=""){reset();active=true;owner=id;refresh();window.scrollTo(0,0)}
 const idOf=e=>JSON.stringify([e.a.key,e.kind,e.p?.created||e.at,e.name,e.detail]);
 const field=(key,...v)=>el("div","au-field",span(key),el("div","",...v));
 function steps(e){
   const p=e.p,track=el("ol","au-track");
   function add(text,t,extra=""){
     const label=date.format(t*1000)===date.format(e.at*1000)?when(t):long(t);
     const time=el("time","",label);time.dateTime=new Date(t*1000).toISOString();
     time.title=long(t);time.setAttribute("aria-label",long(t));
     track.append(el("li","",span(text),time,extra?span(extra,"au-wait"):null));
   }
   add("Requested",p.created);
   if(p.decided)add(p.state==="denied"?"Denied":"Approved once",p.decided,(p.decided-p.created)+"s wait");
   if(p.released)add("Released",p.released);
   if(p.state==="waiting"&&e.a.pause?.expires)add("Deadline",e.a.pause.expires);
   return track;
 }
 function evidence(e,jump){
   const {a,p,d,r}=e;
   const body=el("div","au-proof");
   if(p){
     body.append(field("Scope check",e.reason),steps(e));
   }else{
     body.append(field("Recorded",long(e.at)));
     if(d)for(const c of d.changes)body.append(delta(c));
     if(r&&a.source==="reported")body.append(field("Reported scope","Read "+(r.read||"unknown")+" · Write "+(r.write||"unknown")+" · Network "+(r.network||"unknown")));
   }
   body.append(field("Machine",site(a)+" · "+a.node),field("Repository",a.repo,e.pr?" · #"+e.pr:""),
      el("p","au-note",e.info),btn("ag-link",()=>jump(a.key),"View agent →"));
   return body;
 }
 function render(target,data,phone,close,jump){
   const root=el("div","ag-root au-root"+(phone?" ag-mobile":""));
   const current=data.agents.find(a=>a.key===owner);
   const agents=owner?(current?[current]:[]):data.agents;
   const all=records(agents);
   const words=query.toLowerCase().trim().split(/\s+/).filter(Boolean);
   const matches=words.length?all.filter(e=>{
     const text=[e.a.id,e.a.node,e.a.provider,e.a.repo,site(e.a),e.status,e.name,e.detail,e.reason,e.who,e.kind,
       e.pr?"#"+e.pr:"",e.p?.decided&&e.p.state!=="denied"?"approved once":""].join(" ").toLowerCase();
     return words.every(w=>text.includes(w));
   }):all;
   const items=kind==="all"?matches:matches.filter(e=>e.kind===kind);
   const header=el("div","ag-top",el("h1","","Audit trail"),btn("ag-link",close,"← Agents"));
   const scope=el("div","au-scope",el("strong","",owner?current?.id||"Agent unavailable":"All agents"),
      owner?btn("ag-link",()=>{owner="";if(!phone)history.replaceState(null,"","#audit");update()},"Show all agents"):span(agents.length+" tracked","ag-muted"));
   root.append(header,scope);
   if(data.warning)root.append(el("p","ag-warn",data.warning));
   if(data.truncated)root.append(el("p","ag-warn","Limited to 80 priority agents. See the PC for more."));
   const controls=el("div","au-controls"),filters=el("div","au-kinds");
   const search=el("input","au-search");search.type="search";search.placeholder="Find agent, file or outcome";
   search.setAttribute("aria-label","Search audit trail");search.autocomplete="off";search.spellcheck=false;search.value=query;
   search.oninput=()=>{query=search.value;update()};
   for(const [id,label] of [["all","All"],["requests","Requests"],["changes","Changes"],["activity","Activity"]]){
     const n=id==="all"?matches.length:matches.filter(e=>e.kind===id).length;
     const b=btn("au-filter",()=>{kind=id;update()},label,span(n));b.dataset.kind=id;
     b.setAttribute("aria-pressed",String(id===kind));filters.append(b);
   }
   controls.append(filters,search);root.append(controls);
   const note=el("details","au-coverage",el("summary","","Recent records · "+clock.resolvedOptions().timeZone),
     el("p","ag-fine",phone?"Per agent, up to 6 file requests from the last 24 hours, 6 changes and 8 activity reports. More records may be available on the PC.":"Per agent, up to 20 file requests from the last 24 hours, 32 permission changes and 24 activities."),
     el("p","ag-fine","Request rows show the latest known stage. Expand for decision times. Only exceptions that reached STQueue appear here. Released means the hook poll was granted. Execution is unverified."));
   root.append(note);
   const list=el("div","au-list");
   if(!items.length)list.append(el("section","ag-empty",el("h2","",all.length?"No matches":"No recent records"),
       el("p","ag-fine",all.length?"Try a different filter or search.":"Only recorded events appear here. Other actions may be outside STQueue’s view."),
       all.length?btn("ag-link",()=>{kind="all";query="";update()},"Clear filters"):null));
   let day="";
   const seen=new Map();
   for(const e of items.slice(0,limit)){
     const label=date.format(e.at*1000);
     if(day!==label){day=label;list.append(el("div","au-day",day))}
     const rowKey=idOf(e),index=seen.get(rowKey)||0,key=rowKey+index,shown=expanded===key;
     seen.set(rowKey,index+1);
     const row=el("article","au-event au-"+e.tone);
     const toggle=btn("au-row",()=>{expanded=shown?"":key;refresh()},
       span(when(e.at),"au-time"),
       el("div","au-heading",el("b","",e.name),e.detail&&(!shown||!e.d)?span(e.detail,"au-detail"):null),
       el("div","au-identity",el("b","",e.a.id),span(e.who,"au-source")),
       span(e.status,"au-status"),span(shown?"−":"+","au-expand"));
     toggle.dataset.key=key;toggle.setAttribute("aria-expanded",String(shown));
     row.append(toggle);
     if(shown)row.append(evidence(e,jump));
     list.append(row);
   }
   if(items.length>limit)list.append(btn("ag-link au-more",()=>{limit+=30;refresh()},"Load more · "+(items.length-limit)+" remaining"));
   root.append(list);
   const before=document.activeElement;
   note.open=!!target.querySelector(".au-coverage[open]");
   // Keep the live search field mounted. Replacing a focused input between
   // keystrokes can dismiss the phone keyboard and interrupt IME composition.
   if(before?.matches(".au-search")&&target.contains(before)&&before.value===query){
     target.querySelector(".au-list").replaceWith(list);
     target.querySelector(".au-kinds").replaceWith(filters);
     target.querySelector(".au-scope").replaceWith(scope);
     for(const w of target.querySelectorAll(".au-root>.ag-warn"))w.remove();
     target.querySelector(".au-controls").before(...root.querySelectorAll(".ag-warn"));
     return;
   }
   target.replaceChildren(root);
   let focus;
   if(before?.dataset?.kind)focus=[...filters.children].find(b=>b.dataset.kind===before.dataset.kind);
   if(before?.dataset?.key)focus=[...list.querySelectorAll(".au-row")].find(b=>b.dataset.key===before.dataset.key);
   if(focus)focus.focus({preventScroll:true});
 }
 return {open,render,reset,count,get visible(){return active}};
};
