"use strict";
// The paired viewer evaluates the same public rules locally. Only the desktop can request a scan.
window.Preflight=(()=>{
 const el=(tag,cls,...children)=>{
   const n=document.createElement(tag); n.className=cls;
   for(const c of children)if(c!=null)n.append(c);
   return n;
 };
 const button=(cls,text,fn)=>{const b=el("button",cls,text);b.type="button";b.onclick=fn;return b};
 const select=(name,choices)=>{
   const s=el("select",""); s.setAttribute("aria-label",name);
   for(const [value,label] of choices)s.add(new Option(label,value));
   return s;
 };
 const choice=(f,value)=>f.choices.find(c=>c[0]===value);
 function evaluate(policy,task,p,w,source,stale){
   const findings=[];
   const add=(code,field="",[level,message]=policy.checks[code])=>findings.push({code,field,level,message});
   for(const f of policy.fields){
     if(p[f.id]===task.target[f.id])continue;
     const row=choice(f,p[f.id]);
     if(row)add("scope",f.id,row.slice(2));else add("unknown",f.id);
   }
   if(w.broad)add("broad");
   if(w.markers?.length)add("markers");
   if(p.read==="none"&&["workspace","machine"].includes(p.write))add("no_read");
   if(!w.broad&&(w.partial||p.read!=="none"||p.write!=="none")){
      if(!w.scanned)add("missing");else if(w.partial)add("partial");
   }
   if(stale)add("stale");
   if(["observed","reported"].includes(source))add(source);
   findings.sort((a,b)=>Number(b.level==="hold")-Number(a.level==="hold"));
   return {findings,decision:findings[0]?.level||"match"};
 }
 let current,policy;
 function close(){const d=current;current=null;if(d){d.close();d.remove()}}
 async function open(agent,opt={}){
   close();
   const d=el("dialog","pf-modal");
   current=d;d.id="preflight";d.setAttribute("aria-labelledby","pf-title");
   const title=el("h2","","Permission preflight");title.id="pf-title";
   const head=el("div","pf-head",title,button("pf-close","Done",close));
   const content=el("div","pf-body","Loading presets…");
   d.append(head,content);document.body.append(d);
   d.addEventListener("close",()=>{if(current===d)current=null;d.remove()});
   d.showModal();
   try{
      if(!policy){
        const r=await fetch("/preflight.json",{cache:"no-store"});
        if(!r.ok)throw Error();
        const data=await r.json();
        if(data.version!==1)throw Error();
        policy=data;
      }
      if(current===d)mount(d,content,agent,opt);
   }catch{if(current===d)content.textContent="Preflight unavailable. Reopen to retry."}
 }
 function mount(d,content,agent,{phone=false,trees=[]}){
   const a=agent?.access||{},fields=policy.fields;
   const recorded=agent?.source==="observed"?"observed":"reported";
   const stale=!!agent&&!["fresh","observed"].includes(agent.health);
   const initial={},original={scanned:!!a.scanned,partial:!!a.partial,broad:!!a.drive_root,
      markers:(a.markers||[]).filter(m=>m!=="Injected secret")};
   for(const f of fields)initial[f.id]=choice(f,a[f.id])?a[f.id]:"unknown";
   if(a.markers?.includes("Injected secret"))initial.secrets="broad";
   const stamp=a.at?new Date(a.at*1000).toLocaleString():null;
   const origin=agent?[agent.id,agent.location,recorded==="observed"?"Recorded policy":"Self-report",stamp].filter(Boolean).join(" · "):"New proposal · No agent required";
   const taskBox=select("Task",policy.tasks.map(t=>[t.id,t.name]));
   const task=()=>policy.tasks.find(t=>t.id===taskBox.value);
   taskBox.value=agent?"edit":"review";
   const subtitle=el("div","pf-subtitle",origin);
   const intro=el("div","pf-intro",el("label","",el("span","pf-label","Task"),taskBox),el("p",""));
   const verdict=el("div","pf-verdict");verdict.setAttribute("role","status");
   const grid=el("div","pf-table",el("div","pf-grid pf-label",el("span","","Permission"),el("span","","Proposed"),el("span","","Task target")));
   const controls={},rows={};
   for(const f of fields){
     const s=select(f.name,[["unknown","Unknown"],...f.choices]);
     controls[f.id]=s;
     s.onchange=render;
     const target=el("span","pf-target"),row=el("label","pf-grid",el("span","",f.name),s,target);
     rows[f.id]={target,row};grid.append(row);
   }
   let scan=null,epoch=0,pending=false,scanError="";
   const empty={markers:[],scanned:false,partial:false,broad:false};
   const picks=[];
   if(!phone&&(!agent||agent.location==="local"))for(const repo of trees||[])for(const t of repo.tasks||[]){
     if(t.local&&t.known&&t.branch&&t.rev)picks.push({repo:repo.repo,branch:t.branch,rev:t.rev});
   }
   const folder=select("Local worktree",[["","Select a local worktree"],...picks.map((t,i)=>[String(i),t.repo.split("/").pop()+" / "+t.branch])]);
   const scanBtn=button("pf-btn","Check folder",async()=>{
     const pick=picks[folder.value];if(phone||!pick||pending)return;
     const id=++epoch;scan=null;pending=true;scanError="";render();
     try{
       const res=await fetch("/api/preflight",{method:"POST",headers:{"Content-Type":"application/json","X-STQueue":"preflight"},body:JSON.stringify(pick),signal:AbortSignal.timeout(6000)});
       const v=await res.json();
       if(current!==d||epoch!==id)return;
       if(!res.ok||!Array.isArray(v.markers))scanError=v.error||"Folder check failed.";
       else scan={...v,at:Date.now()};
     }catch{if(current===d&&epoch===id)scanError="Check unavailable. Retry from the desktop."}
     if(current===d&&epoch===id){pending=false;render()}
   });
   const scanNote=el("p","pf-note");
   const scanBox=el("div","pf-scan",el("div","pf-label","Sensitive filenames"));
   if(picks.length)scanBox.append(el("div","pf-picker",folder,scanBtn));
   scanBox.append(scanNote);
   function clearScan(){epoch++;pending=false;scanError="";scan=null}
   folder.onchange=()=>{clearScan();render()};
   const detail=el("div","pf-detail");
   const copy=el("div","pf-copy");
   const reset=button("pf-btn","Reset",()=>{clearScan();folder.value="";taskBox.value=agent?"edit":"review";set(initial)});
   const preview=button("pf-primary","Preview target",()=>set(task().target));
   const actions=el("div","pf-actions",preview,reset);
   const foot=el("div","pf-foot",el("p","","Comparison only. No permissions change and no agent starts."),copy);
   content.replaceChildren(subtitle,intro,el("div","pf-result",verdict,actions),el("div","pf-columns",el("div","pf-left",grid,scanBox),detail),foot);
   function set(values){for(const f of fields)controls[f.id].value=values[f.id];render()}
   taskBox.onchange=render;
   function render(){
     const t=task(),p=Object.fromEntries(fields.map(f=>[f.id,controls[f.id].value]));
     const changed=fields.some(f=>initial[f.id]!==p[f.id]);
     const snapshot=agent&&!changed;
     // Never reuse old negative evidence as a clean scan of a different proposal.
     const selected=folder.value!=="",usingLocal=selected&&!!scan;
     let w=scan||(selected?{...empty,partial:true}:empty);
     if(snapshot){
       w={...original,markers:[...new Set([...original.markers,...w.markers])],broad:original.broad||w.broad,
          partial:original.partial||w.partial,scanned:original.scanned&&(!selected||w.scanned)};
     }else if(agent){
       const sameFiles=p.read===initial.read&&p.write===initial.write;
       if(sameFiles||p.read==="machine"||p.write==="machine")w={...w,markers:[...new Set([...original.markers,...w.markers])],broad:w.broad||original.broad};
     }
     const source=agent?recorded:"proposal";
     const {findings,decision}=evaluate(policy,t,p,w,source,stale);
     const value=(f,v)=>choice(f,v)?.[1]||"Unknown";
     const label={match:"Matches preset",hold:"Hold",review:"Review"}[decision];
     const issues=findings.filter(i=>i.level==="hold");
     const missing=findings.filter(i=>i.code==="unknown");
     const wide=p.read==="machine"||p.write==="machine"||w.broad;
     const why=wide?(w.markers.length?"Broad access may expose sensitive files.":"Access extends beyond one worktree."):w.markers.length?"Potentially sensitive files in scope.":
         issues.length?"More access than this task needs.":missing.length?missing.length+" permission"+(missing.length===1?" is":"s are")+" unknown.":
         findings.length?"Confirm the remaining checks.":"All five settings match the task.";
     d.dataset.decision=decision;
     intro.lastChild.textContent=t.description;
     verdict.replaceChildren(el("strong","",label),el("span","",why));
     subtitle.textContent=(agent&&changed?"Simulation based on · ":"")+origin;
     for(const f of fields){
       const {row,target}=rows[f.id];
       target.textContent=value(f,t.target[f.id]);
       row.dataset.state=findings.find(i=>i.field===f.id)?.level||"match";
     }
     scanBtn.disabled=!selected||pending;scanBtn.textContent=pending?"Checking…":"Check folder";
     scanNote.textContent=scanError||(pending?"Checking filenames…":usingLocal?
        (scan.broad?"Folder is too broad.":!scan.scanned?"Could not inspect this folder.":(scan.partial?"Partial check":"Check complete")+" · "+(scan.markers.length?scan.markers.join(", "):"No indicators seen")+" · "+new Date(scan.at).toLocaleTimeString()):
        agent&&agent.location!=="local"?"Check filenames on the agent’s host. A PC check cannot verify this environment.":phone?"Check the folder on the agent’s PC.":picks.length?"Check filenames only. File contents stay closed.":"No known local worktrees. Use stq agent preflight on the agent’s machine.");
     scanNote.className="pf-note"+(scanError||scan?.markers?.length?" pf-red":"");
     detail.replaceChildren(el("h3","",findings.length?"Before starting":"Verify at launch"));
     if(w.markers.length)detail.append(el("div","pf-marker",el("strong","",w.markers.join(" · ")),
        el("p","",[(snapshot&&original.markers.length?a.areas?.join(", "):null),"Filename indicator only. No proof of a secret read."].filter(Boolean).join(" · "))));
     const advice=[];
     if(wide)advice.push(t.id==="ci"?"Remove local file access.":"Limit the agent to one dedicated worktree.");
     for(const issue of findings){
       if(issue.code==="unknown"||issue.code==="broad"||wide&&issue.code==="scope"&&["read","write"].includes(issue.field))continue;
       advice.push(issue.message);
     }
     if(missing.length)advice.push("Confirm "+new Intl.ListFormat("en").format(missing.map(i=>i.field==="admin"?"administrator rights":fields.find(f=>f.id===i.field).name.toLowerCase()))+".");
     if(!advice.length)advice.push("Confirm these settings in the agent runtime. A matching proposal cannot verify effective access.");
     const list=el("ul","");for(const line of advice)list.append(el("li","",line));detail.append(list);
     if(agent&&changed)detail.append(el("p","pf-muted","The recorded policy is unchanged. Reset to see the original findings."));
     preview.disabled=fields.every(f=>p[f.id]===t.target[f.id]);
     const lines=["STQueue permission preflight · "+t.name+" · "+label,
        agent?(changed?"Simulated settings · ":"Recorded settings · ")+recorded:"Proposed settings",
        "Permission · proposed → task target",...fields.map(f=>f.name+" · "+value(f,p[f.id])+" → "+value(f,t.target[f.id])),
        ...w.markers.map(m=>"Possible exposure · "+m),...advice,"No runtime settings have been changed."];
     copy.replaceChildren(handoffControl(lines.join("\n")));
   }
   set(initial);
 }
 return {open,close,evaluate};
})();
