"use strict";
// Both local pages use this sheet. Never let a table refresh change which attempt is open.
const runInspector=(()=>{
  const box=document.createElement("dialog");
  box.id="runDetails";box.setAttribute("aria-labelledby","rdTitle");
  document.body.append(box);
  let pending,returnTo,previous;
  const node=(tag,text,cls)=>{
    const n=document.createElement(tag);
    if(text!=null)n.textContent=text;
    if(cls)n.className=cls;
    return n;
  };
  const external=(text,url)=>{
    const a=node("a",text,"blue");
    a.href=url;a.target="_blank";a.rel="noreferrer";return a;
  };
  const time=s=>s?new Date(s*1000).toLocaleString():"—";
  const elapsed=s=>s==null?"—":(s>=3600?Math.floor(s/3600)+"h ":"")+
    (s>=60?Math.floor(s/60)%60+"m ":"")+Math.floor(s%60)+"s";
  const isFailure=s=>["failed","failure","error","timed_out","startup_failure","action_required","cancelled_by_error"].includes(s);
  const color=s=>isFailure(s)?"red":
    s==="success"?"green":s==="in_progress"?"blue":s==="queued"?"amber":"muted";
  const signal=s=>node("span",(s||"Unknown").replaceAll("_"," "),"signal "+color(s));
  const good=n=>Number.isSafeInteger(n)&&n>0;
  function populate(body,rec,data,files){
    const r=data?.run||rec, jobs=data?.jobs||[];
    const repo="https://github.com/"+rec.repo;
    const chosen=jobs.find(j=>j.id===rec.jobId)||jobs.find(j=>color(j.status)==="red")||
      jobs.find(j=>j.status==="in_progress")||jobs[0];
    const summary=node("div",null,"rd-summary");
    const add=(label,value)=>{
      const pair=node("div");pair.append(node("small",label),value||"—");summary.append(pair);
    };
    const ref=node("span",r.branch||rec.branch||"—");
    if(good(r.pr||rec.pr))ref.prepend(external("#"+(r.pr||rec.pr),repo+"/pull/"+(r.pr||rec.pr)),"  ");
    const sha=r.sha||rec.sha;
    add("Branch / PR",ref);
    add("Event",r.event||rec.event);
    add("Elapsed",elapsed(r.duration_s));
    add("Commit",/^[a-f0-9]{40,64}$/i.test(sha)?external(sha,repo+"/commit/"+sha):sha);
    add("Attempt",r.attempt?String(r.attempt):"Unknown");
    add("Ended",time(r.end));
    const caption=node("div",null,"rd-caption");
    box.classList.toggle("rd-failed",isFailure(r.result));
    caption.append(signal(r.result),node("span",data?.source||"Run details unavailable","muted"));
    body.replaceChildren(caption);
    if(r.title && r.title!==r.workflow)body.append(node("p",r.title,"rd-description"));
    body.append(summary);
    if(files.length){
      body.append(node("h3","Run artifacts · "+files.length));
      for(const f of files){
        const file=node("div",null,"rd-file");
        file.append(node("span",f.name),node("small",({archive:"Archive",local:"Local",github:"GitHub"})[f.source]+" · "+(f.bytes/1048576).toFixed(2)+" MiB"));
        body.append(file);
      }
    }
    body.append(node("h3","Jobs · "+jobs.length));
    if(!jobs.length)body.append(node("p","No job details available here. Open the run on GitHub for its full history.","muted"));
    for(const j of jobs.slice().sort((a,b)=>Number(b===chosen)-Number(a===chosen))){
      const job=node("details"), head=node("summary");
      job.open=j===chosen;
      job.classList.toggle("rd-failed",isFailure(j.status));
      const line=node("div",null,"rd-job");
      line.append(signal(j.status),node("b",j.job),node("span",j.runner_display||j.runner||j.pool||"Unassigned","muted"),
        node("span",elapsed(j.duration_s)));
      head.append(line);
      const info=node("div",null,"rd-info");
      info.append(node("span","Wait "+elapsed(j.wait_s)+(j.end?" · Ended "+time(j.end):"")+
        (j.eta&&j.eta!=="-"?" · ETA "+j.eta:"")));
      if(good(j.id))info.append(external("GitHub job ↗",repo+"/actions/runs/"+rec.run+"/job/"+j.id));
      job.append(head,info);
      if(j.steps?.length && j.step && (color(j.status)==="red"||j.status==="in_progress")){
        job.append(node("div",(j.status==="in_progress"?"Running · ":"Failed step · ")+j.step,"rd-focus "+color(j.status)));
      }
      if(j.diagnosis){
        const d=j.diagnosis, note=node("div",null,"rd-note");
        note.append(node("b",d.title),node("p",d.evidence),node("p",d.next));job.append(note);
      }
      if(!j.steps?.length)job.append(node("p",j.step||"No steps recorded","muted"));
      for(const [i,step] of (j.steps||[]).entries()){
        const tr=node("div",null,"rd-step");
        tr.classList.toggle("rd-failed",isFailure(step.conclusion||step.status));
        tr.append(node("span",String(i+1),"muted"),signal(step.conclusion||step.status),node("span",step.name));
        job.append(tr);
      }
      body.append(job);
    }
  }
  async function open(rec,row){
    if(box.open)return;
    box.classList.remove("rd-failed");
    returnTo=row;
    const url="https://github.com/"+rec.repo+"/actions/runs/"+rec.run;
    const bar=node("div",null,"rd-bar"),title=node("h2",rec.workflow||"Workflow run");
    title.id="rdTitle";
    const identity=node("div");
    identity.append(node("small",rec.repo+"  /  Run "+rec.run),title);
    const go=external("GitHub run ↗",url+(rec.attempt?"/attempts/"+rec.attempt:""));
    const close=node("button","×");close.type="button";close.title="Close (Esc)";
    close.setAttribute("aria-label","Close run details");close.onclick=()=>box.close();
    bar.append(identity,go,close);
    const body=node("div",null,"rd-body");body.append(node("p","Loading job details…","muted"));
    box.replaceChildren(bar,body);box.showModal();close.focus();
    const token=pending=new AbortController();
    const timer=setTimeout(()=>token.abort(),20000);
    let data=null;
    try{
      const response=await fetch("/api/run/"+rec.repo+"/"+rec.run+"/"+rec.attempt,{signal:token.signal});
      const d=response.ok?await response.json():null;
      if(d&&d.run.repo===rec.repo&&d.run.id===rec.run&&(!rec.attempt||rec.attempt===d.run.attempt))data=d;
    }catch{}finally{clearTimeout(timer)}
    if(pending!==token||!box.open)return;
    if(data?.run.workflow)title.textContent=data.run.workflow;
    if(good(data?.run.attempt))go.href=url+"/attempts/"+data.run.attempt;
    populate(body,rec,data,rec.files?.()||[]);
    const rr=data?.run||rec;
    if(window.Lens&&rr.attempt&&(rr.end||rec.end))body.prepend(Lens.button({...rr,run:rec.run}));
  }
  box.addEventListener("close",()=>{
    pending?.abort();pending=null;
    if(returnTo?.isConnected)returnTo.focus({preventScroll:true});
    returnTo=null;
  });
  box.addEventListener("click",e=>{
    if(e.target!==box)return;
    const b=box.getBoundingClientRect();
    if(e.clientX<b.left||e.clientX>b.right||e.clientY<b.top||e.clientY>b.bottom)box.close();
  });
  function record(item,files){
    const rec={...item,run:item.run_id??item.run??item.id,jobId:item.run_id?item.id:null,
      attempt:item.attempt??(item.source==="archive"?1:0),files};
    if(!good(rec.run)||!/^[-\w.]+\/[-\w.]+$/.test(rec.repo)||rec.repo.split("/").some(v=>v==="."||v===".."))return;
    return rec;
  }
  function show(item){
    const rec=record(item);
    if(rec)open(rec,document.activeElement);
  }
  function bind(row,item,files){
    const rec=record(item,files);
    if(!rec)return;
    row.dataset.run=rec.run;
    row.tabIndex=0;row.setAttribute("aria-haspopup","dialog");row.setAttribute("aria-keyshortcuts","Enter");
    // Artifact rows and failure buttons already select on a click, so their details need a double-click.
    const selects=files||row.matches("button");
    row.title=(row.title?row.title+"\n":"")+(selects?"Double-click":"Click")+" or press Enter for run details";
    const id=[rec.repo,rec.run,rec.attempt,rec.jobId,rec.source,item.id].join("/");
    row.addEventListener("keydown",e=>{
      if(e.target===row && (e.key==="Enter"||e.key==="i")){e.preventDefault();open(rec,row)}
    });
    row.dataset.row=id;
    if(!selects){
      row.addEventListener("click",e=>{
        const control=e.target.closest("a,input,select,button,label");
        if(!control&&!window.getSelection()?.toString())open(rec,row);
      });
      return;
    }
    // The live table can be replaced between mouse presses. Require matching IDs even then.
    row.addEventListener("click",e=>{
      const control=e.target.closest("a,input,select,button,label");
      if(control&&control!==row){previous=null;return}
      const p=previous;previous={id,x:e.clientX,y:e.clientY,time:e.timeStamp,row};
      if(p?.id===id && e.timeStamp-p.time<500 && Math.abs(p.x-e.clientX)<6 && Math.abs(p.y-e.clientY)<6){
        previous=null;open(rec,row);
      }
    });
    row.addEventListener("dblclick",e=>{
      const control=e.target.closest("a,input,select,button,label");
      if((!control||control===row)&&(!previous||previous.row===row)){previous=null;open(rec,row)}
    });
  }
  return {bind,isFailure,show};
})();
