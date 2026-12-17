import icon from "../media/icon.webp";
import * as vscode from "vscode";

import { Result, Trace, label, source } from "./model";

export function inspector(
  root: vscode.Uri,
  r: Result,
  valid: (file: string) => boolean,
) {
  const p = vscode.window.createWebviewPanel(
    "twinfork",
    "TwinFork · " + (r.head || r.fork || "Replay"),
    vscode.ViewColumn.Beside,
    { enableScripts: true, localResourceRoots: [] },
  );
  const nonce = globalThis.crypto.randomUUID().replaceAll("-", "");
  const events = r.after ?? r.events ?? [];
  const data = {
    left: r.before ?? [],
    right: events,
    labels: events.map(label),
    issues: r.findings ?? [],
    changes: r.changes ?? [],
    base: r.base,
    head: r.head || r.fork || "Replay",
    matched: r.matched,
  };
  let signal!: (n: number) => void;
  const rendered = new Promise<number>((r) => {
    signal = r;
  });
  p.webview.onDidReceiveMessage(async (m) => {
    if (Number.isInteger(m?.rows)) {
      signal(m.rows);
      return;
    }
    if (!Number.isInteger(m?.jump)) return;
    const step = events[m.jump]?.input;
    if (!step) return;
    const path = source(root.path, step.file);
    if (!path) return;
    try {
      if (!valid(path)) return;
      const doc = await vscode.workspace.openTextDocument(root.with({ path }));
      await vscode.window.showTextDocument(doc, {
        viewColumn: vscode.ViewColumn.One,
        selection: doc.lineAt(
          Math.max(0, Math.min(doc.lineCount - 1, step.line - 1)),
        ).range,
      });
    } catch {
      void vscode.window.showWarningMessage(
        "Source unavailable in this workspace.",
      );
    }
  });
  p.webview.html = `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
 <meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}'">
 <style nonce="${nonce}">
 :root{--line:var(--vscode-panel-border);--muted:var(--vscode-descriptionForeground);--accent:var(--vscode-textLink-foreground)}
 *{box-sizing:border-box}body{color:var(--vscode-editor-foreground);background:var(--vscode-editor-background);margin:0;padding:20px;font-family:var(--vscode-font-family)}
 header,.tools,.row{display:flex;align-items:center;gap:10px}header{justify-content:space-between}h1{font-size:21px;letter-spacing:-.5px;font-weight:550;margin:6px 0 12px}
 h2,small{font-size:10px;text-transform:uppercase;letter-spacing:1.25px;color:var(--muted)}h2{margin:16px 0 10px}
 #notice{color:var(--vscode-errorForeground);white-space:pre-wrap;overflow-wrap:anywhere}
 button,input{color:inherit;font:inherit;background:none;padding:7px 10px;border:1px solid var(--line);border-radius:4px;cursor:pointer}
 input{flex:1;min-width:80px;background:var(--vscode-input-background);cursor:text}button:hover,button.active{background:var(--vscode-list-hoverBackground)}button.active{border-color:var(--accent)}
 .row{width:100%;border:0;border-left:2px solid transparent;border-radius:0;text-align:left;font-family:var(--vscode-editor-font-family);padding:9px 6px}
 .row b{width:74px;color:var(--accent);font-weight:500}.row span{flex:1;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.row i{color:var(--muted);font-style:normal;font-size:11px}.row.bad b{color:var(--vscode-errorForeground)}
 #rows{max-height:36vh;overflow:auto;border-block:1px solid var(--line);margin-top:10px}
 .pair{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(240px,100%),1fr));gap:12px}
 article{min-width:0}pre{font-family:var(--vscode-editor-font-family);background:var(--vscode-textCodeBlock-background);padding:12px;line-height:1.55;white-space:pre-wrap;overflow-wrap:anywhere;font-size:12px;border-radius:5px}
 .vscode-light pre{border:1px solid var(--line)}.vscode-dark #meta{color:var(--vscode-descriptionForeground)}
 #meta{padding:4px 0 12px}#stats{color:var(--muted)}#jump{white-space:nowrap}
 </style></head><body><div class="tools"><img src="${icon}" alt="" width="32" height="32"><small>TwinFork / Inspector</small></div><header><h1 id="title"></h1><span id="stats"></span></header>
 <div id="meta"></div><div id="notice"></div>
 <h2>Event timeline</h2><div class="tools"><input id="search" placeholder="Filter events" aria-label="Filter events"><button id="prev" aria-label="Previous event">←</button><button id="next" aria-label="Next event">→</button><button id="jump">Source ↗</button></div>
 <div id="rows"></div><div class="pair" id="detail"></div><details id="changes"><summary>Behavior changes</summary><pre id="summary"></pre></details>
 <script nonce="${nonce}">const d=${JSON.stringify(data).replace(/</g, "\\u003c")},api=acquireVsCodeApi(),$=id=>document.getElementById(id);
 let focus=0;const txt=(tag,text)=>{const el=document.createElement(tag);el.textContent=text;return el};
 $('title').textContent=d.base?d.base+' → '+d.head:d.head;
 $('stats').textContent=d.right.length+' events · '+d.issues.length+' findings';
 $('notice').textContent=d.issues.map(i=>i.code+'   '+i.message).join('\\n');
 $('changes').hidden=!d.changes.length;$('summary').textContent=JSON.stringify(d.changes,null,2);
 function render(){
 $('rows').replaceChildren();let matches=0;
 d.right.forEach((e,i)=>{if(!(e.input.kind+' '+d.labels[i]).toLowerCase().includes($('search').value.toLowerCase()))return;
 const b=document.createElement('button');b.className='row'+(focus===i?' active':'')+(e.error?' bad':'');
 b.append(txt('i','#'+i),txt('b',e.input.kind.toUpperCase()),txt('span',d.labels[i]),txt('i','+'+(e.at_ms-d.right[0].at_ms)+' ms'));b.onclick=()=>select(i);$('rows').append(b);matches++;});
 if(!matches)$('rows').append(txt('p','No matching events'));
 }
 function select(i){focus=Math.min(Math.max(0,i),Math.max(0,d.right.length-1));render();
 const e=d.right[focus];$('detail').replaceChildren();if(!e){$('meta').textContent='No trace events recorded.';return;}
 $('meta').textContent=(d.matched===false?'Replay diverged · ':'')+'Event '+(focus+1)+' of '+d.right.length+(e.input.parent==null?'':' · caused by #'+e.input.parent);
 for(const [title,event] of [...(d.base?[[d.base,d.left[focus]]]:[]),[d.head,e]]){const card=document.createElement('article');card.append(txt('h2',title+' · #'+focus),txt('pre',event?JSON.stringify(event,null,2):'No event at this index'));$('detail').append(card);}
 document.querySelector('.row.active')?.scrollIntoView({block:'nearest'});
 }
 $('search').oninput=render;$('prev').onclick=()=>select(focus-1);$('next').onclick=()=>select(focus+1);$('jump').onclick=()=>api.postMessage({jump:focus});select(0);api.postMessage({rows:document.querySelectorAll("#rows .row").length});
 </script></body></html>`;
  return { panel: p, rendered };
}
