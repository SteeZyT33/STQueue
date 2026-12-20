"use strict";
window.LocalAI=(()=>{
 const key=f=>({repo:f.repo,id:f.id,run_id:f.run_id,attempt:f.attempt});
 const node=(tag,cls,text)=>{
   const n=document.createElement(tag);
   n.className=cls;
   if(text)n.textContent=text;
   return n;
 };
 const title=(name,sub)=>{
   const h=node("div","ai-heading",name);
   h.append(node("small","",sub));return h;
 };
 function answer(parent,a){
   parent.append(node("div","ai-copy",a.why),node("div","ai-copy ai-check","Verify · "+a.check));
 }
 const button=(label,cb)=>{
   const b=node("button","",label);
   b.type="button"; b.onclick=cb;
   return b;
 };
 const seconds=ms=>(ms/1000).toFixed(1)+"s";
 const gib=mib=>mib==null?"—":(mib/1024).toFixed(1)+" GiB";
 const date=(t,compact)=>new Date(t*1000).toLocaleString(undefined,{month:"short",day:"numeric",hour:"numeric",minute:"2-digit",second:"2-digit",hour12:compact?false:undefined});
 function inspector(item,job,phone=null,remote=null){
   if(document.getElementById("ai-inspector"))return;
   const dlg=node("dialog","ai-inspector");
   dlg.id="ai-inspector";
   if(phone)dlg.classList.add("ai-mobile");
   dlg.setAttribute("aria-label","AI Inspector");
   const head=node("header","ai-bar");
   const heading=node("div","ai-name");
   heading.append(node("strong","","AI Inspector"),node("div","ai-muted",job+" · Job "+item.id+" · Attempt "+item.attempt));
   if(phone)heading.append(node("div","ai-muted",item.repo));
   head.append(heading,button("Close",()=>dlg.close()));
   const main=node("div","ai-content"),feedback=node("div","ai-message"),controls=node("div","ai-actions");
   const output=node("div","ai-receipt"),picker=node("select","ai-picker");
   picker.setAttribute("aria-label","Review history");
   feedback.setAttribute("role","status");
   const research=node("details","ai-grant");
   const intro=node("summary","","Research with Pi");
   research.append(intro,node("p","","Choose what 9B may read for this review. Pi can request a subset. No checkout, shell or external calls."));
   const reads=node("div","ai-reads");
   const approved=[];
   for(const [id,name,scope] of [["timing","Timing","Duration vs median"],["recurrence","Recurrence","Matches in this repo"],["signals","Signals","Classifier markers"]]){
     const label=node("label",""),check=node("input",""),desc=node("span","",name);
     check.type="checkbox";check.value=id;check.onchange=permissions;
     desc.append(node("small","",scope));label.append(check,desc);reads.append(label);
     approved.push(check);
   }
   const run=button(phone?"Review selection":"Approve once & run",()=>send(phone?"preview":"research",{approved:approved.filter(x=>x.checked).map(x=>x.value)}));
   const block=node("span","ai-muted"),grantLine=node("div","ai-actions");
   grantLine.append(run,block);research.append(reads,grantLine);
   const refresh=button("Refresh 9B",()=>send("refresh")),stop=button("Stop review",()=>send("stop"));
   stop.className="ai-stop";
   head.insertBefore(stop,head.lastChild);
   const access=node("div","ai-access");
   const session=button("Enable Pi for 1 hour",async()=>{
     if(!remote||pending||!state)return;
     session.disabled=true;pending=true;seq++;clearTimeout(timer);
     try{
       await remote(!state.can_approve);
       resetReview();
       approved.forEach(c=>c.checked=false);
     }catch(e){
       feedback.textContent=e.message;feedback.classList.add("ai-error");
     }finally{
       pending=false;
       if(dlg.open)send("inspect");
     }
   });
   session.hidden=true;
   const confirmation=node("div","ai-confirm"),scope=node("p",""),ttl=node("span","ai-muted");
   let review=null,clock;
   const cancel=button("Back",()=>{resetReview();permissions()});
   const confirm=button("Approve once & run",()=>{
     if(!pending&&review&&!confirm.disabled)send("research",{ticket:review.ticket});
   });
   const buttons=node("div","ai-actions");
   buttons.append(cancel,confirm);
   confirmation.append(node("strong","","Confirm this investigation"),scope,ttl,buttons);
   confirmation.hidden=true;
   if(phone){
     refresh.hidden=true;
     research.append(confirmation);
     controls.append(access);if(remote)controls.append(session);
   }else controls.append(refresh,node("span","ai-muted","This PC only · up to 14 days"));
   if(remote)main.append(feedback,picker,controls,research,output);
   else if(phone)main.append(feedback,picker,research,output,controls);
   else main.append(feedback,picker,output,research,controls);
   dlg.append(head,main);
   document.body.append(dlg);
   dlg.showModal();
   dlg.addEventListener("keydown",e=>e.stopPropagation());
   let timer,selected="",last="",state=null,pending=false,seq=0;
   dlg.onclose=()=>{clearTimeout(timer);clearInterval(clock);dlg.remove()};
   picker.onchange=()=>{selected=picker.value;last="";render()};
   function resetReview(){
     review=null;clearInterval(clock);
     reads.hidden=grantLine.hidden=false;
     confirmation.hidden=true;
     approved.forEach(c=>c.disabled=false);
   }
   function countdown(){
     if(!review)return;
     const left=Math.ceil((review.until-Date.now())/1000);
     ttl.textContent=left>0?"Expires in "+left+"s":"Expired · go back to review again";
     confirm.disabled=left<=0||pending||!state?.can_approve||!!state.pi_block;
   }
   function showReview(data){
     const {ticket,key:k,approved:tools,seconds}=data;
     if(!ticket||k.repo!==item.repo||k.id!==item.id||k.run_id!==item.run_id||k.attempt!==item.attempt||
        JSON.stringify(tools)!==JSON.stringify(approved.filter(c=>c.checked).map(c=>c.value)))throw Error("Selection changed. Review it again.");
     review={ticket,until:Date.now()+seconds*1000};
     reads.hidden=grantLine.hidden=true;
     confirmation.hidden=false;
     scope.textContent=item.repo+" · "+job+" · attempt "+item.attempt+". Allow Pi to read "+tools.join(", ")+" once for job "+item.id+"?";
     clearInterval(clock);clock=setInterval(countdown,1000);
     countdown();confirmation.scrollIntoView({block:"nearest"});
   }
   function permissions(){
     const reason=state?.pi_block;
     run.disabled=pending||!state?.pi||!!reason||!!phone&&!state?.can_approve||!approved.some(c=>c.checked);
     if(phone&&review){
       if(!state?.can_approve||reason)resetReview();
       else countdown();
     }
     block.textContent=reason||"Idle only · stops if CI starts";
   }
   function receipt(r){
     const card=node("article","ai-article");
     const top=node("div","ai-label");
     top.append(node("strong","",r.mode),node("span","ai-result "+r.state,r.state),node("span","ai-muted",seconds(r.elapsed_ms)));
     card.append(top);
     if(r.from_phone)card.append(node("div","ai-muted","Approved once from a paired phone"));
     if(r.reused)card.append(node("div","ai-muted","Reused from job "+r.origin_job+" · identical facts in this repository"));
     if(r.reason)card.append(node("div","ai-reason",r.reason));
     if(r.answer)answer(card,r.answer);
     else if(r.state==="running")card.append(node("div","ai-copy","In progress · "+(r.events.at(-1)?.name||"Checking resources")));
     else if(!r.reason)card.append(node("div","ai-muted","The collector stopped before this review finished."));
     card.append(node("div","ai-meta",r.model+" · "+(r.idle?"Runners idle":"Runners active")+" at start"));
     if(r.samples){
       const m=r.samples,stats=node("div","ai-stats");
       for(const [label,value] of [["Peak CPU",m.peak_cpu+"%"],["Min free RAM",gib(m.min_ram)],["Min free VRAM",gib(m.min_vram)],["Peak GPU temp",m.max_gpu_temp==null?"—":m.max_gpu_temp+" °C"]]){
         const metric=node("div","","");
         metric.append(node("span","",label),node("strong","",value));stats.append(metric);
       }
       card.append(stats,node("div","ai-muted","Sampled host readings · includes other processes"));
     }
     const events=node("div","ai-events");
     for(const e of r.events){
       const d=node("details",""),title=node("summary","",e.name);
       title.append(node("time","","+"+seconds(e.at)));d.append(title);
       if(e.data?.prompt){
         const {prompt,...params}=e.data;
         d.append(node("h4","","Exact prompt"),node("pre","",prompt),node("h4","","Model settings & response format"),node("pre","",JSON.stringify(params,null,2)));
       }else d.append(node("pre","",JSON.stringify(e.data,null,2)));
       events.append(d);
     }
     if(r.answer){
        const d=node("details","");
        d.append(node("summary","","Validated output"),node("pre","",JSON.stringify(r.answer,null,2)));events.append(d);
     }
     if(events.childElementCount)card.append(node("h3","","Evidence & model calls"),events);
     return card;
   }
   function render(){
     const s=state;
     research.hidden=!s.pi||!!phone&&!s.can_approve;
     if(phone)intro.textContent=s.pi_block?"Research with Pi · "+(s.active?"busy":"idle only"):"Research with Pi";
     if(phone)access.textContent=!s.pi?"Pi is unavailable on this PC.":s.can_approve?"Pi approvals enabled · one investigation at a time":(s.expired?"Pi pairing ended. ":"Read-only. ")+"On the PC, open Connect → Pair for Pi investigations to approve reads.";
     if(remote&&s.pi){
       access.textContent=s.can_approve?"Tailscale · Pi approvals enabled":(s.expired?"Pi session ended. ":"")+"Tailscale · view only";
       session.textContent=s.can_approve?"End Pi access":"Enable Pi for 1 hour";
       session.hidden=false;session.disabled=pending;
     }else session.hidden=true;
     refresh.disabled=pending||!!s.quick_block;
     refresh.title=s.quick_block||"Capture a fresh 9B explanation";
     stop.hidden=!!phone||!s.can_stop;stop.disabled=pending||s.stopping;
     permissions();
     feedback.classList.remove("ai-error");
     feedback.textContent=s.stopping?"Stopping review…":s.active?s.active+" in progress · monitoring local workers":s.quick_block||"";
     const entries=s.history.map(r=>({id:String(r.id),title:date(r.started,phone)+" · "+r.mode+(phone?"":" · "+r.state),record:r}));
     for(const [mode,a] of [["27B",s.deep],["9B",s.quick]]){
       if(a&&!s.history.some(r=>r.mode===mode&&r.answer?.why===a.why&&r.answer?.check===a.check)){
         entries.push({id:mode,title:mode+" · cached answer",cached:a});
       }
     }
     const entry=entries.find(x=>x.id===selected)||entries[0];
     const stamp=JSON.stringify(entries);
     if(stamp===last)return;
     last=stamp;
     const same=entry?.id===picker.value;
     if(!same&&s.active)main.scrollTop=0;
     const open=[...output.querySelectorAll("details")].map(d=>same&&d.open);
     picker.replaceChildren(...entries.map(x=>new Option(x.title,x.id)));
     picker.hidden=entries.length<1;
     picker.value=entry?.id||"";
     output.replaceChildren();
     if(!entry)output.append(node("p","ai-muted",phone?"No recorded reviews for this job yet.":"No reviews yet. Refresh 9B to record an explanation."));
     else if(entry.record)output.append(receipt(entry.record));
     else{
       output.append(node("div","ai-muted","Cached answer · no matching history available."));answer(output,entry.cached);
     }
     output.querySelectorAll("details").forEach((d,i)=>d.open=!!open[i]);
   }
   async function send(action,fields={}){
     if(!dlg.open||pending)return;
     clearTimeout(timer);
     const ticket=++seq,write=action!=="inspect";
     if(write){
       pending=true;run.disabled=true;refresh.disabled=true;stop.disabled=true;
       if(phone){cancel.disabled=confirm.disabled=true;approved.forEach(c=>c.disabled=true)}
       feedback.textContent="Checking request…";
     }
     try{
       const payload={action,key:item,...fields};
       let data;
       if(phone)data=await phone(payload);
       else{
         const res=await fetch("/api/ai-inspector",{method:"POST",headers:{"Content-Type":"application/json","X-STQueue":"ai-inspector"},
           body:JSON.stringify(payload),cache:"no-store",signal:AbortSignal.timeout(7000)});
         data=await res.json();
         if(!res.ok)throw Error(data.error||"Refresh the failure and try again.");
       }
       if(ticket!==seq||!dlg.open)return;
       if(data.error)throw Error(data.error);
       if(action==="preview"){
         showReview(data);
         feedback.textContent="";
       }else if(write){
         if(!data.accepted)throw Error("Request unconfirmed. Check review history.");
         selected="";last="";
         if(action==="research"){
           resetReview();approved.forEach(c=>c.checked=false);research.open=false;
           if(phone)main.scrollTop=0;
         }
         feedback.textContent=action==="stop"?"Stopping review…":"Request accepted";
       }else{state=data;render()}
     }catch(err){
       if(ticket!==seq)return;
       if(phone){
         resetReview();approved.forEach(c=>c.checked=false);
         if(state)state.can_approve=false;
         research.hidden=true;
         session.disabled=true;
         access.textContent="Approvals paused until the viewer reconnects.";
       }
       feedback.textContent=err.message||"Collector unavailable";
       feedback.classList.add("ai-error");
       run.disabled=refresh.disabled=stop.disabled=true;
     }finally{
       if(ticket===seq&&dlg.open){
         pending=false;
         if(phone){cancel.disabled=false;approved.forEach(c=>c.disabled=false);countdown()}
         timer=setTimeout(()=>send("inspect"),write?650:state?.active?1300:5000);
       }
     }
   }
   research.hidden=stop.hidden=picker.hidden=true;
   refresh.disabled=true;
   feedback.textContent="Loading local history…";
   send("inspect");
 }
 function attach(parent,f,watch=false){
   if(!f.ai)return;
   const root=node("section","stq-ai"),item=key(f);
   root.setAttribute("aria-label","Local explanation");
   parent.append(root);
   let last="",sending=false;
   function paint(ai){
     const stamp=JSON.stringify(ai);
     if(stamp===last)return;
     last=stamp;
     const historyOpen=root.querySelector("details")?.open;
     root.replaceChildren();
     const busy=ai.state==="deep";
     root.append(title(ai.deep?"Local review · 27B":"Local explanation · 9B","AI suggestion · verify against the evidence"));
     const inspect=button("AI Inspector",()=>inspector(item,f.job||"Failure"));
     root.firstElementChild.append(inspect);
     if(ai.deep){
       answer(root,ai.deep);
       if(ai.quick){
         const d=node("details","ai-history");
         d.open=!!historyOpen;d.append(node("summary","","Compare 9B explanation"));answer(d,ai.quick);root.append(d);
       }
       return;
     }
     if(ai.quick)answer(root,ai.quick);
     const info=node("div","ai-status"+(ai.state==="stopped"?" ai-alert":""));
     info.setAttribute("role","status");
     info.textContent=busy?"Reviewing with 27B… Stops if a runner starts work.":ai.state==="quick"?"Explaining with 9B…":ai.message||"";
     root.append(info);
     if(ai.deep_block==="27B is not configured")return;
     const tools=node("div","ai-controls"),b=node("button","",busy?"Reviewing…":"Dig deeper · 27B");
     b.type="button";b.disabled=busy||!!ai.deep_block||sending;
     b.onclick=async()=>{
       if(b.disabled||sending)return;
       sending=true;b.disabled=true;info.textContent="Checking runner availability…";
       try{
         const res=await fetch("/api/local-ai",{method:"POST",headers:{"Content-Type":"application/json","X-STQueue":"local-ai"},
           body:JSON.stringify(item),signal:AbortSignal.timeout(7000)});
         const data=await res.json();
         if(!res.ok||!data.accepted)throw Error(data.error||"Refresh this failure and try again.");
         info.textContent="27B requested. Checking local workers…";
         last="";
       }catch(err){
         info.textContent=err.message||"Unable to reach the collector.";
         info.classList.add("ai-alert");b.disabled=false;
       }finally{sending=false}
     };
     tools.append(b);
     if(!busy)tools.append(node("span","ai-status",ai.deep_block||"Idle only · stops when work starts"));
     root.append(tools);
   }
   paint(f.ai);
   // Inspector sheets stay open across dashboard snapshots.
   if(watch&&!f.ai.deep){
     const update=async()=>{
       if(!root.isConnected||!root.closest("dialog[open]"))return;
       if(!document.hidden&&!sending){
         try{
           const res=await fetch("/api/diagnostics",{cache:"no-store",signal:AbortSignal.timeout(5000)});
           const row=(await res.json()).failures.find(j=>j.id===item.id&&j.repo===item.repo&&j.run_id===item.run_id&&j.attempt===item.attempt);
           if(!row?.ai){root.remove();return}
           paint(row.ai);
           if(row.ai.deep)return;
         }catch{ /* Preserve the last result while the collector reconnects. */ }
       }
       setTimeout(update,3000);
     };
     setTimeout(update,2500);
   }
 }
 return {attach,mobile:(f,exchange,remote)=>inspector(key(f),f.job||f.name||"Failure",exchange,remote)};
})();
