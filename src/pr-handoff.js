"use strict";
// Served only by the loopback dashboard. The paired viewer can copy a draft.
window.PrHandoff=(()=>{
  const el=(tag,cls,...parts)=>{
    const e=document.createElement(tag);
    e.className=cls;
    for(const p of parts)if(p!=null)e.append(p);
    return e;
  };
  const div=(cls,...parts)=>el("div",cls,...parts);
  const btn=(title,action,cls="")=>{
    const b=el("button",cls,title);
    b.type="button";b.onclick=action;return b;
  };
  const link=(title,href)=>{
    const a=el("a","",title+" ↗");
    a.href=href;a.rel="noreferrer";a.target="_blank";return a;
  };
  function button(draft){
    const b=btn("Post to PR…",()=>open(draft),"prh-launch");
    b.title="Review a comment or assign "+draft.repo+" #"+draft.pr;
    b.setAttribute("aria-haspopup","dialog");
    return b;
  }
  async function request(data){
    const body=JSON.stringify(data);
    if(new TextEncoder().encode(body).length>4096)throw Error("Shorten the message and review again.");
    let result;
    try{
      const res=await fetch("/api/handoff",{method:"POST",credentials:"omit",cache:"no-store",
        headers:{"X-STQueue":"handoff","Content-Type":"application/json"},body,signal:AbortSignal.timeout(85000)});
      result=await res.json();
      if(!res.ok&&!result?.error)throw Error();
    }catch{
      throw Error(data.action==="send"?"Result unknown. Check the PR before trying again.":"Preview unavailable. Check the local collector.");
    }
    if(result.error)throw Error(result.error);
    return result;
  }
  function open(d){
    if(document.getElementById("prh-dialog"))return;
    const dialog=el("dialog","prh");
    dialog.id="prh-dialog";
    dialog.setAttribute("aria-labelledby","prh-title");
    const heading=el("h2","","PR handoff");heading.id="prh-title";
    const close=btn("Close",()=>dialog.close());
    const head=div("prh-row",heading,close);
    const content=div("prh-content");
    dialog.append(head,content);
    document.body.append(dialog);
    let sending=false,timeout;
    dialog.oncancel=e=>{if(sending)e.preventDefault()};
    dialog.onclose=()=>{clearTimeout(timeout);dialog.remove()};
    if(!d){
      content.append(el("p","prh-error","This failure has no current PR revision in STQueue. Refresh Diagnose and select a PR failure."));
      dialog.showModal();return;
    }
    const {repo,sha,pr}=d;
    const dest="https://github.com/"+repo+"/pull/"+pr;
    const where=div("prh-row prh-target",link(repo+" #"+pr,dest),el("code","",sha.slice(0,8)));
    dialog.insertBefore(where,content);
    const route=el("select","");
    for(const [value,title] of [
      ["comment","Comment only"],
      ["author","Mention PR author"+(d.author?" · @"+d.author:"")],
      ["mention","Mention agent or user"],
      ["assign","Comment and add assignee"],
      ["assign_only","Add assignee only"]
    ])route.add(new Option(title,value));
    if(d.author?.endsWith("[bot]")){
      const author=route.querySelector('[value="author"]');
      author.disabled=true;
      author.textContent="Bot author · choose an agent handle instead";
    }
    const login=el("input","");login.placeholder="@username";login.maxLength=40;
    login.autocomplete="off";login.spellcheck=false;
    const target=el("label","","GitHub username",login);
    const message=el("textarea","");message.value=d.message;message.rows=6;message.maxLength=2200;
    const note=el("label","","Comment",message);
    const help=el("p","prh-help");
    const feedback=el("p","prh-error");feedback.setAttribute("role","status");
    const review=btn("Review handoff",preview,"prh-primary");
    const fields=el("fieldset","",el("label","","Action",route),target,help,note);
    function update(){
      const v=route.value;
      target.hidden=v==="comment"||v==="author";
      note.hidden=v==="assign_only";
      help.textContent=v==="mention"?"Use the exact handle your repository listens for. A mention may trigger automation or incur costs. It cannot resume a particular agent session.":
        v==="author"?"The GitHub author may be your own account or a shared account. Check the resolved handle in the preview.":
        v.startsWith("assign")?"Adds one eligible GitHub account and keeps existing assignees. GitHub assignment alone does not resume an agent.":
        "Only this draft will be posted. Keep credentials and private context out. Choose a mention above if needed.";
      feedback.textContent="";
    }
    const edit=()=>{
      clearTimeout(timeout);
      heading.textContent="PR handoff";
      update();
      fields.disabled=false;review.disabled=false;review.textContent="Review handoff";
      content.replaceChildren(fields,feedback,div("prh-actions",btn("Cancel",()=>dialog.close()),review));
    };
    route.onchange=update;
    async function preview(){
      if(review.disabled)return;
      feedback.textContent="";
      const user=target.hidden?"":login.value.trim(),body=note.hidden?"":message.value.trim();
      if(!target.hidden&&!user){login.focus();feedback.textContent="Choose one GitHub username.";return}
      if(!note.hidden&&(!body||body.includes("@"))){
        feedback.textContent=body?"Use the mention option above and remove @ from the message.":"Enter a comment.";
        message.focus();return;
      }
      fields.disabled=true;review.disabled=true;review.textContent="Checking PR…";
      try{
        const p=await request({action:"preview",repo,pr,sha,route:route.value,login:user,message:body});
        if(!dialog.open)return;
        if(!p.token||p.repo!==repo||p.pr!==pr||p.sha!==sha||!p.sender||typeof p.private!=="boolean")
          throw Error("Unexpected preview. Refresh and verify the PR.");
        showReview(p);
      }catch(e){
        feedback.textContent=e.message;
        fields.disabled=false;review.disabled=false;review.textContent="Review handoff";
      }
    }
    function showReview(p){
      heading.textContent="Review handoff";
      const audience=div("prh-row",el("b",p.private?"":"prh-warn",p.private?"Private repository":"Public repository"),
        el("span","","Sending as @"+p.sender));
      content.replaceChildren(audience,el("p","prh-help","PR author "+(p.author?"@"+p.author:"unknown")+" · "+p.branch));
      if(/^codex:\/\/threads\/[a-f\d]{8}(?:-[a-f\d]{4}){3}-[a-f\d]{12}$/i.test(p.thread)){
        content.append(link("Open linked Codex thread on this PC",p.thread));
      }
      if(p.comment)content.append(el("pre","",p.comment));
      if(p.assign)content.append(el("b","","Add @"+p.assign+" as an assignee"));
      const action=p.assign?(p.comment?"Post and assign":"Add assignee"):"Post comment";
      const send=btn(action,async()=>{
        if(sending||send.disabled)return;
        clearTimeout(timeout);
        sending=true;send.disabled=true;back.disabled=true;close.disabled=true;send.textContent="Sending…";
        try{
          const r=await request({action:"send",token:p.token});
          heading.textContent=r.posted?"Comment posted":r.assigned?"Assignee added":"Check assignment";
          const suffix=r.posted&&Number.isSafeInteger(r.comment_id)?"#issuecomment-"+r.comment_id:"";
          content.replaceChildren(link(r.posted?"View comment":"View PR",dest+suffix));
          if(r.assigned)content.append(el("p","","@"+p.assign+" is assigned."));
          if(r.warning)content.append(el("p","prh-warn",r.warning));
        }catch(e){
          heading.textContent="Check handoff";
          content.replaceChildren(el("p","prh-error",e.message),link("Open PR",dest));
        }finally{
          sending=false;close.disabled=false;close.focus();
        }
      },"prh-primary");
      const back=btn("Edit",()=>{edit();route.focus()});
      const expiry=el("p","prh-help","Review expires in two minutes. GitHub may notify subscribers or run automation.");
      content.append(expiry,div("prh-actions",back,send));
      timeout=setTimeout(()=>{send.disabled=true;expiry.textContent="Preview expired. Choose Edit to review again."},120000);
      back.focus();
      dialog.scrollTop=0;
    }
    edit();dialog.showModal();message.focus();message.setSelectionRange(0,0);
  }
  function settings(data,selected=""){
    if(document.getElementById("prh-dialog"))return;
    const dialog=el("dialog","prh");
    dialog.id="prh-dialog";
    dialog.setAttribute("aria-label","Automatic PR reports");
    const picker=el("select","");
    for(const name of data.repos)picker.add(new Option(name,name));
    if(selected)picker.value=selected;
    const content=div("prh-content"),close=btn("Close",()=>dialog.close());
    dialog.append(div("prh-row",el("h2","","Automatic PR reports"),close),
      div("prh-target",el("label","","Repository",picker)),content);
    const enabled=new Map((data.reporting?.enabled||[]).map(p=>[p.repo,p]));
    const render=()=>{
      const repo=picker.value,policy=enabled.get(repo);
      content.replaceChildren(el("p",policy?"prh-on":"prh-help",policy?
        "On · New failures since "+new Date(policy.since*1000).toLocaleString():"Off · Manual PR handoff is still available"),
        el("p","","STQueue uses the signed-in GitHub account to keep one comment per PR for new, diagnosed failures. Only private, same-repository PRs qualify."),
        el("p","prh-help","Comments may include test names, job links, source lines and likely commits. No raw logs, agent mentions, assignments or reruns. GitHub may notify subscribers."));
      const status=el("p","prh-help"),pre=el("pre","");
      pre.hidden=true;status.setAttribute("role","status");
      const choices=[...new Set((data.investigations?.cases||[]).filter(i=>i.repo===repo&&i.pr&&i.fresh).map(i=>i.pr))];
      const sample=el("select","");sample.setAttribute("aria-label","Preview PR");
      for(const pr of choices)sample.add(new Option("#"+pr,String(pr)));
      const preview=btn("Preview only",()=>submit("preview"));
      const toggle=btn(policy?"Disable reports":"Enable for future failures",()=>submit(policy?"disable":"enable"),policy?"":"prh-primary");
      const log=(data.reporting?.recent||[]).filter(e=>e.repo===repo).slice(0,4);
      if(log.length){
        const list=el("details","prh-log",el("summary","","Recent activity"));
        for(const row of log){
          const url="https://github.com/"+repo+"/pull/"+row.pr+(row.comment?"#issuecomment-"+row.comment:"");
          list.append(div("prh-row",link("#"+row.pr,url),el("span","",row.note)));
        }
        content.append(list);
      }
      if(choices.length)content.append(div("prh-row prh-sample",sample,preview));
      content.append(status,pre,div("prh-actions",toggle));
      async function submit(action){
        picker.disabled=toggle.disabled=sample.disabled=preview.disabled=true;pre.hidden=true;
        status.className="prh-help"; status.textContent=action==="preview"?"Checking the PR and current jobs…":"Saving…";
        try{
          const payload={action,repo};
          if(action==="preview")payload.pr=Number(sample.value);
          const res=await fetch("/api/pr-reports",{method:"POST",cache:"no-store",credentials:"omit",
            headers:{"Content-Type":"application/json","X-STQueue":"pr-reports"},body:JSON.stringify(payload),signal:AbortSignal.timeout(120000)});
          const result=await res.json();
          if(!res.ok||result.error)throw Error(result.error||"Request failed.");
          if(action==="preview"){
            status.textContent="Preview only · Nothing posted";
            pre.textContent=result.preview;pre.hidden=false;
          }else{
            if(result.enabled)enabled.set(repo,result.policy);else enabled.delete(repo);
            render();
          }
        }catch(e){status.className="prh-error";status.textContent=e.message||"Check the collector."}
        finally{picker.disabled=toggle.disabled=sample.disabled=preview.disabled=false}
      }
    };
    picker.onchange=render;
    dialog.onclose=()=>dialog.remove();
    document.body.append(dialog);render();dialog.showModal();
  }
  return {button,open,settings,unavailable:()=>open(null)};
})();
