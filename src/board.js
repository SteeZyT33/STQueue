"use strict";
// The opening screen: one verdict, ranked problems and the evidence for the selected one.
// It reads the same snapshot as the Inbox and never fills a gap with an all-clear.
window.Board=(()=>{
  const LIMIT=5,BLOCKS=24;
  const now=()=>Math.floor(Date.now()/1000);
  const qty=(n,name)=>n+" "+name+(n===1?"":"s");
  const list=xs=>xs.length<2?xs.join(""):xs.slice(0,-1).join(", ")+" and "+xs.at(-1);
  const uniq=xs=>[...new Set(xs.filter(Boolean))];
  const sentence=s=>s?(/[.!?]$/.test(s)?s:s+"."):"";
  const upper=s=>s?s[0].toUpperCase()+s.slice(1):"";
  const age=t=>{const s=Math.max(0,now()-t);return !t?"":s<60?s+"s":s<3600?Math.floor(s/60)+"m":s<86400?Math.floor(s/3600)+"h":Math.floor(s/86400)+"d"};
  const short=repo=>repo.split("/").pop();
  const passed=r=>["success","passed","recovered"].includes(r.outcome||r.result);
  const failed=r=>r.outcome?r.outcome==="failed":runInspector.isFailure(r.result);
  let args=null,offline=false,picked="",history=null,loading=false,retryAt=0,painted={},reply="";

  function h(tag,cls,...kids){
    const e=document.createElement(tag);
    if(cls)e.className=cls;
    for(const k of kids)if(k!=null&&k!==false&&k!=="")e.append(k);
    return e;
  }
  function button(cls,key,action,...kids){
    const b=h("button",cls,...kids);
    b.type="button";b.dataset.key=key;b.onclick=action;return b;
  }
  function link(text,url,cls){
    if(!/^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\//.test(url||""))return document.createTextNode(text);
    const a=h("a",cls,text);a.href=url;a.target="_blank";a.rel="noopener noreferrer";return a;
  }
  const bar=(title,note)=>h("div","bd-bar",h("h2","",title),h("span","",note));

  const jobs=i=>i.jobs||i.runs?.flatMap(r=>r.jobs)||[];
  const testOf=i=>jobs(i).find(j=>j.lead?.test)?.lead.test||"";
  const base=(s,repo)=>s.artifacts?.inventories?.find(v=>v.repo===repo)?.default_branch||"main";
  const isBase=(s,i)=>!i.pr&&!!i.run_id&&i.branch===base(s,i.repo);
  const refs=rows=>uniq([...rows].sort((a,b)=>(a.pr||0)-(b.pr||0)).map(i=>i.pr?"#"+i.pr:i.branch||i.runner_display||i.runner));

  // Focus groups shared disk errors. Its mixed failure group is split here, so that
  // only runs that name the same test are presented as one problem.
  function problems(s,items){
    const out=[];
    for(const g of Focus.groups(items)){
      if(g.type!=="failure"){out.push({key:g.key,type:g.type,rows:g.rows});continue}
      const tests=new Map();
      for(const i of g.rows){
        const test=testOf(i),key=test?"test:"+i.repo+"/"+test:"item:"+i.id;
        if(!tests.has(key))tests.set(key,{key,type:"failure",test,rows:[]});
        tests.get(key).rows.push(i);
      }
      out.push(...tests.values());
    }
    return out.map(p=>describe(s,p)).sort((a,b)=>a.rank-b.rank||b.rows.length-a.rows.length||b.since-a.since);
  }
  function describe(s,p){
    const first=p.rows[0],where=refs(p.rows),prs=uniq(p.rows.map(i=>i.pr)).length;
    const host=["Host","Runner"].includes(first.source),disk=p.type?.startsWith("disk-");
    const ci=p.type==="failure"||disk,onBase=p.rows.some(i=>isBase(s,i));
    const cause=jobs(first).find(j=>j.diagnosis&&j.diagnosis!=="Inconclusive")?.diagnosis;
    p.ci=ci;p.host=host;p.since=Math.max(...p.rows.map(i=>i.since||0));
    p.where=[args.multi&&first.repo,where.length>4?where.slice(0,3).join(", ")+" and "+(where.length-3)+" more":list(where)].filter(Boolean).join(" ");
    p.rank=["approval","action","input","reported"].includes(first.intent)?0:onBase?1:ci?2:host?3:first.kind==="decision"?4:5;
    p.code=p.test?"TEST":disk?"DISK":ci?"FAIL":host?"HOST":first.kind==="blocked"?"MERGE":first.source==="Agent access"||first.intent?"AGENT":"REVIEW";
    p.title=p.test?p.test.split("::").pop():disk?"No space left on device":first.title;
    const scope=onBase?" on "+base(s,first.repo):prs?" on "+qty(prs,"PR"):"";
    p.verdict=p.test?(p.rows.length>1?"The same test failed"+scope+".":"This test failed"+(where[0]?" on "+where[0]:"")+"."):
      p.type==="disk-hosted"?"Not your PC. GitHub’s runner ran out of disk space.":
      p.type==="disk-self"?"A self-hosted runner ran out of disk space.":
      disk?"The runner ran out of disk space.":
      ci?(cause?sentence(cause):"STQ could not identify the cause."):
      first.intent==="approval"?"An agent is waiting for your approval.":sentence(first.title);
    p.start=p.test?p.title+" fails on "+list(where)+".":disk?"Disk space ran out on "+list(where)+".":
      sentence(first.title+(where.length?" · "+list(where):""));
    return p;
  }

  // The latest pass or failure of each workflow on the default branch.
  // Cancelled runs say nothing about the code, and no result is reported as unknown.
  function baseline(s,repos){
    const latest=new Map();
    for(const r of [...(s.runs||[]),...(history?.runs||[])]){
      if(r.pr||r.event==="pull_request"||r.branch!==base(s,r.repo)||!(passed(r)||failed(r)))continue;
      const key=r.repo+"/"+r.workflow;
      if(!latest.has(key)||latest.get(key).end<r.end)latest.set(key,r);
    }
    const rows=[...latest.values()].filter(r=>repos.includes(r.repo));
    const red=uniq(rows.filter(failed).map(r=>r.repo));
    const unknown=repos.filter(r=>!rows.some(v=>v.repo===r));
    const names=uniq(repos.map(r=>base(s,r))),name=names.length===1?upper(names[0]):"Main";
    return {red,unknown,name,
      text:red.length?name+" is red"+(repos.length>1?" in "+list(red.map(short)):"")+".":
        rows.length?name+" is green"+(unknown.length?" in "+list(repos.filter(r=>!unknown.includes(r)).map(short)):"")+".":""};
  }
  function load(rev){
    if(!rev||loading||rev===history?.revision||now()<retryAt)return;
    loading=true;
    fetch("/api/catchup",{cache:"no-store",signal:AbortSignal.timeout(6000)})
      .then(r=>{if(!r.ok)throw Error();return r.json()})
      .then(v=>{if(!Array.isArray(v.runs))throw Error();history=v})
      .catch(()=>{retryAt=now()+9})
      .finally(()=>{loading=false;draw()});
  }

  // Replace a pane only when its content changed, so focus and selected text survive polling.
  function paint(name,node){
    const slot=args.target.querySelector("[data-pane="+name+"]"),html=node?node.outerHTML:"";
    slot.hidden=!node;
    if(painted[name]===html)return;
    painted[name]=html;
    const key=slot.contains(document.activeElement)?document.activeElement.dataset.key:"";
    slot.replaceChildren(...(node?[node]:[]));
    if(key)[...slot.querySelectorAll("[data-key]")].find(e=>e.dataset.key===key)?.focus({preventScroll:true});
  }
  function frame(target){
    if(target.querySelector(".bd"))return;
    painted={};
    const pane=(name,tag="div")=>{const e=h(tag,"bd-"+name);e.dataset.pane=name;return e};
    const input=h("input");
    input.setAttribute("aria-label","Find a problem or open a page");
    input.placeholder="Type a PR number, a test or a page";input.spellcheck=false;input.autocomplete="off";
    const out=h("output","",reply);
    const form=h("form","bd-prompt",h("span","","stq>"),input,out);
    form.onsubmit=e=>{e.preventDefault();command(input.value);out.textContent=reply;if(!reply)input.value=""};
    target.replaceChildren(h("div","bd",form,pane("verdict"),pane("clear"),
      h("div","bd-main",pane("needs","section"),pane("why","section")),
      h("div","bd-strip",pane("running","section"),pane("host","section"),pane("day","section"))));
  }
  function command(text){
    const q=text.trim().toLowerCase().replace(/^why\s+/,"");
    reply="";
    if(!q||!args)return;
    const page={inbox:()=>args.inbox(""),live:args.live,details:args.details,runners:args.manage}[q];
    if(page){page();return}
    const all=problems(args.s,Attention.openItems(args.s.attention,args.repo)),number=q.replace(/^#/,"");
    const hit=all.find(p=>p.rows.some(i=>String(i.pr)===number))||(/^\d+$/.test(q)?all[q-1]:all.find(p=>(p.title+" "+p.where).toLowerCase().includes(q)));
    if(hit)pick(hit.key);else reply="No open problem matches “"+text.trim()+"”.";
  }
  function pick(key){
    picked=key;draw();
    if(matchMedia("(max-width:900px)").matches)args.target.querySelector("[data-pane=why]").scrollIntoView({block:"start"});
  }

  function needs(all){
    const rows=all.map((p,n)=>{
      const b=button("bd-row",p.key,()=>pick(p.key),h("span","bd-n",String(n+1)),h("span","bd-chip",p.code),
        h("span","bd-what",h("b","",p.title),h("span","",p.where)),h("span","bd-age",age(p.since)));
      b.setAttribute("aria-pressed",String(p.key===picked));return b;
    });
    return h("div","",bar("Needs you",String(all.length)),...rows,
      !rows.length&&h("p","bd-quiet","No open items in this snapshot."));
  }
  function why(p){
    const first=p.rows[0],every=p.rows.flatMap(i=>jobs(i).map(j=>({...j,item:i})));
    const js=p.test?every.filter(j=>j.lead?.test===p.test):every,rest=every.length-js.length;
    const lead=js[0],green=lead?.lead?.previous_green;
    const proof=h("div","bd-proof");
    if(js.length){
      for(const j of js.slice(0,LIMIT))proof.append(h("div","bd-job",link(j.name,j.url),
        h("span","",[j.item.pr?"#"+j.item.pr:j.item.branch,j.step,j.runner_display||j.runner].filter(Boolean).join(", "))));
      if(js.length>LIMIT)proof.append(h("div","bd-job",h("span","",js.length-LIMIT+" more failed jobs in the Inbox")));
      if(rest)proof.append(h("div","bd-job",h("span","",qty(rest,"other job")+" failed in the same "+(p.rows.length>1?"runs":"run"))));
    }
    for(const text of uniq(p.rows.map(i=>i.evidence)).slice(0,3))proof.append(h("p","",text));
    const signals=uniq(js.flatMap(j=>j.lead?.signals||[]));
    if(signals.length)proof.append(h("p","",upper(signals.join(", "))+"."));

    const facts=h("dl","");
    const fact=(name,...value)=>{if(value.some(Boolean))facts.append(h("dt","",name),h("dd","",...value))};
    const prs=[...new Map(p.rows.filter(i=>i.pr).map(i=>[i.pr,i])).values()].sort((a,b)=>a.pr-b.pr);
    fact("Pull requests",...prs.slice(0,8).flatMap((i,n)=>[n?", ":"",link("#"+i.pr,i.pr_url)]),prs.length>8&&" and "+(prs.length-8)+" more");
    if(p.ci)fact("Last passed",green?link("Run #"+green.run_id,"https://github.com/"+first.repo+"/actions/runs/"+green.run_id):"No earlier pass recorded",
      green?.same_commit&&" on this same commit, so it may be flaky");
    fact("Next step",first.next);
    if(p.ci)fact("Certainty",lead?.confidence||"Low");
    fact("Working on it",list(uniq(p.rows.flatMap(i=>i.runs||[i]).map(i=>i.investigation?.owner?.agent))));

    const actions=h("div","bd-actions");
    if(p.ci)actions.append(handoffControl(p.rows.map(Attention.report).join("\n\n"),p.rows.length===1?first:null));
    else actions.append(button("bd-hot","inbox",()=>args.inbox(first.id),"Open in Inbox"));
    if(lead?.url)actions.append(link("Open job",lead.url,"bd-btn"));
    if(lead?.lead?.test&&window.Lens?.locate)actions.append(Lens.locate(first.repo,lead));
    if(p.host)actions.append(button("","manage",args.manage,"Manage runners"));
    if(p.ci)actions.append(button("","inbox",()=>args.inbox(first.id),"Open in Inbox"));
    actions.append(button("","snooze",()=>{for(const i of p.rows)Attention.snooze(i.id,true);draw()},"Snooze 1h"));
    return h("div","",bar(p.title,p.where),h("div","bd-body",h("h3","",p.verdict),proof,facts,actions));
  }
  function running(s,q,stale){
    const box=h("div","",bar("Running",stale?"Last seen":q.running+" running, "+q.queued+" waiting"));
    const rows=[...q.active,...q.waiting];
    for(const j of rows.slice(0,LIMIT)){
      const wait=j.status!=="in_progress",late=j.progress==="late",eta=j.eta&&j.eta!=="-"?j.eta:"";
      const time=wait?"waiting "+age(now()-j.wait_s):eta?(eta.startsWith("+")?eta.slice(1)+" over":eta+" left"):age(now()-j.duration_s)+" so far";
      const b=button("bd-run"+(late?" late":""),"job-"+j.repo+"/"+j.id,()=>runInspector.show(j),
        h("b","",j.job+(j.pr?", #"+j.pr:j.branch?", "+j.branch:"")),h("span","",time));
      if(!wait){const p=h("progress");p.max=100;p.value=j.percent||0;p.setAttribute("aria-label","Estimated progress");b.append(p)}
      b.append(h("small","",[args.multi&&short(j.repo),wait?"Needs "+j.pool:Focus.runnerLabel(j,s.runners)].filter(Boolean).join(", ")));
      box.append(b);
    }
    const total=q.running+q.queued;
    if(!total)box.append(h("p","bd-quiet",stale?"Waiting for fresh data.":"No active jobs."));
    else if(total>Math.min(LIMIT,rows.length))box.append(button("bd-more","live",args.live,"See all "+total+" on the Live board"));
    return box;
  }
  function host(s,q,stale){
    const c=s.current,k=s.capacity||{},meters=h("div","bd-meters");
    for(const [name,v] of [["CPU",c.cpu_pct],["Memory",c.ram_used_pct],["Disk active",c.disk_busy_pct]]){
      const p=h("progress");p.max=100;p.value=v||0;p.setAttribute("aria-label",name);
      meters.append(h("span","",name),p,h("b","",v==null?"No data":v+"%"));
    }
    const off=q.runners.filter(r=>!r.online);
    return h("div","",bar("This PC",c.disk_free_gib==null?"":c.disk_free_gib+" GiB free"),
      h("div","bd-body",meters,
        h("p","",q.runners.length?q.runners.length-off.length+" of "+qty(q.runners.length,"runner")+" online."+(off.length?" Offline: "+list(off.slice(0,3).map(r=>r.display||r.name))+(off.length>3?" and "+(off.length-3)+" more":"")+".":""):"No self-hosted runners in this view."),
        k.reason&&h("p","",stale?"Capacity is unknown until data is fresh.":sentence(k.reason))));
  }
  function day(repos){
    const box=h("div","",bar("Last 24 hours","One block per run, x failed")),body=h("div","bd-body");
    if(!history)body.append(h("p","","Loading run history."));
    else for(const repo of repos){
      const runs=history.runs.filter(r=>r.repo===repo&&r.end>now()-86400).sort((a,b)=>a.end-b.end);
      const good=runs.filter(passed).length,bad=runs.filter(failed).length,other=runs.length-good-bad;
      const note=runs.length?[good+" passed",bad&&bad+" failed",other&&other+" other"].filter(Boolean).join(", "):"No finished runs";
      const tape=h("div","bd-tape");
      tape.setAttribute("role","img");tape.setAttribute("aria-label",repo+": "+note);
      for(const r of runs.slice(-BLOCKS)){
        const b=h("i",failed(r)?"bad":passed(r)?"good":"",failed(r)?"x":"");
        b.title=[r.workflow,r.pr?"#"+r.pr:r.branch,r.result].join(", ");tape.append(b);
      }
      body.append(h("div","",h("div","bd-line",h("b","",repo),h("span","",note)),runs.length&&tape));
    }
    box.append(body);return box;
  }
  function verdict(title,sub,later){
    return h("div","",h("h1","",title),h("p","",sub,later>0&&" ",later>0&&button("bd-link","later",()=>args.inbox(""),later+" snoozed")));
  }
  function clear(s,q,repos,main,notes){
    const gaps=notes.length||main.unknown.length;
    const facts=h("dl",""),fact=(name,value)=>facts.append(h("dt","",name),h("dd","",value));
    fact(main.name+" branch",main.unknown.length?"No result in the last 24 hours for "+list(main.unknown.map(short)):repos.length>1?"Latest runs passed in all "+repos.length+" repositories":"Latest runs passed");
    fact("Problems","No failed runs, offline runners or requests are open");
    fact("Runners",q.runners.length?q.runners.length+" of "+q.runners.length+" online":"None registered");
    fact("Queue",q.queued?q.queued+" waiting":"Nothing waiting");
    for(const note of notes)fact("Not covered",note);
    return h("div","",h("h1",gaps?"":"bd-glow",gaps?"No alarms.":"Go build."),
      h("p","","Nothing STQ checked is failing or waiting for you."+(gaps?" It could not check everything.":"")),h("h2","","What STQ checked"),facts);
  }

  function draw(){
    if(!args||args.target.hidden)return;
    const {target,s,repo}=args,repos=s.repos.filter(r=>!repo||r===repo),d=s.attention;
    frame(target);
    const stale=!!(offline||!d||d.stale||s.current.stale||s.error||!s.github_at||now()-s.current.time>30);
    if(!s.repos.length||!s.github_at){
      const empty=!s.repos.length;
      for(const name of ["clear","needs","why","running","host","day"])paint(name,null);
      const box=verdict(empty?"Add a repository to start.":"Reading GitHub.",empty?"STQ is not watching anything yet, so it has nothing to report.":"The first scan can take a minute.");
      if(empty)box.append(button("bd-hot","add",args.add,"Add a repository"));
      paint("verdict",box);return;
    }
    const all=problems(s,Attention.openItems(d,repo)),main=baseline(s,repos),q=Focus.queue(s,repo);
    const later=Attention.count(d,repo).later,notes=Attention.notesFor(d,repo);
    if(!s.agent_counts)notes.push("Agent alerts are unavailable.");
    const done=!stale&&!all.length&&!later&&!main.red.length&&!!history&&q.runners.every(r=>r.online);
    if(!all.some(p=>p.key===picked))picked=all[0]?.key||"";
    if(done)paint("verdict",null);
    else{
      const count=all.length?(all.length===1?"One problem needs":all.length+" problems need")+" you.":later?"Nothing new needs you.":"";
      const gap=main.unknown.length&&!main.red.length?" No "+main.name.toLowerCase()+" result in the last 24 hours for "+list(main.unknown.map(short))+".":"";
      paint("verdict",stale?verdict(offline?"STQ is disconnected.":"This data is out of date.",
          "Showing the last snapshot, from "+(age(s.current.time)||"an unknown time")+" ago."+(offline?" Keep STQ running to resume updates.":""),later):
        verdict([main.text,count].filter(Boolean).join(" ")||"Checking the latest runs.",
          (all.length?"Start here: "+all[0].start:"")+gap,later));
    }
    paint("clear",done?clear(s,q,repos,main,notes):null);
    paint("needs",done?null:needs(all));
    const chosen=all.find(p=>p.key===picked);
    paint("why",chosen?why(chosen):null);
    paint("running",running(s,q,stale));
    paint("host",host(s,q,stale));
    paint("day",day(repos));
  }
  function mount(target,s,opt){
    offline=false;args={...opt,target,s,multi:!opt.repo&&s.repos.length>1};
    load(s.catchup_rev);draw();
  }
  function disconnected(){offline=true;draw()}
  return {mount,disconnected};
})();
