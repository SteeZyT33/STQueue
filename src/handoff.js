"use strict";
// Desktop localhost may have the Clipboard API. HTTP Safari can fall back to a
// selected, read-only report if it cannot write to the clipboard directly.
function handoffControl(report) {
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
  action.onclick = async () => {
    let copied = false;
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(report);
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
      action.focus({preventScroll:true});
    }
    feedback.textContent = copied ? "Copied" : "Select the report and choose Copy.";
  };
  box.append(action,feedback,area);
  return box;
}
