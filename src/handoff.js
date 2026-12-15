"use strict";
// Desktop localhost may have the Clipboard API. HTTP Safari can fall back to a
// selected, read-only report if it cannot write to the clipboard directly.
// Use identifiers and fixed diagnostic labels. Never forward the private clipboard
// report, quoted PR text, branches, runner names, logs, local paths or thread links.
function prDraft(item){
  if(!item||!Number.isSafeInteger(item.pr)||item.pr<=0||!/^[a-f0-9]{40}$/i.test(item.sha)
    ||!/^[-\w.]+\/[-\w.]+$/.test(item.repo)||item.repo.split("/").some(s=>s==="."||s===".."))return null;
  const {repo,pr,sha,author}=item;
  const id=n=>Number.isSafeInteger(n)&&n>0;
  const link="https://github.com/"+repo;
  const lines=["STQueue · PR #"+pr+" · "+sha.slice(0,8)];
  const run=item.run_id||item.runs?.[0]?.run_id;
  if(id(run)){
    const jobInfo=item.jobs?.length===1?item.jobs[0]:null;
    const label=jobInfo?.diagnosis||item.diagnosis?.title;
    const confidence=jobInfo?.confidence||item.diagnosis?.confidence;
    const known=["Disk space exhausted","Windows privilege missing","Docker unavailable","Runner disconnected",
      "PowerShell policy","Execution limit reached","Compiler error","Pytest failure","Integration access denied"];
    if(known.includes(label)&&["High","Medium"].includes(confidence)){
      lines[0]+=" · "+label+" ("+confidence.toLowerCase()+" confidence)";
    }
    lines.push(item.intent==="action"?"Please check the action requested by GitHub for this run.":
      "Please investigate the failed checks on this revision and report the cause and any fix.");
    const job=item.jobs?.length===1?item.jobs[0].id:item.diagnosis?item.id:null;
    lines.push(link+"/actions/runs/"+run+(id(job)?"/job/"+job:""));
  }else if(id(item.peer)){
    lines.push("Please review the interaction with PR #"+item.peer+" and coordinate any changes before merging.");
  }else if(item.kind==="blocked"){
    lines.push("Please check what is blocking this PR and confirm the next step.");
  }else{
    lines.push("Please review this revision and report any remaining work.");
  }
  return {repo,pr,sha,author,message:lines.join("\n\n")};
}
function handoffControl(report,item) {
  const box = document.createElement("div");
  box.className = "handoff";
  const action = document.createElement("button");
  action.type = "button";
  action.textContent = "Copy for agent";
  const area = document.createElement("textarea");
  area.setAttribute("aria-label", "Agent handoff");
  area.readOnly = true;
  area.hidden = true;
  area.value = report;
  const feedback = document.createElement("span");
  feedback.setAttribute("role","status");
  const copy = async (text,button,success) => {
    area.value=text;
    let copied = false;
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
        copied = true;
      }
    } catch {}
    if (!copied) {
      area.hidden = false;
      area.focus();
      area.select();
      area.setSelectionRange(0,area.value.length);
      try { copied = document.execCommand("copy"); } catch {}
    }
    if (copied) {
      area.hidden = true;
      button.focus({preventScroll:true});
    }
    feedback.textContent = copied ? success : "Select the report and choose Copy.";
  };
  action.onclick=()=>copy(report,action,"Copied");
  box.append(action);
  const draft=prDraft(item);
  if(draft){
    if(window.PrHandoff)box.append(PrHandoff.button(draft));
    else{
      // The paired viewer has no GitHub write endpoint. Use the existing PR link.
      const b=document.createElement("button");
      b.type="button";b.textContent="Copy PR draft";
      b.onclick=()=>copy(draft.message,b,"Draft copied. Open the PR to review and post on GitHub.");
      box.append(b);
    }
  }
  box.append(feedback,area);
  return box;
}
