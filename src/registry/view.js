"use strict";
window.Agents=(()=>{
 const el=(tag,cls,...children)=>{
   const n=document.createElement(tag);if(cls)n.className=cls;
   for(const c of children)if(c!==undefined&&c!==null&&c!==false)n.append(c);return n;
 };
 const span=(value,cls="")=>el("span",cls,value);
 const btn=(cls,fn,...kids)=>{const b=el("button",cls,...kids);b.type="button";b.onclick=fn;return b};
 const title=s=>s?s[0].toUpperCase()+s.slice(1):"Unknown";
 const when=t=>t?new Date(t*1000).toLocaleTimeString([],{hour:"2-digit",minute:"2-digit",second:"2-digit",hour12:false}):"—";
 const ago=t=>{const s=Math.floor(Math.max(0,Date.now()/1000-t));return !t?"No check-in":s<60?s+"s ago":s<3600?Math.floor(s/60)+"m ago":s<86400?Math.floor(s/3600)+"h ago":Math.floor(s/86400)+"d ago"};
 const review=a=>["review","high"].includes(a.access?.risk);
 const site=a=>({local:"Local",remote:"Remote",cloud:"Cloud"})[a.location]||"Unknown";
 const place=a=>el("span","ag-loc "+a.location,site(a));
 const desc=a=>a.source==="observed"?"Linked session":a.ci_access&&a.health==="pending"?"CI access · no activity report":a.health==="fresh"?title(a.state):title(a.health);
 const badge=a=>a.pause?.state==="waiting"?span("Paused","ag-risk"):hasDrift(a)?span("Drift","ag-risk "+(danger(a.drift.alert)?"high":"")):review(a)?span("Review","ag-risk "+a.access.risk):a.access?.risk==="unknown"?span("Unverified","ag-muted"):null;
 const hasDrift=a=>!!a.drift?.pending;
 const danger=kind=>["expanded","exposure"].includes(kind);
 const driftLabels={expanded:"Access expanded",reduced:"Access narrowed",exposure:"New sensitive indicator",
   unknown:"Evidence missing",review:"Rules changed",evidence:"Evidence updated",reference:"Reference set"};
 const stamp=t=>new Date(t*1000).toLocaleDateString([],{month:"short",day:"numeric"})+" · "+when(t);
 let timelineKey="",compareKey="";
 let confirmation=null;
 function cancelReview(){if(confirmation){confirmation.close();confirmation.remove();confirmation=null}}
 function confirmReference(a){
   cancelReview();
   const d=el("dialog","dr-confirm ag-root");confirmation=d;
   d.setAttribute("aria-label","Set comparison reference");
   const context=el("p","ag-caption",[a.id,a.repo,site(a)].join(" · "));
   const save=btn("ag-preflight",async()=>{
     save.disabled=true;save.textContent="Saving…";
     try{
       const res=await fetch("/api/agent-reference",{method:"POST",headers:{"Content-Type":"application/json","X-STQueue":"agent-reference"},
         body:JSON.stringify({key:a.key,version:a.drift.version}),signal:AbortSignal.timeout(6000)});
       const result=await res.json();
       if(confirmation!==d)return;
       if(!res.ok||!result.ok)throw Error(result.error||"Refresh and retry.");
       message.textContent="Reference saved. The timeline will refresh shortly.";
       cancel.textContent="Done";save.remove();
     }catch(e){
       message.className="ag-warn";message.textContent=e.message||"Check the latest snapshot before retrying.";save.remove();
     }
   },"Set reference");
   const cancel=btn("ag-link",cancelReview,"Cancel");
   const message=el("p","ag-fine","This marks earlier changes reviewed and keeps the timeline. It grants no access. Existing risk warnings remain.");
   message.setAttribute("role","status");
   const list=el("div","dr-reference");
   for(const [field,value] of Object.entries(a.drift.current))list.append(el("div","",span(field),span(value)));
   d.append(el("h2","","Use this policy as the reference?"),context,list,message,el("div","ag-line",cancel,save));
   d.onclose=()=>{if(confirmation===d)confirmation=null;d.remove()};
   document.body.append(d);d.showModal();cancel.focus();
 }
 function delta(c){
   return el("div","dr-change "+c.kind,span(c.field),el("div","",span(c.from,"dr-old"),span(" → ","dr-arrow"),el("b","",c.to)));
 }
 function drift(a,phone){
   const d=a.drift,events=d?.events||[],changed=d?.changes||[],wide=timelineKey===a.key;
   const section=el("section","dr-panel");
   const head=el("div","ag-top",el("h3","","Permission timeline"),span(a.source==="observed"?"Observed":"Self-reported","ag-muted"));
   section.append(head);
   if(!d?.reference_at){
     section.append(el("p",d?.error?"ag-warn":"ag-fine",d?.error?"Permission history unavailable. Check local storage.":"Waiting for a policy with known permissions."));return section;
   }
   if(hasDrift(a)){
     const note=el("div","dr-flag "+(danger(d.alert)?"dr-critical":""),el("div","ag-top",el("b","",driftLabels[d.alert]||"Review change"),
       span(stamp(d.alert_at),"ag-clock")),el("p","",d.summary));
     note.append(el("p","ag-fine",d.pending+" unreviewed update"+(d.pending===1?"":"s")+" · "+(changed.length?changed.length+" difference"+(changed.length===1?"":"s")+" from reference":"Back at reference")));
     section.append(note);
   }
   const line=el("div","dr-baseline",el("div","",span(d.reviewed?"Reviewed reference":"First seen"),span(stamp(d.reference_at),"ag-clock")));
   const compare=btn("ag-link",()=>{compareKey=compareKey===a.key?"":a.key;last="";rerender()},compareKey===a.key?"Hide comparison":"Compare");
   compare.setAttribute("aria-expanded",String(compareKey===a.key));line.append(compare);section.append(line);
   if(compareKey===a.key){
     const table=el("div","dr-table",el("div","dr-change dr-title",span("Permission"),span("Reference → Latest")));
     for(const [field,to] of Object.entries(d.current)){
        const c=changed.find(c=>c.field===field);
        table.append(c?delta(c):el("div","dr-change",span(field),span(to,"ag-muted")));
     }
     for(const c of changed)if(!(c.field in d.current))table.append(delta(c));
     section.append(table);
   }
   if(!events.length)section.append(el("p","ag-fine","No changes recorded since tracking began. The initial policy is unreviewed."));
   else{
     const log=el("ol","dr-log");
     for(const e of events.slice(0,wide?events.length:3)){
       const row=el("li","dr-event "+e.kind,el("div","ag-top",el("strong","",driftLabels[e.kind]||"Changed"),span(stamp(e.at),"ag-clock")));
       if(e.kind==="reference")row.append(el("p","ag-fine","Previous changes marked reviewed."));
       for(const c of e.changes)row.append(delta(c));
       log.append(row);
     }
     section.append(log);
     if(events.length>3){
       const all=btn("ag-link",()=>{timelineKey=wide?"":a.key;last="";rerender()},wide?"Show recent":"Show all "+events.length+" entries");
       all.setAttribute("aria-expanded",String(wide));section.append(all);
     }
     if(d.count>events.length)section.append(el("p","ag-fine","Showing the latest "+events.length+" of "+d.count+" entries."+(phone?" More history is available on the PC.":"")));
   }
   if(phone&&hasDrift(a))section.append(el("p","ag-fine","Review and set a reference on the PC."));
   if(!phone&&d.version&&d.can_review&&(!d.reviewed||changed.length||hasDrift(a))&&["observed","fresh"].includes(a.health))
     section.append(btn("ag-link dr-set",()=>confirmReference(a),"Set reviewed reference →"));
   return section;
 }
 let selected="",filter="all",query="",limit=40,last="",pane="";
 const audit=createAgentAudit({el,span,btn,title,site,when,delta,labels:driftLabels,refresh:()=>{last="";rerender()}});
 function reset(){cancelReview();timelineKey="";compareKey="";window.Preflight?.close();selected="";filter="all";query="";limit=40;last="";pane="";audit.reset()}
 function select(id){reset();selected=id}
 function openAudit(id="",navigate=true){
   if(navigate&&document.body.classList.contains("registry-page")){
     history.pushState(null,"","#audit"+(id?"&agent="+encodeURIComponent(id):""));
   }
   audit.open(id);
 }
 function restore(){
   const state=new URLSearchParams(location.hash.slice(1)),id=state.get("agent")||"";
   select(id);
   if(state.has("audit"))openAudit(id,false);else rerender();
 }
 function entry(data,open){
   const c=data.counts||{};
   return btn("ag-entry",open,el("b","","Agents & access"),span((c.total??0)+" tracked"),span(c.drift?c.drift+" drift  ›":c.risk?c.risk+" to review  ›":"View  ›",c.risk?"ag-high":"ag-green"));
 }
 const levels={machine:"System-wide",drive:"Drive root",workspace:"Scoped folders",none:"None",restricted:"Restricted",allowed:"Allowed",yes:"Yes",no:"No",unknown:"Unknown"};
 function permission(label,value,wide=false){
   return el("div","ag-right",span(label),el("b",wide?"ag-high":(!value||value==="unknown")?"ag-muted":"",levels[value]||"Unknown"));
 }
 function access(a){
   const x=a.access||{};
   const wrap=el("section","ag-access",el("div","ag-top",el("h3","","Access"),span(x.source||"Unavailable","ag-muted")));
   if(review(a)){
     const flags=x.markers||[];
     const heading=flags.length?"Potential secret exposure":x.admin==="yes"?"Administrator privileges":x.drive_root?"Drive root writable":x.write==="machine"?"Machine-wide write access":"Machine-wide read access";
     const text=flags.length?[x.areas?.join(" + "),flags.join("  ·  ")].filter(Boolean).join(" → "):"Check whether this task requires access outside its project.";
     wrap.append(el("div","ag-alert "+x.risk,el("b","",heading),el("p","",text),
       el("p","ag-muted",flags.length?"Possible reach only. No evidence of a secret read from this scan.":"Restrict the agent to the folders it needs.")));
   }
   const rights=el("div","ag-rights",permission("Read",x.read,x.read==="machine"),permission("Write",x.drive_root?"drive":x.write,x.write==="machine"),
     permission("Network",x.network),permission("Administrator",x.admin,x.admin==="yes"));
   wrap.append(rights);
   if(x.read_only_rules)wrap.append(el("div","ag-line",span("Read-only rules"),span(x.read_only_rules+" paths")));
   if(x.approval)wrap.append(el("div","ag-line",span("Approvals"),span(x.approval.replaceAll("-"," "))));
   const scanned=x.scanned?(x.partial?"Partial filename scan":"Filename scan"):"No folder scan";
   wrap.append(el("p","ag-fine",scanned+(x.checked?" · "+ago(x.checked):"")+(x.at?" · "+(a.source==="observed"?"Policy ":"Report ")+ago(x.at):"")));
   const explanation=el("details","ag-note",el("summary","","What does this mean?"),
     el("p","",a.source==="observed"?"The last recorded Codex sandbox policy describes possible reach. Windows permissions, exceptions and individual approvals can change actual access.":"The agent supplied its own access summary. STQueue cannot verify its remote operating system permissions."),
     el("p","","Checks use a limited set of file names. They can miss secrets and flag empty or example files. Unknown means evidence is missing."));
   wrap.append(explanation);return wrap;
 }
 function reason(a){
   if(a.pause?.state==="waiting")return title(a.pause.action)+" · "+a.pause.target;
   if(hasDrift(a))return a.drift.summary||"Permissions changed";
   if(a.health==="fresh"&&a.state==="blocked")return a.request||"Waiting for input";
   if(review(a)){
     const x=a.access;
     return x.markers?.length?"Possible exposure · "+x.markers[0]:x.reasons?.[0]||"Review access";
   }
   return "";
 }
 function detail(a,phone,opt){
   const header=el("div","ag-heading",el("h2","",a.id),place(a));
   const body=el("section","ag-detail");
   const info=el("div","ag-bio",header,el("p","ag-caption",[a.provider,a.node,desc(a),ago(a.seen)].filter(Boolean).join("  ·  ")));
   if(a.objective)info.append(el("p","ag-objective",a.objective));
   const context=el("div","ag-context",span(a.repo));
   if(a.ci_access&&a.health!=="pending")context.append(span("CI access"));
   if(a.pr){
     const pr=el("a","","#"+a.pr+" ↗");
     pr.href="https://github.com/"+a.repo+"/pull/"+Number(a.pr);pr.target="_blank";pr.rel="noreferrer noopener";context.append(pr);
     if(window.Lens)context.append(Lens.agent(a));
   }
   if(a.branch)context.append(span(a.branch,"ag-branch"));
   info.append(context);
   const scopeName=v=>v==="."?"whole repository":v==="none"?"ask every time":v;
   const mode=a.guard?"File scope configured":a.source==="observed"?"Observation only":"Reports only";
   const tools=el("div","ag-tools",span(mode,"ag-mode"),btn("ag-preflight",()=>Preflight.open(a,opt),"Check access →"));
   info.append(tools);
   if(a.guard){
     info.append(el("p","ag-caption","Read · "+scopeName(a.guard.read)+"   /   Write · "+scopeName(a.guard.write)));
     const p=a.pause;
     if(p?.state==="waiting")info.append(el("div","ag-alert",el("b","","Waiting for phone review"),el("p","",title(p.action)+" · "+p.target),
       el("p","ag-muted","Decide by "+when(p.expires)+" on an approval-paired phone.")));
   }
   if(a.health==="offline"||a.health==="stale"||a.health==="unavailable")info.append(el("p","ag-warn","Last known state only. Current access is unconfirmed."));
   if(a.progress!=null){
     const p=el("progress","");p.value=a.progress;p.max=100;p.setAttribute("aria-label","Reported progress");
     info.append(el("div","ag-line",p,span(a.progress+"%")));
   }
   if(a.request)info.append(el("p","ag-warn","Request · "+a.request));

   if(a.shared_scope)info.append(el("p","ag-warn","Another active agent declared the same scope. Check for overlap."));
   const tabs=el("div","ag-tabs");
   tabs.setAttribute("role","group");tabs.setAttribute("aria-label","Agent details");
   const current=pane||(hasDrift(a)?"changes":"access");
   for(const [id,text] of [["access","Access"],["changes","Changes"]]){
     const b=btn("ag-tab",()=>{pane=id;last="";rerender()},text);
     if(id==="changes"&&hasDrift(a))b.append(span(a.drift.pending,"ag-pending"));
     b.dataset.tab=id;b.setAttribute("aria-pressed",String(current===id));tabs.append(b);
   }
   const log=btn("ag-tab ag-audit-open",()=>openAudit(a.key),"Audit",span(audit.count(a))," ↗");
   tabs.append(log);
   body.append(info,tabs);
   if(current==="changes")body.append(drift(a,phone));
   else{
     const panel=access(a);
     if(hasDrift(a))panel.prepend(btn("ag-change-note",()=>{pane="changes";last="";rerender()},(a.drift.summary||"Permissions changed")+" →"));
     if(a.drift?.error)panel.append(el("p","ag-warn","Permission history unavailable. Check local storage."));
     if(a.changes)panel.append(el("p","ag-fine","Shared Git history · "+a.changes.count+" paths"+(a.changes.areas?.length?" · "+a.changes.areas.join(", "):"")));
     if(a.scope?.length)panel.append(el("p","ag-fine","Declared work · "+a.scope.join(" · ")));
     body.append(panel);
   }
   if(!phone){
     const links=el("div","ag-links");
     for(const [path,text] of [["/worktrees","Activity map"],["/attention","Inbox"]]){
       const n=el("a","",text+" →");n.href=path;links.append(n)
     }
     body.append(links);
   }
   return body;
 }
 function helper(repos){
   const repo=(repos||[]).find(r=>/^[a-z0-9_.-]+\/[a-z0-9_.-]+$/i.test(r))||"owner/repo";
   return el("details","ag-note ag-help",el("summary","","Connect another computer"),
     el("p","","1 · In the STQueue folder on this PC, choose a unique ID, machine, provider and monitored repository."),
     el("code",""," .\\stq.exe agent enroll dev-02 --repo "+repo+" --node workstation --provider Claude --location remote"),
     el("p","","2 · Transfer stq-agent.py and that agent’s private profile securely. Keep the profile outside your checkout. Never paste it in chat."),
     el("p","","3 · Use one SSH tunnel. If the agent host accepts SSH, run this on the collector and leave it open."),
     el("code","","ssh -NT -o ExitOnForwardFailure=yes -R 127.0.0.1:47874:127.0.0.1:47874 user@agent-host"),
     el("p","","Alternatively, if this PC accepts SSH, run this on the agent host."),
     el("code","","ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:47874:127.0.0.1:47874 user@collector"),
     el("p","","4 · Test from the other computer. Replace PRIVATE.json with the transferred file path."),
     el("code","","python stq-agent.py --profile PRIVATE.json status"),
     el("p","","Send a report to start tracking. AGENT-PREFLIGHT.md covers heartbeats, file hooks and one-time phone approvals."));
 }
 let rerender=()=>{};
 function mount(target,d,opt={}){
   if(!d?.agents){target.replaceChildren(el("p","ag-fine","Waiting for the registry…"));return}
   const phone=!!opt.phone;
   rerender=()=>mount(target,d,opt);
   const change=()=>{last="";rerender()};
   const all=d.agents,c=d.counts;
   if(audit.visible){
     const exit=id=>{
       if(id){select(id)}else audit.reset();
       if(!phone)history.replaceState(null,"",location.pathname+(selected?"#agent="+encodeURIComponent(selected):""));
       change();
       if(phone&&id)target.querySelector(".ag-detail")?.scrollIntoView({block:"start"});else window.scrollTo(0,0);
     };
     audit.render(target,d,phone,()=>exit(""),exit);
     return;
   }
   for(const a of all){
     const t=opt.trees?.find(t=>t.repo===a.repo)?.tasks?.find(t=>t.pr&&a.pr===t.pr&&a.branch===t.branch);
     a.changes=t&&{count:t.count,areas:t.areas};
   }
   const matches={all:()=>true,review:a=>review(a)||hasDrift(a),drift:hasDrift,blocked:a=>a.state==="blocked"&&a.health==="fresh",quiet:a=>["stale","offline","unavailable"].includes(a.health)};
   const rows=all.filter(a=>matches[filter](a)&&[a.id,a.provider,a.node,a.repo,a.branch,a.objective,site(a),a.pr&&"#"+a.pr,...(a.scope||[])].join(" ").toLowerCase().includes(query.toLowerCase()));
   const visible=rows.slice(0,limit);
   if(!visible.some(a=>a.key===selected)){
      const index=rows.findIndex(a=>a.key===selected);
      if(index>=limit){limit=index+1;return mount(target,d,opt)}
      selected=rows[0]?.key||"";pane="";
   }
   const active=visible.find(a=>a.key===selected);
   const signature=JSON.stringify([pane,c,d.warning,d.receiving,filter,query,limit,selected,visible,phone,Math.floor(Date.now()/15000)]);
   if(last===signature&&target.querySelector(".ag-root"))return;
   const root=el("div","ag-root"+(phone?" ag-mobile":""));
   const header=el("div","ag-top",el("h1","","Agents",span(String(c.total),"ag-total")));
   header.append(btn("ag-preflight",()=>Preflight.open(null,opt),"New preflight"));
   if(phone)header.append(btn("ag-link",opt.back,"Queue →"));
   else header.append(span(d.receiving?"Check-ins enabled":"Local observation","ag-muted"));
   root.append(header);
   const bar=el("div","ag-utilities",btn("ag-all-audit",()=>openAudit(),"Audit trail ↗"));
   if(!phone)bar.append(helper(d.repos));
   else bar.append(span(c.paused?c.paused+" waiting for review":d.receiving?"Check-ins enabled":"Local observation","ag-muted"));
   root.append(bar);
   if(d.warning)root.append(el("p","ag-warn",d.warning));
   if(d.truncated)root.append(el("p","ag-warn","Showing 80 priority records. Open the PC for the complete registry."));
   const nav=el("div","ag-controls");
   const chips=el("div","ag-filters");
   for(const [id,label,n] of [["all","All",c.total],["review","Review",c.risk],["drift","Drift",c.drift||0],["blocked","Blocked",c.blocked],["quiet","Quiet",c.offline+c.stale+c.unavailable]]){
     const b=btn("ag-filter",()=>{filter=id;selected="";limit=40;pane="";change()},label,span(n,["review","drift"].includes(id)&&n?"ag-high":""));
     b.setAttribute("aria-pressed",String(filter===id));chips.append(b)
   }
   nav.append(chips);
   if(!phone||all.length>3){
     const search=el("input","ag-search");search.type="search";search.placeholder="Agent, machine, PR or repo";search.setAttribute("aria-label","Filter agents");search.value=query;
     search.oninput=()=>{query=search.value;limit=40;selected="";pane="";change()};nav.append(search);
   }
   root.append(nav);
   const list=el("div","ag-list"),layout=el("div","ag-layout",list);
   if(!rows.length){
     root.append(el("section","ag-empty",el("h2","",all.length?"No matching agents":"No agents connected"),el("p","ag-fine",all.length?"Change the filters to see other agents.":"Link a local session or enroll a reporter from the PC.")));
   }else{
     if(!phone||all.length!==1){
       for(const a of visible){
         const selectRow=btn("ag-row",()=>{selected=a.key;pane="";change();if(phone)target.querySelector(".ag-detail")?.scrollIntoView({block:"start"})},
           el("div","ag-line",el("strong","",a.id),place(a),badge(a)),el("div","ag-caption",[a.node,desc(a),ago(a.seen)].join(" · ")),
           el("div","ag-desc"+(reason(a)?" ag-reason":""),reason(a)||a.objective||a.repo));
         selectRow.dataset.agent=a.key;
         selectRow.setAttribute("aria-pressed",String(a.key===selected));list.append(selectRow);
       }
       if(rows.length>limit)list.append(btn("ag-link",()=>{limit+=40;change()},"Load more · "+(rows.length-limit)+" remaining"));
     }else list.hidden=true;
     if(active)layout.append(detail(active,phone,opt));
     root.append(layout);
   }
   const searchActive=target.querySelector(".ag-search")===document.activeElement;
   const pos=document.activeElement?.selectionStart,focus=document.activeElement?.dataset?.agent;
   const tab=document.activeElement?.dataset?.tab,scroll=target.querySelector(".ag-list")?.scrollTop||0;
   for(const d of target.querySelectorAll("details[open]")){
     const next=root.querySelector(d.classList.contains("ag-help")?".ag-help":".ag-access details");
     if(next)next.open=true;
   }
   last=signature;target.replaceChildren(root);
   list.scrollTop=scroll;
   if(tab)for(const b of root.querySelectorAll(".ag-tab"))if(b.dataset.tab===tab)b.focus({preventScroll:true});
   if(searchActive){const s=root.querySelector(".ag-search");if(s){s.focus({preventScroll:true});s.setSelectionRange(pos,pos)}}
   if(focus)for(const b of root.querySelectorAll(".ag-row"))if(b.dataset.agent===focus)b.focus({preventScroll:true});
 }
 return {mount,entry,select,reset,restore,audit:id=>openAudit(id,false)};
})();
if(document.body.classList.contains("registry-page")){
 const root=document.getElementById("agentScreen"),sync=document.getElementById("agentSync");
 Agents.restore();
 window.addEventListener("hashchange",Agents.restore);
 let busy=false;
 async function load(){
   if(busy)return;busy=true;
   try{
     const [r,overview]=await Promise.all([fetch("/api/agents",{cache:"no-store",signal:AbortSignal.timeout(6000)}),fetch("/api/status",{cache:"no-store",signal:AbortSignal.timeout(6000)}).then(r=>r.json()).catch(()=>null)]);
     if(!r.ok)throw Error();
     const data=await r.json();
     Agents.mount(root,data,{trees:overview?.worktrees});
     const age=Math.max(0,Math.floor(Date.now()/1000)-data.time);
     sync.textContent=age>15?"Stale registry":"Synced · "+age+"s ago";sync.className=age>15?"ag-high":"ag-green";
   }catch{sync.textContent="Registry offline";sync.className="ag-high"}
   finally{busy=false}
 }
 document.getElementById("agentRefresh").onclick=load;
 setInterval(()=>{if(!document.hidden)load()},5000);load();
}
