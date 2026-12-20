// Shared evidence views
"use strict";
// Shared by the desktop dashboard and the paired phone. No actions or persistent cache.
window.Lens=(()=>{
 const el=(tag,cls,...children)=>{
   const n=document.createElement(tag);
   if(cls)n.className=cls;
   n.append(...children.filter(c=>c!=null&&c!==false));return n
 };
 const div=(cls,...c)=>el("div",cls,...c),txt=(s,c="")=>el("span",c,s);
 const btn=(name,fn,c="")=>{const n=el("button",c,name);n.type="button";n.onclick=fn;return n};
 const note=s=>div("lx-note",s),mono=s=>txt(s,"lx-mono"),label=s=>div("lx-kicker",s);
 const sha=s=>/^[a-f0-9]{40}$/i.test(s||""),short=s=>sha(s)?s.slice(0,8):"Unknown";
 const fmt=(s,seconds=false)=>s?new Date(1000*s).toLocaleString([],{month:"short",day:"numeric",hour:"2-digit",minute:"2-digit",...(seconds?{second:"2-digit"}:{})}):"Time unavailable";
 const tone=s=>["failure","failed","error","timed_out","denied"].includes(s)?"red":["passed","success","recovered"].includes(s)?"green":"gold";
 const state=s=>txt((s||"unknown").replaceAll("_"," "),"lx-pill lx-"+tone(s));
 const link=(repo,path,name)=>{
   const a=el("a","lx-link",name+" ↗");a.target="_blank";a.rel="noopener noreferrer";
   a.href="https://github.com/"+repo+"/"+path;return a
 };
 const commitLink=(repo,h)=>sha(h)?link(repo,"commit/"+h,short(h)):mono("Unknown SHA");
 const links=(...nodes)=>div("lx-links",...nodes);
 const compare=(repo,a,b,title="Compare changes")=>link(repo,"compare/"+encodeURIComponent(a)+"..."+encodeURIComponent(b),title);
 const box=el("dialog","lx-box"),bar=div("lx-bar"),body=div("lx-body"),stack=[];
 box.id="stq-lens";box.setAttribute("aria-labelledby","lx-title");box.append(bar,body);document.body.append(box);
 let generation=0,reader=async path=>{
   const res=await fetch("/api"+path,{cache:"no-store",signal:AbortSignal.timeout(58000)});
   if(!res.ok)throw Error();return res.json()
 };
 const reset=()=>{generation++;stack.length=0;box.close();bar.replaceChildren();body.replaceChildren()};
 box.addEventListener("close",()=>{if(!box.open)reset()});
 box.addEventListener("cancel",ev=>{if(stack.length){ev.preventDefault();back()}});
 function back(){
   const previous=stack.pop();if(!previous)return reset();
   generation++;bar.replaceChildren(...previous.header);body.replaceChildren(...previous.items);
   body.scrollTop=previous.scroll;previous.focus?.focus({preventScroll:true})
 }
 function page(title,request,render,replace=false){
   const id=++generation;
   if(box.open&&!replace)stack.push({header:[...bar.children],items:[...body.children],scroll:body.scrollTop,focus:document.activeElement});
   const h=el("h2","",title);h.id="lx-title";
   const close=btn("Close",reset);
   bar.replaceChildren(stack.length?btn("‹ Back",back):txt("STQ","lx-brand"),h,close);
   body.replaceChildren(div("lx-loading",title==="Release review"?"Reading releases and deployment records from GitHub…":"Reading evidence…"));body.scrollTop=0;
   if(!box.open)box.showModal();close.focus({preventScroll:true});
   reader(request).then(v=>{
      if(generation!==id||!box.open)return;
      if(v?.error)throw Object.assign(Error(),{reason:v.error});
      body.replaceChildren();render(v)
   }).catch(err=>{
      if(generation!==id||!box.open)return;
      body.replaceChildren(div("lx-callout",err.reason||"Couldn’t read this snapshot. Check the collector connection.",btn("Retry",()=>page(title,request,render,true))))
   })
 }
 function releases(slot,count){
   if(slot>=0||count===1)open("review",Math.max(0,slot));else overview()
 }
 function overview(index=0,replace=false){
   page("Releases","/releases/"+index,d=>{
     if(!d.repos.length){body.append(note("Add a repository on this PC to start reviewing releases."));return}
     const query=el("select");query.setAttribute("aria-label","Jump to repository");query.add(new Option("All repositories",""));
     d.repos.forEach((repo,i)=>query.add(new Option(repo,i)));
     query.onchange=()=>{const value=query.value;query.value="";if(value!=="")open("review",Number(value))};
     body.append(div("lx-subbar",label("Release overview · "+d.repos.length+" repositories"),query));
     const table=div("lx-projects");
     for(const p of d.projects){
       const r=p.release;
       const b=btn("",()=>open("review",d.repos.indexOf(p.repo)),"lx-project");
       const hue=p.kind==="Latest"||p.kind==="Published"?"green":p.kind==="Unavailable"?"red":r?"gold":"blue";
       b.append(el("strong","",p.repo),txt(p.kind,"lx-pill lx-"+hue),mono(r?.tag||"—"),txt(r?.at?fmt(r.at):"","lx-note"),txt("›","lx-green"));
       table.append(b)
     }
     body.append(table);
     const pages=Math.ceil(d.repos.length/d.size);
     if(pages>1){
        const prev=btn("‹ Previous",()=>overview(index-1,true)),next=btn("Next ›",()=>overview(index+1,true));
        prev.disabled=index===0;next.disabled=index+1>=pages;
        body.append(div("lx-subbar",prev,mono((index+1)+" / "+pages),next))
     }
     body.append(note("Choose a repository to inspect its tags, source, deployments and workflows. Checked "+fmt(d.checked,true)+"."))
   },replace)
 }
 function open(kind,slot=0,replace=false){
   const graph=kind==="graph";
   page(graph?"Git graph":"Release review","/"+kind+"/"+slot,d=>{
      const selector=el("select");selector.setAttribute("aria-label","Review repository");
      if(!graph&&d.repos.length>1)selector.add(new Option("All repositories","all"));
      d.repos.forEach((r,i)=>selector.add(new Option(r,i,false,r===d.repo)));
      selector.onchange=()=>selector.value==="all"?(stack.length?back():overview(0,true)):open(kind,Number(selector.value),true);
      body.append(div("lx-subbar",d.repos.length===1?mono(d.repo):selector,
        btn(graph?"Release review →":"Git graph →",()=>open(graph?"review":"graph",slot,true))));
      if(graph)tree(d);else review(d)
   },replace)
 }
 function tools(i,count=1){
   return div("lx-tools",btn("⑂  Git graph",()=>open("graph",Math.max(0,i)),"lx-open"),btn("Release review",()=>releases(i,count),"lx-open"))
 }
 function button(r,title="Investigate →"){
    const id=r.run_id||r.run||r.id;
    return btn(title,()=>page("Investigation","/investigate/"+id+"/"+r.attempt,d=>{
        if(d.run.repo!==r.repo||d.run.id!==id||d.run.attempt!==r.attempt||(sha(r.sha)&&r.sha!==d.run.sha))throw Error();
        timeline(d)
    }),"lx-open lx-investigate")
 }
 function checks(runs){
    const list=div("lx-checks");
    if(!runs.length)list.append(note("No completed runs for this exact SHA in the 24-hour snapshot."));
    const ordered=runs.slice().sort((a,b)=>b.end-a.end);
    let count=0;
    const more=btn("",next);
    function next(){
      more.remove();
      for(const r of ordered.slice(count,count+20)){
         const row=button(r,r.workflow);
         row.append(txt(fmt(r.end)),state(r.outcome==="recovered"?"recovered":r.result||r.outcome));
         list.append(row);count++
      }
      if(count<ordered.length){
        more.textContent="Show more · "+count+" of "+ordered.length;
        list.append(more)
      }
    }
    next();
    return list
 }
 function agent(a){
   return btn("Investigate #"+a.pr,()=>page("Related runs","/catchup",data=>{
     body.append(label(a.id+"  /  #"+a.pr),note("Same repository and PR in the last 24 hours. Select a run to check the evidence."),
       checks(data.runs.filter(r=>r.repo===a.repo&&r.pr===a.pr)))
   }),"lx-open")
 }
 function locate(repo,j){
   return btn("Locate bug →",()=>page("Bug locator","/locate/"+j.id,d=>{
     if(d.repo!==repo||d.job_id!==j.id||j.run_id&&j.run_id!==d.run_id||j.attempt&&j.attempt!==d.attempt||!sha(d.revision))throw Error();
     const source=s=>link(repo,"blob/"+d.revision+"/"+s.path.split("/").map(encodeURIComponent).join("/")+"#L"+s.line,s.path+":"+s.line);
     const top=d.candidates[0];
     const header=div("lx-banner",div("lx-line",label([d.pr?"PR #"+d.pr:"CI",d.failed_tests.length+" failed in this file"].join("  ·  ")),
       link(repo,"actions/runs/"+d.run_id+"/job/"+d.job_id,"Job "+d.job_id)),el("strong","",d.summary));
     if(d.socket_bytes_estimate)header.append(txt("Estimated "+d.socket_bytes_estimate+" bytes for the longest observed socket path","lx-gold"));
     header.append(note(d.next),links(d.base?"Tested merge":"Recorded head",commitLink(repo,d.revision),
       d.base&&"Base",d.base&&commitLink(repo,d.base),d.previous_green&&compare(repo,d.previous_green,d.revision,"From last observed pass")));
     if(d.shared)header.append(note("All traced line changes predate this PR or were already present in its base."));
     if(d.partial)header.append(note("Some line history is unavailable. This ranking is partial."));
     body.append(header);
     const ranks=div("lx-card",label("Likely commits"),note("Ranked by evidence at each line. A last edit alone cannot establish the cause."));
     if(!top)ranks.append(note("No verified commit history for these locations."));
     d.candidates.slice(0,4).forEach((c,i)=>{
       const s=c.site;
       const context=[c.in_base===true?"In base":c.in_base===false?"Outside base":"",
         c.in_green===true?"In last pass":c.in_green===false?"After last pass":""].filter(Boolean).join(" · ");
       ranks.append(div("lx-rank",txt(String(i+1).padStart(2,"0"),"lx-mono "+(i?"lx-note":"lx-green")),
          div("",links(commitLink(repo,c.sha),mono(s.symbol),context&&note(context)),note(s.role),source(s))));
     });
     const trace=div("lx-card",label("Function trace"),note("Traceback frames are observed. Fixtures and possible calls come from source."));
     for(const s of d.trace){
       const row=div("lx-site",div("lx-line",mono(s.symbol),txt(s.role,"lx-note")),links(source(s),s.commit&&commitLink(repo,s.commit)));
       if(top&&s.commit===top.sha)row.classList.add("lx-primary-site");
       trace.append(row);
     }
     const other=el("details","lx-files",el("summary","",d.failed_tests.length+" failed tests in this file"));
     for(const n of d.failed_tests)other.append(div("lx-mono",n));
     ranks.append(other);
     body.append(div("lx-locator",ranks,trace));
   }),"lx-open lx-locate")
 }
 function timeline({run:r,commit:c,agents,failures,head}){
    const repo=r.repo,ref=r.pr?"#"+r.pr:r.branch||"No PR";
    const runURL="actions/runs/"+r.id+"/attempts/"+r.attempt;
    const intro=div("lx-banner",div("lx-line",el("strong","",r.workflow),state(r.result)),
       note([repo,r.branch,"Attempt "+r.attempt].filter(Boolean).join("  ·  ")),
       links(r.pr&&link(repo,"pull/"+r.pr,ref),commitLink(repo,r.sha),link(repo,runURL,"Run "+r.id)));
    body.append(intro);
    if(sha(head)&&sha(r.sha)&&head!==r.sha)body.append(div("lx-callout","PR head has moved to ",commitLink(repo,head),". This view stays on ",mono(short(r.sha)),". ",compare(repo,r.sha,head)));
    const events=[],add=(at,kind,title,details,color="",extra=null)=>events.push({at,kind,title,details,color,extra});
    let edits=0,linksFound=0;
    for(const a of agents)for(const e of a.events){
       const by=a.agent+" · "+a.node+" · same "+a.via;
       if(e.type==="scope"){
          add(e.at,"Access history","Permission change · "+e.kind,by,"gold",
            div("lx-note",...(e.changes||[]).map(x=>div("",x.field+"  "+x.from+" → "+x.to))));
       }else if(e.type==="gate"||e.type==="decision"){
          add(e.at,"Permission record",e.type==="gate"?"Request to "+e.action:"Decision · "+e.state,
            by+" · "+e.target+" · Execution unverified",e.state==="denied"?"red":"gold");
       }else{
          if(e.edit)edits++;if(e.link)linksFound++;
          const paths=(e.paths||[]).concat(e.touches||[]);
          add(e.at,e.type==="tool"?"Recorded tool":"Agent report",e.edit?"File edit":e.action+" "+(e.outcome||""),by,
            e.outcome==="failed"?"red":"blue",div("",paths.length>0&&note(paths.join(" · ")),e.link&&div("lx-gold","Possible link · same path before commit. Authorship unverified.")))
       }
    }
    if(c?.at){
      const files=el("details","lx-files",el("summary","",c.files.length+(c.files.length===1?" visible change":" visible changes")+(c.partial?" · partial list":"")));
      for(const file of c.files)files.append(div("lx-mono",file));
      add(c.at,c.source,"Commit "+short(r.sha),"File changes against the first parent", "green",files);
    }
    if(r.start)add(r.start,"Run duration","Workflow started · "+ref,"Approximate start from recorded duration · "+r.branch,"blue");
    const jobs=failures.map(f=>div("lx-job",link(repo,"actions/runs/"+r.id+"/job/"+f.id,f.job),note([f.step,f.runner_display||f.runner].filter(Boolean).join(" · ")),f.locatable&&locate(repo,{...f,run_id:r.id,attempt:r.attempt})));
    add(r.end,"GitHub Actions",r.workflow+" · "+r.result,ref+" · attempt "+r.attempt+(r.previous?" · previously failed on attempt "+r.previous:""),tone(r.result),div("",...jobs));
    const line=div("lx-timeline"),missing=[];
    if(!agents.length)missing.push("No matching agent activity");else if(!edits)missing.push("No recorded file edit");
    if(!c?.at)missing.push("Commit details unavailable");
    if(missing.length)body.append(note(missing.join(" · ")+"."));
    const more=btn("Show all "+events.length+" events",()=>paint(true));
    function paint(all){
       line.replaceChildren();let count=0;
       for(const [i,e] of events.entries()){
         if(!all&&events.length>9&&i>0&&i<events.length-3&&e.kind==="Recorded tool"&&e.title!=="File edit"&&e.color!=="red"){count++;continue}
         line.append(div("lx-event lx-"+e.color,el("time","",fmt(e.at,true)),div("lx-entry",label(e.kind),el("strong","",e.title),note(e.details),e.extra)))
       }
       more.hidden=!!all||!count;
    }
    events.sort((a,b)=>a.at-b.at);paint(false);
    body.append(div("lx-subbar",label("Timeline · local time"),more),line,
        note("Agent events cover up to 24 hours before completion. A shared PR or branch suggests context only. "+(linksFound?"Matching paths do not identify the author.":"")));
 }
 // Only draw edges over known child → parent hashes. Preserve parallel paths across rows.
 const svg=(tag,attrs)=>{const n=document.createElementNS("http://www.w3.org/2000/svg",tag);for(const [k,v] of Object.entries(attrs))n.setAttribute(k,v);return n};
 const palette=["#40e59a","#62bffc","#ffb660","#c59bff","#4edbd9","#fa8f96"];
 function layout(commits){
    let lanes=[],seq=0,width=1;
    const lane=id=>({id,color:palette[seq++%palette.length]});
    const lines=commits.map(c=>{
       let at=lanes.findIndex(l=>l.id===c.sha);const connected=at>=0;
       if(at<0){at=lanes.length;lanes.push(lane(c.sha))}
       const old=lanes,here=old[at],edge=[];
       lanes=old.filter(l=>l!==here);
       let pos=at;
       c.parents.forEach((id,i)=>{
          if(!lanes.some(l=>l.id===id))lanes.splice(pos++,0,i===0?{id,color:here.color}:lane(id));
          const to=lanes.findIndex(l=>l.id===id);
          edge.push({from:at,to,color:i?lanes[to].color:here.color,id:c.sha});
       });
       old.forEach((l,i)=>{if(i!==at)edge.push({from:i,to:lanes.indexOf(l),color:l.color,id:l.id})});
       width=Math.max(width,old.length,lanes.length);
       return {at,edge,color:here.color,from:connected}
    });
    function draw(row,hash){
       const x=n=>12+17*n,w=x(width-1)+12;
       const icon=svg("svg",{viewBox:"0 0 "+w+" 56",width:w,height:56,"aria-hidden":"true",preserveAspectRatio:"none"});
       const line=(d,col,id)=>icon.append(svg("path",{d,stroke:col,fill:"none","data-node":id,"stroke-width":2,"vector-effect":"non-scaling-stroke"}));
       if(row.from)line("M"+x(row.at)+" -1V28",row.color,hash);
       for(const l of row.edge){
          if(l.from!==row.at)line("M"+x(l.from)+" -1V28",l.color,l.id);
          line("M"+x(l.from)+" 28C"+x(l.from)+" 43 "+x(l.to)+" 40 "+x(l.to)+" 57",l.color,l.id)
       }
       icon.append(svg("circle",{cx:x(row.at),cy:28,r:5,fill:"#0a1517",stroke:row.color,"stroke-width":3}));
       return icon
    }
    return lines.map((l,i)=>draw(l,commits[i].sha))
 }
 function tree(d){
   const {repo,tips,commits,checks:results}=d;
   const upstream=tips.find(t=>t.local&&t.base&&sha(t.base_rev));
   const names=t=>t.branch||"Detached",pr=t=>t.pr||t.number;
   const local=tips.filter(t=>t.local),remote=tips.filter(t=>!t.local);
   const map=new Map(commits.map(c=>[c.sha,c]));
   const header=div("lx-subbar",label(local.length+" checkouts  /  "+remote.length+" open PRs"),note("Local refs · "+fmt(d.checked)));
   const pick=el("select");pick.setAttribute("aria-label","Highlight history of branch");pick.add(new Option("All local lanes",""));
   for(const t of local)if(map.has(t.rev))pick.add(new Option(names(t),t.rev));
   const rail=div("lx-rail"),aside=div("lx-side"),list=div("lx-log"),rows=[];
   const search=el("input");search.type="search";search.placeholder=matchMedia("(max-width:720px)").matches?"Find commit":"Find SHA, PR, branch or subject";search.setAttribute("aria-label","Find SHA, PR, branch or subject");
   const icon=layout(commits);
   let selected=null;
   function select(c,t=null){
      selected=c?.sha||t.rev;
      const assigned=t?[t]:tips.filter(b=>b.rev===selected);
      const controls=links(commitLink(repo,selected));
      if(upstream?.base_rev===selected)controls.append(txt(upstream.base+" · cached","lx-green"));
      else if(upstream&&sha(selected))controls.append(compare(repo,upstream.base_rev,selected,"Compare with "+upstream.base));
      aside.replaceChildren(label(c?"Selected commit":"Remote tip"),el("h3","",c?.subject||names(t)),note(c?fmt(c.at):"Outside the local history window"),controls);
      if(c?.parents.length){
        aside.append(label(c.parents.length>1?"Merge parents":"Parent"),links(...c.parents.map(h=>map.has(h)?btn(short(h)+" ↓",()=>jump(h)):commitLink(repo,h))));
      }
      for(const b of assigned){
        const line=links(txt(names(b),"lx-mono"));
        if(pr(b))line.append(link(repo,"pull/"+pr(b),"#"+pr(b)));
        const stats=b.local?[b.state,(b.edits||0)+" edits",b.behind!=null&&b.behind+" behind",b.ahead!=null&&b.ahead+" ahead"].filter(Boolean).join(" · "):"Open pull request";
        aside.append(div("lx-tip",line,note(stats)));
      }
      aside.append(label("CI · exact commit"),checks(results.filter(r=>r.sha===selected)));
      for(const [b,hash] of rows)b.setAttribute("aria-pressed",String(selected===hash))
   }
   function jump(h){
      const row=rows.find(([,hash])=>hash===h);
      if(!row)return;
      select(map.get(h));row[0].scrollIntoView({block:"nearest"})
   }
   function highlight(){
      const set=new Set(),todo=[pick.value];
      while(todo.length){
         const hash=todo.pop();if(!hash||set.has(hash))continue;
         set.add(hash);todo.push(...(map.get(hash)?.parents||[]));
      }
      for(const [b,h] of rows){
         b.classList.toggle("lx-faint",!!pick.value&&!set.has(h));
         b.querySelectorAll("path").forEach(p=>p.classList.toggle("lx-faint",!!pick.value&&!set.has(p.dataset.node)))
      }
      if(pick.value)jump(pick.value)
   }
   pick.onchange=highlight;
   const hits=txt("","lx-note");let idx=-1;
   const find=next=>{
      const q=search.value.trim().toLowerCase();
      const matches=rows.filter(([b,h])=>q&&(b.textContent+" "+h).toLowerCase().includes(q));
      idx=next?(idx+1)%Math.max(matches.length,1):0;
      hits.textContent=q?(matches.length?(idx+1)+" / "+matches.length:"No matches"):"";
      if(matches.length)jump(matches[idx][1])
   };
   search.oninput=()=>find(false);search.onkeydown=e=>{if(e.key==="Enter")find(true)};
   for(const [i,c] of commits.entries()){
      const assigned=tips.filter(t=>t.rev===c.sha);
      const match=results.filter(r=>r.sha===c.sha),failed=match.filter(r=>r.outcome==="failed");
      const b=btn("",()=>{select(c);if(matchMedia("(max-width:720px)").matches)aside.scrollIntoView({block:"nearest"})},"lx-commit");
      const refs=div("lx-refs",mono(short(c.sha)),...assigned.map(t=>txt((pr(t)?"#"+pr(t)+" ":"")+names(t),"lx-ref")));
      if(upstream?.base_rev===c.sha)refs.append(txt(upstream.base,"lx-ref"));
      if(c.parents.length>1)refs.append(txt("Merge","lx-gold"));
      if(match.length)refs.append(txt(failed.length?failed.length+" failed":match.length+" runs",failed.length?"lx-red":"lx-blue"));
      b.append(icon[i],div("lx-caption",refs,div("lx-subject",c.subject)),el("time","",fmt(c.at)));b.title=c.subject;
      rows.push([b,c.sha]);list.append(b)
   }
   body.append(header);
   if(!d.checked)body.append(note("Waiting for the worktree scan. Reopen this view after the scan to see branch labels and PRs."));
   if(commits.length){
      rail.append(div("lx-filters",pick,search,hits),list);
      body.append(div("lx-split",rail,aside));select(commits[0])
   }else body.append(div("lx-callout","Local history unavailable. Check the clone and its origin on this PC."),aside);
   body.append(note(commits.length+" commits · lines follow recorded parents"+(d.more?" · history continues below this window":"")+(d.partial?" · partial worktree scan":"")));
   const outside=tips.filter(t=>!map.has(t.rev));
   if(outside.length){
     const tray=div("lx-tray",label("Outside the graph  /  "+outside.length));
     for(const t of outside){
        const b=btn((pr(t)?"#"+pr(t)+"  ":"")+names(t),()=>{select(null,t);aside.scrollIntoView({block:"nearest"})});
        b.append(mono(short(t.rev)));tray.append(b)
     }
     body.append(tray)
   }
 }
 function review(d){
   const {repo,head,latest,releases,environments,tags,sources}=d;
   const isPublished=r=>!r.draft&&!r.prerelease&&r.at>0;
   const stable=releases.filter(isPublished),current=latest||stable[0];
   const kind=r=>r.ref?"Git tag":r.draft?"Draft":r.prerelease?"Pre-release":"Published";
   const refLink=r=>r.ref?commitLink(repo,r.sha):link(repo,r.draft?"releases":"releases/tag/"+encodeURIComponent(r.tag),r.draft?"Drafts":"Release notes");
   const product=r=>sources.find(s=>s.series&&s.series===r.series&&s.label)?.label||r.series||"Repository";
   const publishedBySeries=new Map();
   for(const r of stable)if(!publishedBySeries.has(r.series))publishedBySeries.set(r.series,r);
   const refInfo=r=>[r.at&&fmt(r.at),r.assets!=null&&(r.assets===1?"1 asset":r.assets+" assets")].filter(Boolean).join(" · ");
   const hasCatalog=d.catalog||!!latest;
   const sourceCard=div("lx-card",label("Default branch"),div("lx-line",el("h3","",d.default_branch||"Source"),commitLink(repo,head)));
   const pointer=div("lx-card lx-current",label(latest?"Latest on GitHub":current?"Most recent publication":"Published release"));
   if(current){
      pointer.append(el("h3","lx-green",current.tag),note(refInfo(current)),links(refLink(current),sha(current.sha)&&commitLink(repo,current.sha)))
   }else{
      const message=!d.catalog?"Unavailable":!releases.length?"No releases":releases.every(r=>r.draft)?"Drafts only":"No stable release";
      pointer.append(el("h3","",message),note(!d.catalog?"Release history could not be read.":tags.length?"Explore Git tags below.":"No published stable version found."),link(repo,"releases","GitHub releases"))
   }
   for(const src of sources){
      const file=sha(head)?link(repo,"blob/"+head+"/"+src.path.split("/").map(encodeURIComponent).join("/"),src.path):mono(src.path);
      sourceCard.append(div("lx-declaration",mono([src.label,src.version].filter(Boolean).join(" ")),file));
   }
   if(!sources.length)sourceCard.append(note(head?"No source version detected.":"Default branch revision unavailable."));
   if(d.mapping_warning)sourceCard.append(txt("Check local release source settings.","lx-gold"));
   const delta=d.comparison;
   if(current&&sha(head)){
      const relative=delta?.base===current.sha&&!!delta?.base?
         [delta.ahead&&delta.ahead+" ahead",delta.behind&&delta.behind+" behind"].filter(Boolean).join(" · ")||"Matches tag commit":"";
      sourceCard.append(links(relative&&txt(relative,delta.ahead||delta.behind?"lx-gold":"lx-green"),
          current.sha!==head&&compare(repo,current.sha||current.tag,head,"Compare with release")))
   }
   const deploymentsOnly=!current&&!releases.length&&!tags.length&&environments.length&&d.catalog;
   if(deploymentsOnly){
     pointer.replaceChildren(label("Deployments"),el("h3","",environments.length+(environments.length===1?" environment":" environments")));
     for(const e of environments)pointer.append(div("lx-line",txt(e.env),state(e.state),sha(e.sha)?commitLink(repo,e.sha):note("No revision")));
     pointer.append(links(txt("No releases","lx-note"),link(repo,"releases","GitHub releases")));
   }
   body.append(div("lx-pair",pointer,sourceCard));
   const tagOnly=tags.filter(t=>!releases.some(r=>!r.draft&&r.tag===t.tag)).map(t=>({...t,ref:true}));
   const selector=el("select");selector.setAttribute("aria-label","Choose a release to review");
   const detail=div("lx-tip");
   const groupBar=div("lx-groups");
   const candidates=[...releases,...tagOnly];
   const options=div("lx-catalog",selector,detail);
   const history=div("lx-subbar",label("Release history"),links(link(repo,"releases","All releases"),link(repo,"tags","Tags")));
   if(!deploymentsOnly)body.append(history);
   const showRuns=(h,heading)=>{
      const runs=sha(h)?d.checks.filter(r=>r.sha===h):[];
      const failed=runs.filter(r=>r.outcome==="failed").length;
      const result=runs.length?runs.length+" completed · "+failed+" failed":"No completed runs for this revision in 24h";
      return el("details","lx-source",el("summary","",label(heading),txt(result,failed?"lx-red":"lx-note")),checks(runs))
   };
   if(candidates.length){
      const categories=new Map();
      for(const r of releases){
         const title=product(r);
         if(!categories.has(title))categories.set(title,[]);
         categories.get(title).push(r)
      }
      const addGroup=(name,items)=>{
         const group=el("optgroup");group.label=name;
         for(const r of items)group.append(new Option(r.tag+" · "+kind(r),String(candidates.indexOf(r))));
         selector.append(group)
      };
      for(const [title,items] of categories)addGroup(title,items);
      if(tagOnly.length)addGroup("Git tags",tagOnly);
      function choose(r){
         selector.value=String(candidates.indexOf(r));
         const previous=r.at?stable.find(p=>p.series===r.series&&p.at<r.at):null;
         const actions=links(refLink(r));
         if(!r.ref&&sha(r.sha))actions.append(commitLink(repo,r.sha));
         if(!r.draft&&sha(head)&&r.sha!==head)actions.append(compare(repo,r.sha||r.tag,head,"Compare with branch"));
         if(previous)actions.append(compare(repo,previous.sha||previous.tag,r.sha||r.tag,"Since "+previous.tag));
         const title=r.ref?"Git tag · publication unconfirmed":[r.name,refInfo(r)].filter(Boolean).join(" · ");
         detail.replaceChildren(note(title||kind(r)),actions);
         for(const b of groupBar.children)b.setAttribute("aria-pressed",String(b.dataset.group===r.series&&!r.ref));
         const existing=options.querySelector(".lx-source");if(existing)existing.remove();
         if(sha(r.sha))options.append(showRuns(r.sha,"Tag CI"))
      }
      selector.onchange=()=>choose(candidates[Number(selector.value)]);
      if(publishedBySeries.size>1){
         for(const r of publishedBySeries.values()){
            const b=btn(r.tag,()=>choose(r));b.dataset.group=r.series;b.title="Most recent publication · "+product(r);groupBar.append(b)
         }
         body.append(groupBar)
      }
      body.append(options);
      choose(releases.find(r=>r.id===current?.id)||releases[0]||tagOnly[0])
   }else if(d.refs&&d.catalog&&!deploymentsOnly)body.append(note("No releases or tags yet. Review source and workflow history below."));
   if(!d.refs||!d.catalog)body.append(note([!d.refs&&"Tag references unavailable.",!d.catalog&&"Release history unavailable."].filter(Boolean).join(" ")));
   if(sha(head))body.append(showRuns(head,"Default branch CI"));
   body.append(div("lx-subbar",label("Deployments"),link(repo,"deployments","GitHub environments")));
   const env=div("lx-envs");
   for(const record of environments){
      const {env:name,sha:h,state:status,at,created,success}=record;
      const matched=tags.filter(t=>t.sha===h);
      const recent=div("lx-deploy",
        div("lx-env",el("strong","",name),note((at?"Status ":"Created ")+fmt(at||created))),
        state(status),commitLink(repo,h),!sha(head)?null:h===head?txt("Same as source",status==="success"?"lx-green":"lx-note"):compare(repo,h,head));
      env.append(recent);
      if(matched.length)recent.append(div("lx-last lx-blue","Tags at this commit · "+matched.map(t=>t.tag).join(", ")));
      if(status!=="success")recent.append(div("lx-last",success?links(txt("Earlier success"),commitLink(repo,success.sha),txt(fmt(success.at)),success.sha!==h&&compare(repo,success.sha,h)):note("No earlier success confirmed in the sampled attempts.")));
      const runs=d.checks.filter(r=>r.sha===h);
      if(runs.length){
         const failed=runs.filter(r=>r.outcome==="failed").length;
         recent.append(el("details","lx-last",el("summary","",runs.length+(runs.length===1?" CI run":" CI runs")+" for this commit",failed?txt(" · "+failed+" failed","lx-red"):null),checks(runs)))
      }
   }
   if(environments.length)body.append(env,note("Latest GitHub record per environment. Runtime version unverified."+(d.partial?" Up to 50 records and five environments shown.":"")));
   else body.append(note(d.deployments?"No recent GitHub deployments recorded.":"Deployment history unavailable."));
   body.append(div("lx-subbar",label("Release & deployment workflows"),link(repo,"actions","All workflows")));
   if(d.workflows.length)body.append(div("lx-workflows",...d.workflows.map(w=>link(repo,"actions/workflows/"+encodeURIComponent(w.file),w.name))));
   else body.append(note(d.actions?"No matching active workflows found by name or filename.":"Workflow list unavailable."));
   body.append(div("lx-subbar",note("Read only · "+fmt(d.checked,true)+" · cached 3 min · CI covers 24 hours"+(d.truncated?" · limited to 50 releases, 100 tags and 100 workflows":"")),btn("Reload",()=>open("review",d.repos.indexOf(repo),true))))
 }
 if(location.pathname==="/worktrees"){
    const deeplink=()=>{
      const m=/^#(graph|review)\/(\d+)$/.exec(location.hash);
      if(m)open(m[1],Number(m[2]),true);
    };
    addEventListener("hashchange",deeplink);deeplink()
 }
 return {open,releases,tools,button,locate,agent,reset,mobile:load=>{reader=load}}
})();
