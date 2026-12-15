// Repository manager
"use strict";
(()=>{
 const $=id=>document.getElementById(id),box=$("repoManager"),input=$("rmName"),msg=$("rmMsg");
 const node=(tag,text,cls="")=>{const e=document.createElement(tag);e.className=cls;e.textContent=text;return e};
 const button=(text,click,cls)=>{const b=node("button",text,cls);b.type="button";b.onclick=click;return b};
 const line=(...children)=>{const e=node("div","","rm-row");e.append(...children);return e};
 const visibility=p=>p===false?"Public":p===true?"Private":"Visibility unknown";
 let repos=[],choices=null,busy=false,editable=false,generation=0,added="";
 function hint(text="",tone=""){msg.textContent=text;msg.className=tone}
 function lock(active){
    busy=active;
    input.disabled=$("rmCheck").disabled=$("rmLoad").disabled=active||!editable;
    for(const b of box.querySelectorAll("#rmChoices button,#rmReview button"))b.disabled=active;
 }
 function scope(){
    $("rmCount").textContent="Monitoring · "+repos.length;
    const list=$("rmList");list.replaceChildren();
    for(const repo of repos){
       const ready=Array.from($("repo").options).some(o=>o.value===repo);
       const b=button(ready?"View →":"Syncing…",()=>{
          $("repo").value=repo;$("repo").dispatchEvent(new Event("change"));box.close()
       });b.disabled=!ready;
       list.append(line(node("span",repo,"rm-repo"),b))
    }
 }
 function browse(){
    const items=$("rmChoices");items.replaceChildren();
    if(!choices)return;
    const q=input.value.trim().toLowerCase().replace(/^https:\/\/github\.com\//,"").replace(/\/$/,"");
    for(const r of choices.filter(r=>!repos.includes(r.repo)&&r.repo.toLowerCase().includes(q))){
       const b=button("",()=>{input.value=r.repo;check()},"rm-choice");
       b.append(node("span",r.repo,"rm-repo"),node("span",visibility(r.private)+"  →"));items.append(b)
    }
    if(!items.children.length)items.append(node("p","No match in the 50 most recently updated repositories. Enter the full name above to check another.","rm-dim"))
 }
 function clear(){
    added="";$("rmReview").replaceChildren();$("rmBrowse").hidden=false;hint();browse()
 }
 async function request(data,onDone){
    if(busy)return;
    const id=++generation;lock(true);
    const options={cache:"no-store",credentials:"omit",signal:AbortSignal.timeout(60000)};
    if(data)Object.assign(options,{method:"POST",headers:{"Content-Type":"application/json","X-STQueue":"repositories"},body:JSON.stringify(data)});
    try{
      const response=await fetch("/api/repositories",options);const result=await response.json();
      if(id!==generation||!box.open)return;
      if(!response.ok||result.error){hint(result.error||"The collector could not complete this request.","rm-bad");return}
      hint();onDone(result)
    }catch{
      if(id===generation)hint(data?.action==="add"?"Could not confirm the save. Reopen this panel to check the monitored list.":"Could not reach the collector. Try again.","rm-bad")
    }finally{if(id===generation)lock(false)}
 }
 function review(r){
    const panel=$("rmReview");panel.replaceChildren();$("rmBrowse").hidden=true;
    const card=node("div","","rm-card");
    card.append(line(node("strong",r.repo),node("span",visibility(r.private),"rm-chip")));
    card.append(node("p","✓ Actions readable     ·     "+r.runs.toLocaleString()+" workflow runs"));
    card.append(node("p","✓ Runner list readable     ·     "+r.runners+" registered"));
    if(!r.runners)card.append(node("p","No runners registered. You can still monitor GitHub-hosted runs.","rm-warn"));
    const cancel=button("Change",()=>{clear();input.select()});
    const add=button("Add repository",()=>{
      hint("Confirming access and saving settings…");
      request({action:"add",repo:r.repo,id:r.id},result=>{
         added=result.added;repos=result.repos;input.value="";scope();panel.replaceChildren();
         hint(added+" added. The first sync may take a moment.","rm-ok");
         panel.append(button("Add another",()=>{clear();input.focus()}));
      })
    },"rm-primary");
    panel.append(card,line(cancel,add))
 }
 function check(){
    if(busy||!editable)return;
    clear();const repo=input.value.trim();
    if(!repo){hint("Enter a repository name.","rm-bad");return}
    const normalized=repo.replace(/^https:\/\/github\.com\//,"").replace(/\/$/,"");
    if(!/^[\w.-]{1,100}\/[\w.-]{1,100}$/.test(normalized)||normalized.split("/").some(x=>x==="."||x==="..")){
       hint("Use owner/repo or https://github.com/owner/repo.","rm-bad");return
    }
    if(repos.some(r=>r.toLowerCase()===normalized.toLowerCase())){hint("Already monitored. Choose View below.","rm-warn");return}
    hint("Checking repository and Actions access…");
    request({action:"check",repo},review)
 }
 function open(){
    if(box.open)return;
    editable=false;repos=[];choices=null;input.value="";clear();scope();box.showModal();
    hint("Loading monitored repositories…");
    request(null,data=>{
       repos=data.repos;editable=data.editable;scope();
       if(!editable)hint("This session uses command-line repository overrides. Start with stq.json to enable changes.","rm-warn");
       else requestAnimationFrame(()=>{if(box.open)input.focus()})
    })
 }
 $("rmLoad").onclick=()=>{
   hint("Reading recent repositories from GitHub…");
   request({action:"discover"},result=>{choices=result.available;browse();$("rmLoad").textContent="Refresh list"})
 };
 input.oninput=clear;
 $("rmForm").onsubmit=e=>{e.preventDefault();check()};
 $("repoAdd").onclick=open;
 $("rmClose").onclick=()=>box.close();
 box.addEventListener("close",()=>{
    generation++;lock(false);choices=null;$("rmChoices").replaceChildren();$("rmLoad").textContent="Browse GitHub";
    if(location.hash==="#repositories")history.replaceState(null,"",location.pathname)
 });
 window.addEventListener("stq-repos",()=>{
    if(!box.open)return;
    const current=Array.from($("repo").options).map(o=>o.value).filter(Boolean);
    if(current.length>=repos.length)repos=current;
    scope();if(added&&current.includes(added))hint(added+" is now monitored.","rm-ok")
 });
 const hash=()=>{if(location.hash==="#repositories")open()};
 window.addEventListener("hashchange",hash);hash()
})();
