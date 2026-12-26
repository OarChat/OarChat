//! Embeddable 1-line Live Support website widget (`/widget.js`, `/support-widget/frame`,
//! `/support-widget/frame.js`) implementing Quiet Precision v5.0:
//! - Compact async Shadow DOM launcher loader (`widget.js`), zero host CSS pollution,
//!   safe `<head>` `DOMContentLoaded` mounting, and `host.style.setProperty` variable sync
//! - Strict `postMessage` origin & `e.source` locking + sandboxed Iframe (`/support-widget/frame`)
//!   with `Referrer-Policy: same-origin` and fail-closed CSP (zero inline JS)
//! - Incremental DOM updates preserving active inputs, pre-chat drafts, and CJK IME composition
//! - `Sec-WebSocket-Protocol` visitor token delivery (zero token in WS/download URLs),
//!   authenticated Blob attachment previews/downloads, multi-account `identify()` / `reset()`
//!   isolation, jittered WS reconnect + `online` recovery, bilingual error mapping, and SPA trail.

use crate::state::AppState;
use crate::support::{load_public_site_config, normalize_allowed_domain};
use axum::http::{
    HeaderMap, HeaderValue, StatusCode,
    header::{
        ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
        ACCESS_CONTROL_EXPOSE_HEADERS, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
        REFERRER_POLICY, VARY, X_CONTENT_TYPE_OPTIONS,
    },
};
use axum::response::{IntoResponse, Response};

/// Lightweight async loader script embedded on external websites via:
/// `<script async src="https://chat.yourcompany.com/widget.js" data-oarchat-key="..."></script>`
pub const WIDGET_LOADER_JS: &str = r##"(function(){
if(window.__OarChatSupportLoaded)return;window.__OarChatSupportLoaded=true;
var s=document.currentScript||document.querySelector('script[data-oarchat-key]');
if(!s)return;
var key=(s.getAttribute('data-oarchat-key')||'').trim();
if(!key)return;
var base;
try{base=new URL(s.src,window.location.href).origin;}catch(_){return;}
var posAttr=(s.getAttribute('data-position')||'').trim();
var customAttr=(s.getAttribute('data-launcher')||'').trim()==='custom';
var ident=null,open=false,unread=0,pos='right',host=null,shadow=null,frame=null,launcher=null,wrap=null,cfg=null,lastHref=location.href,appliedVars=[];
var STORAGE_KEY='oarchat_support_v1_'+key;
var ALLOWED_VARS=['--oarchat-primary','--oarchat-primary-hover','--oarchat-on-primary','--oarchat-bg','--oarchat-stream-bg','--oarchat-header-bg','--oarchat-header-text','--oarchat-header-muted','--oarchat-header-border','--oarchat-close-bg','--oarchat-close-hover','--oarchat-close-color','--oarchat-launcher-bg','--oarchat-launcher-text','--oarchat-launcher-border','--oarchat-launcher-icon-bg','--oarchat-launcher-icon-fg','--oarchat-text','--oarchat-muted','--oarchat-border','--oarchat-radius','--oarchat-bubble-radius','--oarchat-launcher-radius','--oarchat-font'];

function isZh(){
  var l=(document.documentElement.lang||navigator.language||'').toLowerCase();
  return l.indexOf('zh')===0;
}
function isMobile(){return window.innerWidth<=560;}
function detectTheme(){
  var dt=document.documentElement.getAttribute('data-theme');
  if(dt==='dark'||dt==='light')return dt;
  return window.matchMedia&&window.matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light';
}
function readHostVars(){
  var cs=getComputedStyle(document.documentElement),out={};
  for(var i=0;i<ALLOWED_VARS.length;i++){
    var v=cs.getPropertyValue(ALLOWED_VARS[i]).trim();
    if(v)out[ALLOWED_VARS[i]]=v;
  }
  return out;
}
function extractCssVars(css){
  var out={};
  if(!css)return out;
  var re=/(--oarchat-[a-z0-9-]+)\s*:\s*([^;{}]+)/gi,m;
  while((m=re.exec(css))!==null){
    var k=m[1].toLowerCase(),val=m[2].trim();
    if(ALLOWED_VARS.indexOf(k)!==-1&&val&&val.length<=240&&val.indexOf('url(')===-1&&val.indexOf('\\')===-1){
      out[k]=val;
    }
  }
  return out;
}
function applyLauncherVars(){
  if(!host)return;
  var dark=detectTheme()==='dark';
  var merged=dark&&cfg&&cfg.style_preset==='oarchat'?{}:extractCssVars(cfg&&cfg.custom_css);
  var hostVars=readHostVars();
  Object.keys(hostVars).forEach(function(k){merged[k]=hostVars[k];});
  for(var i=0;i<appliedVars.length;i++){
    if(!Object.prototype.hasOwnProperty.call(merged,appliedVars[i])){
      host.style.removeProperty(appliedVars[i]);
    }
  }
  appliedVars=Object.keys(merged);
  for(var j=0;j<appliedVars.length;j++){
    host.style.setProperty(appliedVars[j],merged[appliedVars[j]]);
  }
}
function readSavedSession(){
  try{var raw=localStorage.getItem(STORAGE_KEY);return raw?JSON.parse(raw):null;}catch(_){return null;}
}
function saveSession(data){
  try{if(data)localStorage.setItem(STORAGE_KEY,JSON.stringify(data));else localStorage.removeItem(STORAGE_KEY);}catch(_){}
}
function postToFrame(msg){
  if(frame&&frame.contentWindow)frame.contentWindow.postMessage(msg,base);
}
function updateLayout(){
  if(!host)return;
  var mob=isMobile();
  host.className=(detectTheme()==='dark'?'dark':'')+(mob?' mob':'');
  if(mob&&open){
    host.style.position='fixed';host.style.inset='0';host.style.left='0';host.style.right='0';host.style.bottom='0';host.style.zIndex='2147483000';
  }else{
    host.style.position='fixed';host.style.inset='';host.style.top='';host.style.bottom='18px';
    host.style.left=pos==='left'?'18px':'';host.style.right=pos==='left'?'':'18px';
    host.style.zIndex='2147483000';
  }
  if(frame){
    frame.style.cssText=mob
      ?'width:100vw;height:100dvh;max-width:100vw;max-height:100dvh;border:0;border-radius:0;display:'+(open?'block':'none')+';background:transparent;'
      :'width:360px;max-width:calc(100vw - 24px);height:520px;max-height:calc(100vh - 96px);border:0;border-radius:var(--oarchat-radius,14px);display:'+(open?'block':'none')+';background:transparent;box-shadow:0 1px 2px rgba(20,20,19,0.04),0 18px 40px -14px rgba(15,15,14,0.18);';
  }
  if(launcher){
    launcher.style.display=(mob&&open)?'none':'inline-flex';
  }
}
function renderLauncher(){
  if(!launcher)return;
  var zh=isZh();
  launcher.className='btn'+(open?' open':'')+(isMobile()?' circle':'');
  launcher.setAttribute('aria-label',open?(zh?'收起在线客服':'Close live chat'):(zh?'打开在线客服':'Open live chat'));
  var badge=(!open&&unread>0)?'<em class="ub">'+(unread>9?'9+':unread)+'</em>':'';
  if(open){
    launcher.innerHTML='<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"/></svg><span class="lbl">'+(zh?'收起':'Close')+'</span>';
  }else{
    launcher.innerHTML='<span class="ic"><svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3"/></svg><i class="dot'+(cfg&&cfg.any_agent_online?'':' off')+'"></i></span><span class="lbl">'+(zh?'在线咨询':'Live Chat')+'</span>'+badge;
  }
}
function syncContext(){
  applyLauncherVars();
  updateLayout();
  postToFrame({
    type:'oarchat:context',
    theme:detectTheme(),
    lang:isZh()?'zh':'en',
    open:open,
    mobile:isMobile(),
    vars:readHostVars(),
    identify:ident,
    savedSession:readSavedSession(),
    page:{path:location.pathname||'/','full':location.href,referrer:document.referrer||''}
  });
}
function ensureFrame(){
  if(frame||!wrap)return;
  frame=document.createElement('iframe');
  frame.title='OarChat Live Support';
  frame.setAttribute('sandbox','allow-scripts allow-same-origin allow-forms allow-popups allow-popups-to-escape-sandbox allow-downloads');
  frame.src=base+'/support-widget/frame?site_key='+encodeURIComponent(key);
  frame.onload=function(){syncContext();};
  wrap.insertBefore(frame,wrap.firstChild);
  updateLayout();
}
function setOpen(next){
  open=!!next;
  if(!wrap)return;
  if(open){
    unread=0;
    ensureFrame();
    syncContext();
  }else{
    updateLayout();
    postToFrame({type:'oarchat:visibility',open:false});
  }
  renderLauncher();
}
function resetSession(){
  ident=null;
  unread=0;
  saveSession(null);
  renderLauncher();
  postToFrame({type:'oarchat:reset'});
  syncContext();
}
function checkRouteChange(){
  if(location.href!==lastHref){
    lastHref=location.href;
    syncContext();
  }
}
function hookHistory(){
  try{
    ['pushState','replaceState'].forEach(function(fn){
      var orig=history[fn];
      if(typeof orig==='function'){
        history[fn]=function(){
          var ret=orig.apply(this,arguments);
          checkRouteChange();
          return ret;
        };
      }
    });
  }catch(_){}
}
function mountWhenBodyReady(node,cb){
  if(document.body){document.body.appendChild(node);cb();return;}
  document.addEventListener('DOMContentLoaded',function(){
    if(document.body&&!node.parentNode)document.body.appendChild(node);
    cb();
  },{once:true});
}

window.OarChatSupport={
  open:function(){setOpen(true);},
  close:function(){setOpen(false);},
  toggle:function(){setOpen(!open);},
  reset:function(){resetSession();},
  identify:function(u){
    var next=u||null;
    var saved=readSavedSession();
    var prevId=(ident&&ident.id)?String(ident.id):((saved&&saved.external_id)?String(saved.external_id):'');
    var nextId=(next&&next.id)?String(next.id):'';
    if(!next||(prevId&&prevId!==nextId)){
      unread=0;
      saveSession(null);
      renderLauncher();
      postToFrame({type:'oarchat:reset'});
    }
    ident=next;
    syncContext();
  }
};
window.addEventListener('message',function(e){
  if(!frame||e.source!==frame.contentWindow||e.origin!==base||!e.data)return;
  if(e.data.type==='oarchat:close')setOpen(false);
  else if(e.data.type==='oarchat:save_session')saveSession(e.data.session);
  else if(e.data.type==='oarchat:ready')syncContext();
  else if(e.data.type==='oarchat:unread'&&!open){
    unread=Math.max(0,Number(e.data.count)||0);
    renderLauncher();
  }
});

fetch(base+'/v1/support/widget/config?site_key='+encodeURIComponent(key),{credentials:'omit'})
  .then(function(r){return r.ok?r.json():null;})
  .then(function(data){
    if(!data||!data.enabled)return;
    cfg=data;
    pos=posAttr||data.position||'right';
    var hideBtn=customAttr||!!data.custom_launcher;
    host=document.createElement('div');
    host.id='oarchat-support-host';
    shadow=host.attachShadow({mode:'open'});
    var st=document.createElement('style');
    st.textContent=':host{all:initial;font-family:var(--oarchat-font,"Inter",-apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif)}.wrap{display:flex;flex-direction:column;gap:10px;align-items:'+(pos==='left'?'flex-start':'flex-end')+'}.btn{position:relative;height:44px;padding:0 15px 0 9px;border-radius:var(--oarchat-launcher-radius,999px);border:1px solid var(--oarchat-launcher-border,rgba(20,20,19,0.14));background:var(--oarchat-launcher-bg,linear-gradient(180deg,#FFFFFF 0%,#FDFCFA 100%));color:var(--oarchat-launcher-text,#141413);box-shadow:0 1px 2px rgba(20,20,19,0.07),0 6px 16px -6px rgba(20,20,19,0.12);display:inline-flex;align-items:center;justify-content:center;gap:8px;font-family:inherit;font-size:13px;font-weight:600;line-height:1;cursor:pointer;transition:transform .15s ease}.btn:hover{transform:translateY(-1px)}.btn.open{height:36px;padding:0 13px;font-weight:500;color:var(--oarchat-muted,#555450);background:var(--oarchat-bg,#FFFFFF);border-color:var(--oarchat-border,rgba(20,20,19,0.14))}.btn.circle{width:46px;height:46px;padding:0;border-radius:999px}.btn.circle .lbl{display:none}.ic{width:26px;height:26px;border-radius:999px;background:var(--oarchat-launcher-icon-bg,rgba(43,91,132,0.10));color:var(--oarchat-launcher-icon-fg,#2B5B84);display:inline-flex;align-items:center;justify-content:center;position:relative}.dot{position:absolute;right:-1px;bottom:-1px;width:7px;height:7px;border-radius:999px;background:#229A65;border:1.5px solid var(--oarchat-bg,#FFFFFF)}.dot.off{background:#BCB9B2}.ub{position:absolute;top:-5px;right:-4px;min-width:18px;height:18px;padding:0 5px;border-radius:999px;background:#DC2626;color:#FFFFFF;font-family:inherit;font-size:10px;font-weight:700;line-height:18px;font-style:normal;text-align:center;box-shadow:0 1px 3px rgba(0,0,0,0.22)}:host(.dark) .btn{background:var(--oarchat-launcher-bg,#1D1E22);color:var(--oarchat-launcher-text,#ECEBE8);border-color:var(--oarchat-launcher-border,rgba(255,255,255,0.14))}:host(.dark) .btn.open{background:#1D1E22;color:#A6A5A0}:host(.dark) .ic{background:var(--oarchat-launcher-icon-bg,rgba(110,168,220,0.18));color:var(--oarchat-launcher-icon-fg,#6EA8DC)}:host(.dark) .dot{border-color:#1D1E22}';
    shadow.appendChild(st);
    wrap=document.createElement('div');
    wrap.className='wrap';
    if(!hideBtn){
      launcher=document.createElement('button');
      launcher.type='button';
      launcher.onclick=function(){setOpen(!open);};
      wrap.appendChild(launcher);
    }
    shadow.appendChild(wrap);
    mountWhenBodyReady(host,function(){
      applyLauncherVars();
      if(open||readSavedSession())ensureFrame();
      updateLayout();
      renderLauncher();
      if(open)syncContext();
      try{
        hookHistory();
        new MutationObserver(function(){syncContext();}).observe(document.documentElement,{attributes:true,attributeFilter:['data-theme','class','lang']});
        window.addEventListener('resize',function(){updateLayout();renderLauncher();syncContext();});
        window.addEventListener('popstate',checkRouteChange);
        window.addEventListener('hashchange',checkRouteChange);
        setInterval(checkRouteChange,2500);
        if(window.matchMedia)window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change',syncContext);
      }catch(_){}
    });
  }).catch(function(){});
})();"##;

/// Sandboxed Iframe HTML shell (Quiet Precision v5.0 — zero inline JS, strict CSP).
pub const WIDGET_FRAME_HTML: &str = r##"<!DOCTYPE html>
<html lang="zh-CN" data-theme="light">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>OarChat Live Support</title>
<style>
:root,[data-theme="light"]{
  --surface:#FFFFFF;--sheet:#FAF9F6;--ink:#141413;--ink2:#555450;--ink3:#8A8883;--ink4:#BCB9B2;
  --line:rgba(20,20,19,0.085);--line-strong:rgba(20,20,19,0.14);
  --brand:#2B5B84;--brand-deep:#214869;--on-brand:#FFFFFF;--accent-soft:rgba(43,91,132,0.10);
  --green-dot:#229A65;--green-soft:rgba(30,122,82,0.11);--red:#DC2626;--red-soft:#FEF2F2;--red-text:#B91C1C;
  --hover:rgba(20,20,19,0.04);
}
[data-theme="dark"]{
  --surface:#131417;--sheet:#101114;--ink:#ECEBE8;--ink2:#A6A5A0;--ink3:#74736E;--ink4:#4A4945;
  --line:rgba(255,255,255,0.08);--line-strong:rgba(255,255,255,0.14);
  --brand:#3B6E9C;--brand-deep:#2E5880;--on-brand:#FFFFFF;--accent-soft:rgba(110,168,220,0.18);
  --green-dot:#38B885;--green-soft:rgba(56,184,133,0.14);--red:#F87171;--red-soft:rgba(248,113,113,0.15);--red-text:#FCA5A5;
  --hover:rgba(255,255,255,0.06);
}
*{box-sizing:border-box;margin:0;padding:0}
html,body{height:100%;font-family:"Inter",-apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;background:transparent;color:var(--ink);font-size:13px;-webkit-font-smoothing:antialiased}
.oc-widget-scope{
  height:100%;display:flex;flex-direction:column;overflow:hidden;
  --oarchat-primary:var(--brand);--oarchat-primary-hover:var(--brand-deep);--oarchat-on-primary:var(--on-brand);
  --oarchat-bg:var(--surface);--oarchat-stream-bg:var(--sheet);
  --oarchat-header-bg:var(--surface);--oarchat-header-text:var(--ink);--oarchat-header-muted:var(--ink3);--oarchat-header-border:var(--line);
  --oarchat-close-bg:transparent;--oarchat-close-hover:var(--hover);--oarchat-close-color:var(--ink2);
  --oarchat-text:var(--ink);--oarchat-muted:var(--ink3);--oarchat-border:var(--line-strong);
  --oarchat-radius:14px;--oarchat-bubble-radius:12px;--oarchat-font:inherit;
  background:var(--oarchat-bg);color:var(--oarchat-text);border:1px solid var(--oarchat-border);border-radius:var(--oarchat-radius);font-family:var(--oarchat-font);
}
.oc-widget-scope.mob{border-radius:0;border:0}
.widget-hdr{padding:14px 16px 12px;background:var(--oarchat-header-bg);color:var(--oarchat-header-text);border-bottom:1px solid var(--oarchat-header-border);display:flex;flex-direction:column;gap:8px}
.widget-hdr-top{display:flex;align-items:flex-start;justify-content:space-between;gap:10px}
.widget-hdr-brand{display:flex;align-items:flex-start;gap:10px;min-width:0}
.widget-hdr-mark{width:30px;height:30px;border-radius:8px;flex-shrink:0;background:linear-gradient(180deg,#242422,#10100F);color:#FFFFFF;display:flex;align-items:center;justify-content:center;box-shadow:inset 0 1px 0 rgba(255,255,255,0.16)}
.widget-hdr-title{font-size:14px;font-weight:600;letter-spacing:-0.015em;line-height:1.3}
.widget-hdr-sub{font-size:11.5px;color:var(--oarchat-header-muted);display:flex;align-items:center;gap:6px;margin-top:3px}
.widget-online-dot{width:6px;height:6px;border-radius:999px;background:var(--green-dot);box-shadow:0 0 0 3px var(--green-soft);flex-shrink:0}
.widget-online-dot.off{background:var(--ink4);box-shadow:none}
.widget-agents{display:flex;align-items:center;gap:8px;padding-top:2px}
.widget-agent-stack{display:flex;align-items:center}
.widget-agent-av{width:22px;height:22px;border-radius:999px;background:var(--accent-soft);color:var(--oarchat-primary);border:1.5px solid var(--oarchat-bg);display:flex;align-items:center;justify-content:center;font-size:10.5px;font-weight:700;margin-left:-5px}
.widget-agent-av:first-child{margin-left:0}
.widget-agent-names{font-size:11px;color:var(--oarchat-header-muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.widget-close-btn{width:30px;height:30px;border-radius:8px;border:0;background:var(--oarchat-close-bg);color:var(--oarchat-close-color);display:flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0}
.widget-close-btn:hover{background:var(--oarchat-close-hover);color:var(--oarchat-header-text)}
.widget-body-slot{flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden}
.visitor-bar{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:7px 14px;background:var(--oarchat-bg);border-bottom:1px solid var(--line);font-size:11.5px;color:var(--oarchat-muted)}
.visitor-bar-id{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;min-width:0}
.visitor-edit-btn{border:1px solid var(--oarchat-border);background:transparent;color:var(--oarchat-text);font-family:inherit;font-size:11px;font-weight:500;line-height:1;padding:4px 8px;border-radius:6px;cursor:pointer;flex-shrink:0}
.visitor-edit-btn:hover{background:var(--hover)}
.prechat-body{flex:1;min-height:0;overflow-y:auto;padding:13px 16px;background:var(--oarchat-stream-bg);display:flex;flex-direction:column;gap:9px}
.prechat-intro{font-size:12.25px;line-height:1.55;padding:10px 12px;border-radius:10px;background:var(--oarchat-bg);border:1px solid var(--line)}
.prechat-field{display:flex;flex-direction:column;gap:4px}
.prechat-label{font-size:11.5px;font-weight:600;display:flex;justify-content:space-between;align-items:center}
.prechat-req{color:var(--red);margin-left:2px}
.prechat-input{width:100%;height:36px;padding:0 11px;border-radius:9px;border:1px solid var(--oarchat-border);background:var(--oarchat-bg);color:var(--oarchat-text);font:inherit;font-size:12.75px;outline:none}
.prechat-input:focus{border-color:var(--oarchat-primary);box-shadow:0 0 0 3px var(--accent-soft)}
textarea.prechat-input{height:auto;min-height:52px;padding:8px 11px;resize:none;line-height:1.45}
.prechat-error{font-size:11.5px;color:var(--red-text);background:var(--red-soft);padding:7px 10px;border-radius:8px;margin:0 12px 6px}
.prechat-body .prechat-error{margin:0}
.prechat-submit{width:100%;height:38px;border:0;border-radius:9px;background:var(--oarchat-primary);color:var(--oarchat-on-primary);font-family:inherit;font-size:13px;font-weight:600;line-height:1;cursor:pointer;box-shadow:0 1px 2px rgba(0,0,0,0.14),inset 0 1px 0 rgba(255,255,255,0.2)}
.prechat-submit:hover{background:var(--oarchat-primary-hover)}
.prechat-submit:disabled{opacity:.6;cursor:default}
.prechat-back-link{width:100%;height:32px;border:0;background:transparent;color:var(--oarchat-muted);font-family:inherit;font-size:12px;font-weight:500;line-height:1;cursor:pointer}
.widget-msgs{flex:1;min-height:0;overflow-y:auto;padding:14px 15px;display:flex;flex-direction:column;gap:10px;background:var(--oarchat-stream-bg)}
.w-bubble-row{display:flex;align-items:flex-end;gap:7px}
.w-bubble-row.visitor{justify-content:flex-end}
.w-bubble-av{width:24px;height:24px;border-radius:999px;background:var(--accent-soft);color:var(--oarchat-primary);font-size:10.5px;font-weight:700;display:flex;align-items:center;justify-content:center;flex-shrink:0;margin-bottom:16px}
.w-bubble-col{display:flex;flex-direction:column;align-items:flex-start;max-width:84%}
.w-bubble-row.visitor .w-bubble-col{align-items:flex-end}
.w-bubble{padding:9px 12px;border-radius:var(--oarchat-bubble-radius);font-size:13px;line-height:20px;word-break:break-word;white-space:pre-wrap}
.w-bubble.agent{background:var(--oarchat-bg);color:var(--oarchat-text);border:1px solid var(--line);border-bottom-left-radius:4px}
.w-bubble.visitor{background:var(--oarchat-primary);color:var(--oarchat-on-primary);border-bottom-right-radius:4px}
.w-att-list{display:flex;flex-direction:column;gap:6px;margin-top:6px}
.w-att-img{max-width:210px;max-height:170px;border-radius:8px;display:block;border:1px solid var(--line);cursor:pointer}
.w-att-file{display:inline-flex;align-items:center;gap:6px;padding:6px 9px;border-radius:8px;background:var(--oarchat-bg);color:var(--oarchat-text);border:1px solid var(--line-strong);font-size:11.5px;text-decoration:none;cursor:pointer;font-family:inherit}
.w-bubble-meta{font-size:10px;color:var(--oarchat-muted);margin-top:3px}
.widget-composer{padding:9px 10px;background:var(--oarchat-bg);border-top:1px solid var(--line);display:flex;align-items:center;gap:7px}
.widget-attach{width:34px;height:34px;border:1px solid var(--oarchat-border);border-radius:9px;background:transparent;color:var(--oarchat-muted);display:flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0}
.widget-attach:hover{background:var(--hover);color:var(--oarchat-text)}
.widget-input{flex:1;height:36px;padding:0 11px;border-radius:9px;border:1px solid var(--oarchat-border);background:var(--oarchat-stream-bg);color:var(--oarchat-text);font:inherit;outline:none;min-width:0}
.widget-input:focus{border-color:var(--oarchat-primary);background:var(--oarchat-bg)}
.widget-send{width:36px;height:36px;border:0;border-radius:9px;background:var(--oarchat-primary);color:var(--oarchat-on-primary);display:flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0}
.widget-send:disabled{opacity:.5;cursor:default}
.widget-powered{text-align:center;padding:6px 10px;font-size:10.5px;color:var(--oarchat-muted);background:var(--oarchat-bg);border-top:1px solid var(--line)}
.widget-disabled-box{flex:1;display:flex;align-items:center;justify-content:center;padding:24px;text-align:center;color:var(--oarchat-muted);background:var(--oarchat-stream-bg);line-height:1.6}
</style>
<style id="customCss"></style>
</head>
<body>
<div id="root" class="oc-widget-scope"></div>
<script src="/support-widget/frame.js"></script>
</body>
</html>"##;

/// Sandboxed Iframe runtime script (`/support-widget/frame.js`) using strictly DOM textContent,
/// parent-locked `postMessage` origins, `Sec-WebSocket-Protocol` visitor auth, incremental DOM
/// patching (preserving active inputs & CJK IME), authenticated Blob attachment loading,
/// jittered reconnect + `online` recovery, and bilingual error messages.
pub const WIDGET_FRAME_JS: &str = r##"(function(){
var params=new URLSearchParams(location.search);
var siteKey=(params.get('site_key')||'').trim();
var root=document.getElementById('root');
var customStyle=document.getElementById('customCss');
var parentOrigin=null;
try{
  if(document.referrer){
    var refUrl=new URL(document.referrer);
    if(refUrl.protocol==='https:'||refUrl.protocol==='http:')parentOrigin=refUrl.origin;
  }
}catch(_){}

var isEmbedded=!!(window.parent&&window.parent!==window);
var state={
  cfg:null,disabled:false,session:null,messages:[],ident:null,
  page:{path:'/',full:'',referrer:''},lastReportedPage:'',
  error:'',chatError:'',busy:false,sending:false,uploading:false,
  ws:null,wsTimer:null,wsAttempt:0,wsClosed:false,
  open:!isEmbedded,contextReady:!isEmbedded,sessionEpoch:0,
  unread:0,mobile:false,theme:'light',
  lang:(navigator.language||'').toLowerCase().indexOf('zh')===0?'zh':'en',
  autoStarted:false,editingProfile:false,ime:false,draft:'',
  formName:'',formEmail:'',formIssue:'',formInitKey:'',
  upgradeKey:'',pendingScrollBottom:false,
  appliedHostVars:[],blobUrls:{},blobInflight:{},renderedMsgSig:'',
  dom:{mode:'',hdr:null,body:null,msgs:null,errBox:null,vbarId:null,chatInp:null,sendBtn:null,attBtn:null,formErr:null,formBtn:null,formIntro:null,formReqName:null,formReqEmail:null}
};

var I18N={
  zh:{
    defaultBrand:'OarChat 在线客服',
    defaultHint:'通常 2 分钟内回复',
    offlineHint:'当前非工作时间 · 可留言留邮箱',
    onlineAgents:'在线接待',
    nameLabel:'您的姓名 / 称呼',
    namePh:'例如：林致远',
    emailLabel:'电子邮箱',
    emailPh:'name@company.com',
    issueLabel:'想咨询的问题（选填）',
    issuePh:'简述您的问题，方便客服更快协助...',
    connecting:'连接中...',
    startBtn:'开始在线咨询',
    saveProfileBtn:'保存并回到对话',
    backToChat:'返回对话',
    anonName:'匿名访客',
    editInfo:'修改信息',
    inputPh:'输入问题，按 Enter 发送...',
    attachTitle:'上传图片或文件（≤ 10 MB）',
    errStart:'发起对话失败，请稍后重试',
    errNetwork:'网络连接失败，请稍后重试',
    errSend:'消息发送失败，请稍后重试',
    errUpload:'附件上传失败（单文件最大 10 MB）',
    errDisabled:'当前工作区已暂时关闭在线客服',
    errDomain:'当前网站域名未在客服白名单中',
    errNameReq:'请先填写您的姓名或称呼',
    errEmailInv:'请填写有效的电子邮箱地址',
    errEmpty:'消息内容不能为空',
    emptyGreet:'你好！请直接输入您的问题，我们会尽快回复。'
  },
  en:{
    defaultBrand:'OarChat Live Support',
    defaultHint:'Typically replies in 2 min',
    offlineHint:'Away right now · Leave a message & email',
    onlineAgents:'online',
    nameLabel:'Your name',
    namePh:'e.g. Alex Chen',
    emailLabel:'Email address',
    emailPh:'name@company.com',
    issueLabel:'How can we help? (optional)',
    issuePh:'Briefly describe your question...',
    connecting:'Connecting...',
    startBtn:'Start conversation',
    saveProfileBtn:'Save & return to chat',
    backToChat:'Back to chat',
    anonName:'Visitor',
    editInfo:'Edit info',
    inputPh:'Write a message, press Enter to send...',
    attachTitle:'Upload image or file (max 10 MB)',
    errStart:'Unable to start chat. Please try again.',
    errNetwork:'Network error. Please try again.',
    errSend:'Message failed to send. Please try again.',
    errUpload:'Attachment upload failed (max 10 MB).',
    errDisabled:'Live Support is currently disabled for this workspace.',
    errDomain:'This domain is not authorized for Live Support.',
    errNameReq:'Please enter your name.',
    errEmailInv:'Please enter a valid email address.',
    errEmpty:'Message cannot be empty.',
    emptyGreet:'Hi there! Send us a message and we will get right back to you.'
  }
};
function tr(k){return (I18N[state.lang]||I18N.en)[k]||k;}
function errForCode(code,fallbackKey){
  if(code==='support_disabled')return tr('errDisabled');
  if(code==='support_domain_not_allowed')return tr('errDomain');
  if(code==='support_visitor_name_required')return tr('errNameReq');
  if(code==='support_visitor_email_invalid')return tr('errEmailInv');
  if(code==='support_message_empty')return tr('errEmpty');
  if(code==='file_too_large')return tr('errUpload');
  return tr(fallbackKey||'errStart');
}
function el(tag,cls,txt){
  var n=document.createElement(tag);
  if(cls)n.className=cls;
  if(txt!==undefined&&txt!==null)n.textContent=String(txt);
  return n;
}
function postToParent(msg,allowReadyWildcard){
  if(parentOrigin){
    try{parent.postMessage(msg,parentOrigin);}catch(_){}
  }else if(allowReadyWildcard){
    try{parent.postMessage(msg,'*');}catch(_){}
  }
}
function initialChar(name){
  var s=String(name||'').trim();
  return s?s.charAt(0).toUpperCase():'?';
}
function fmtTime(iso){
  try{
    var d=new Date(iso);
    if(isNaN(d.getTime()))return '';
    return String(d.getHours()).padStart(2,'0')+':'+String(d.getMinutes()).padStart(2,'0');
  }catch(_){return '';}
}
function fmtBytes(n){
  var v=Number(n)||0;
  if(v<1024)return v+' B';
  if(v<1048576)return (v/1024).toFixed(1)+' KB';
  return (v/1048576).toFixed(1)+' MB';
}
function revokeBlobs(){
  Object.keys(state.blobUrls).forEach(function(k){
    try{URL.revokeObjectURL(state.blobUrls[k]);}catch(_){}
  });
  state.blobUrls={};
  state.blobInflight={};
}
function clearWsTimer(){
  if(state.wsTimer){clearTimeout(state.wsTimer);state.wsTimer=null;}
}
function closeWs(){
  state.wsClosed=true;
  clearWsTimer();
  if(state.ws){try{state.ws.onclose=null;state.ws.close();}catch(_){}state.ws=null;}
}
function resetLocalSession(clearSaved){
  state.sessionEpoch+=1;
  closeWs();
  revokeBlobs();
  state.session=null;
  state.messages=[];
  state.renderedMsgSig='';
  state.autoStarted=false;
  state.editingProfile=false;
  state.busy=false;
  state.sending=false;
  state.uploading=false;
  state.error='';
  state.chatError='';
  state.unread=0;
  state.lastReportedPage='';
  state.ime=false;
  state.draft='';
  state.formName='';
  state.formEmail='';
  state.formIssue='';
  state.formInitKey='';
  state.upgradeKey='';
  state.pendingScrollBottom=false;
  state.dom.mode='';
  if(clearSaved)postToParent({type:'oarchat:save_session',session:null},false);
}
function applyCustomStyle(){
  if(!customStyle)return;
  if(!state.cfg||!state.cfg.custom_css){customStyle.textContent='';return;}
  if(state.theme==='dark'&&state.cfg.style_preset==='oarchat'){
    customStyle.textContent='';
  }else{
    customStyle.textContent=state.cfg.custom_css;
  }
}
function reportPageIfChanged(){
  if(!state.session||!state.page||!state.page.path)return;
  if(state.page.path===state.lastReportedPage)return;
  state.lastReportedPage=state.page.path;
  fetch('/v1/support/sessions/'+encodeURIComponent(state.session.session_id)+'/page',{
    method:'POST',
    headers:{'Content-Type':'application/json','Authorization':'Bearer '+state.session.visitor_token},
    body:JSON.stringify({current_page:state.page.path||'/',page_full:state.page.full||'',referrer:state.page.referrer||''})
  }).catch(function(){});
}
function scheduleWsReconnect(){
  if(state.wsClosed||!state.session||state.disabled)return;
  clearWsTimer();
  var baseDelay=Math.min(15000,1500*Math.pow(2,Math.min(state.wsAttempt,4)));
  var jitter=Math.floor(Math.random()*600);
  state.wsAttempt+=1;
  state.wsTimer=setTimeout(function(){
    if(!state.wsClosed&&state.session&&!state.disabled){
      loadHistory(false);
      connectWs();
    }
  },baseDelay+jitter);
}
function connectWs(){
  clearWsTimer();
  if(state.ws){try{state.ws.onclose=null;state.ws.close();}catch(_){}state.ws=null;}
  if(!state.session||state.disabled)return;
  state.wsClosed=false;
  var proto=location.protocol==='https:'?'wss:':'ws:';
  var url=proto+'//'+location.host+'/v1/support/ws?session_id='+encodeURIComponent(state.session.session_id);
  try{
    var ws=new WebSocket(url,['oarchat-support.v1','oarchat-vis.'+state.session.visitor_token]);
    state.ws=ws;
    ws.onopen=function(){state.wsAttempt=0;};
    ws.onmessage=function(ev){
      try{
        var data=JSON.parse(ev.data);
        if(data&&data.event==='support_disabled'){
          closeWs();
          state.disabled=true;
          state.chatError=tr('errDisabled');
          syncUi();
          return;
        }
        if(data&&data.event==='session_rotated'){
          closeWs();
          return;
        }
        if(data&&data.type==='support.visitor_message'&&data.message&&!data.message.is_internal){
          if(!state.messages.some(function(m){return m.id===data.message.id;})){
            state.messages.push(data.message);
            if(!state.open&&data.message.sender_kind!=='visitor'){
              state.unread+=1;
              postToParent({type:'oarchat:unread',count:state.unread},false);
            }
            updateMessagesDom();
          }
        }
      }catch(_){}
    };
    ws.onerror=function(){try{ws.close();}catch(_){}};
    ws.onclose=function(ev){
      if(state.ws===ws)state.ws=null;
      if(ev&&ev.code===4403){
        state.wsClosed=true;
        state.disabled=true;
        state.chatError=tr('errDisabled');
        syncUi();
        return;
      }
      if(!state.wsClosed&&ev&&ev.code!==1000&&ev.code!==4401&&ev.code!==4403){
        scheduleWsReconnect();
      }
    };
  }catch(_){scheduleWsReconnect();}
}
function loadHistory(shouldConnect){
  if(!state.session||state.disabled)return Promise.resolve();
  var ep=state.sessionEpoch;
  var reqSid=state.session.session_id;
  var prevIds={};
  for(var i=0;i<state.messages.length;i++)prevIds[state.messages[i].id]=true;
  var hadPrev=state.messages.length>0;
  return fetch('/v1/support/sessions/'+encodeURIComponent(reqSid)+'/messages',{
    headers:{'Authorization':'Bearer '+state.session.visitor_token}
  }).then(function(r){
    if(ep!==state.sessionEpoch||!state.session||state.session.session_id!==reqSid)return null;
    if(r.status===401||r.status===404){
      resetLocalSession(true);
      syncUi();
      maybeAutoStartSession();
      return null;
    }
    if(r.status===403){
      closeWs();
      state.chatError=tr('errDisabled');
      syncUi();
      return null;
    }
    return r.ok?r.json():null;
  }).then(function(d){
    if(ep!==state.sessionEpoch||!state.session||state.session.session_id!==reqSid)return;
    if(d&&Array.isArray(d.messages)){
      var nextMsgs=d.messages.filter(function(m){return !m.is_internal;});
      if(hadPrev&&!state.open){
        var added=0;
        for(var j=0;j<nextMsgs.length;j++){
          if(!prevIds[nextMsgs[j].id]&&nextMsgs[j].sender_kind!=='visitor')added+=1;
        }
        if(added>0){
          state.unread+=added;
          postToParent({type:'oarchat:unread',count:state.unread},false);
        }
      }
      state.messages=nextMsgs;
      if(shouldConnect!==false)connectWs();
      reportPageIfChanged();
      syncUi();
    }else if(shouldConnect!==false&&state.session&&!state.ws){
      scheduleWsReconnect();
    }
  }).catch(function(){
    if(ep!==state.sessionEpoch||!state.session||state.session.session_id!==reqSid)return;
    if(shouldConnect!==false&&state.session&&!state.ws)scheduleWsReconnect();
  });
}
function createSession(name,email,initial){
  if(state.disabled||state.busy)return;
  var ep=state.sessionEpoch;
  state.busy=true;state.error='';state.chatError='';syncUi();
  var extId=(state.ident&&state.ident.id)?String(state.ident.id):null;
  var payload={
    site_key:siteKey,
    visitor_name:name||'',
    visitor_email:email||'',
    external_id:extId,
    identity_hash:state.ident&&state.ident.hash?String(state.ident.hash):null,
    resume_session_id:state.session?state.session.session_id:null,
    resume_visitor_token:state.session?state.session.visitor_token:null,
    initial_message:initial||'',
    current_page:state.page.path||'/',
    page_full:state.page.full||'',
    referrer:state.page.referrer||'',
    device:navigator.userAgent.slice(0,110),
    location:navigator.language||''
  };
  fetch('/v1/support/sessions',{
    method:'POST',
    headers:{'Content-Type':'application/json'},
    body:JSON.stringify(payload)
  }).then(function(r){return r.json().catch(function(){return {};}).then(function(b){return {ok:r.ok,status:r.status,body:b};});})
  .then(function(res){
    if(ep!==state.sessionEpoch)return;
    state.busy=false;
    if(!res.ok){
      state.autoStarted=false;
      var code=res.body&&res.body.code;
      var errMsg=errForCode(code,'errStart');
      if(state.session&&!state.editingProfile){
        state.chatError=errMsg;
        if(!state.ws)loadHistory(true);
      }else{
        state.error=errMsg;
      }
      syncUi();
      return;
    }
    var prevSid=state.session?state.session.session_id:null;
    state.sessionEpoch+=1;
    state.sending=false;
    state.uploading=false;
    state.blobInflight={};
    if(prevSid&&prevSid!==res.body.session_id){
      revokeBlobs();
    }
    state.editingProfile=false;
    state.formIssue='';
    state.lastReportedPage=state.page.path||'/';
    state.session={
      session_id:res.body.session_id,
      visitor_token:res.body.visitor_token,
      visitor_name:res.body.visitor_name,
      visitor_email:res.body.visitor_email,
      external_id:extId,
      verified:!!res.body.verified
    };
    state.messages=Array.isArray(res.body.messages)?res.body.messages.filter(function(m){return !m.is_internal;}):[];
    state.renderedMsgSig='';
    postToParent({type:'oarchat:save_session',session:state.session},false);
    connectWs();
    syncUi();
  }).catch(function(){
    if(ep!==state.sessionEpoch)return;
    state.busy=false;state.autoStarted=false;
    if(state.session&&!state.editingProfile){
      state.chatError=tr('errNetwork');
      if(!state.ws)loadHistory(true);
    }else{
      state.error=tr('errNetwork');
    }
    syncUi();
  });
}
function sendMsg(text,attachments){
  var clean=(text||'').trim();
  var atts=Array.isArray(attachments)?attachments:[];
  if(!state.session||(!clean&&atts.length===0)||state.sending||state.disabled)return;
  var ep=state.sessionEpoch;
  state.sending=true;state.chatError='';syncChatControls();
  var sentText=clean;
  fetch('/v1/support/sessions/'+encodeURIComponent(state.session.session_id)+'/messages',{
    method:'POST',
    headers:{'Content-Type':'application/json','Authorization':'Bearer '+state.session.visitor_token},
    body:JSON.stringify({body:clean,attachments:atts,current_page:state.page.path||'/',page_full:state.page.full||''})
  }).then(function(r){
    return r.json().catch(function(){return {};}).then(function(b){return {ok:r.ok,status:r.status,body:b};});
  }).then(function(res){
    if(ep!==state.sessionEpoch)return;
    state.sending=false;
    if(res.status===401||res.status===404){
      resetLocalSession(true);
      syncUi();
      maybeAutoStartSession();
      return;
    }
    if(!res.ok){
      var code=res.body&&res.body.code;
      state.chatError=errForCode(code,'errSend');
      syncChatControls();
      return;
    }
    if(sentText&&state.draft.trim()===sentText){
      state.draft='';
      if(state.dom.chatInp)state.dom.chatInp.value='';
    }
    var m=res.body;
    if(m&&m.id&&!state.messages.some(function(x){return x.id===m.id;})){
      state.messages.push(m);
      updateMessagesDom(true);
    }
    syncChatControls();
  }).catch(function(){
    if(ep!==state.sessionEpoch)return;
    state.sending=false;state.chatError=tr('errNetwork');syncChatControls();
  });
}
function uploadVisitorFile(file){
  if(!state.session||!file||state.uploading||state.disabled)return;
  if(file.size>10*1024*1024){
    state.chatError=tr('errUpload');
    syncChatControls();
    return;
  }
  var ep=state.sessionEpoch;
  state.uploading=true;state.chatError='';syncChatControls();
  var u='/v1/support/sessions/'+encodeURIComponent(state.session.session_id)+'/attachments?file_name='+encodeURIComponent(file.name||'file')+'&content_type='+encodeURIComponent(file.type||'application/octet-stream');
  fetch(u,{
    method:'POST',
    headers:{'Authorization':'Bearer '+state.session.visitor_token},
    body:file
  }).then(function(r){return r.json().catch(function(){return {};}).then(function(b){return {ok:r.ok,status:r.status,body:b};});})
  .then(function(res){
    if(ep!==state.sessionEpoch)return;
    state.uploading=false;
    if(res.status===401||res.status===404){
      resetLocalSession(true);
      syncUi();
      maybeAutoStartSession();
      return;
    }
    if(!res.ok||!res.body||!res.body.id){
      state.chatError=errForCode(res.body&&res.body.code,'errUpload');
      syncChatControls();
      return;
    }
    sendMsg(state.draft,[res.body]);
  }).catch(function(){
    if(ep!==state.sessionEpoch)return;
    state.uploading=false;state.chatError=tr('errUpload');syncChatControls();
  });
}
function fetchAttachmentBlobUrl(att){
  if(!state.session||!att||!att.id||typeof att.url!=='string'||att.url.indexOf('/v1/support/sessions/')!==0){
    return Promise.resolve(null);
  }
  if(state.blobUrls[att.id])return Promise.resolve(state.blobUrls[att.id]);
  if(state.blobInflight[att.id])return state.blobInflight[att.id];
  var ep=state.sessionEpoch;
  var p=fetch(att.url,{
    headers:{'Authorization':'Bearer '+state.session.visitor_token}
  }).then(function(r){return r.ok?r.blob():null;})
  .then(function(blob){
    if(state.blobInflight[att.id]===p)delete state.blobInflight[att.id];
    if(!blob||ep!==state.sessionEpoch)return null;
    var u=URL.createObjectURL(blob);
    if(state.blobUrls[att.id]){try{URL.revokeObjectURL(state.blobUrls[att.id]);}catch(_){}}
    state.blobUrls[att.id]=u;
    return u;
  }).catch(function(){
    if(state.blobInflight[att.id]===p)delete state.blobInflight[att.id];
    return null;
  });
  state.blobInflight[att.id]=p;
  return p;
}
function renderAttachments(col,atts){
  if(!Array.isArray(atts)||atts.length===0||!state.session)return;
  var wrap=el('div','w-att-list');
  for(var i=0;i<atts.length;i++){
    (function(a){
      if(!a||typeof a.url!=='string'||a.url.indexOf('/v1/support/sessions/')!==0)return;
      if(a.is_image){
        var img=el('img','w-att-img');
        img.alt=a.file_name||'image';
        fetchAttachmentBlobUrl(a).then(function(bu){
          if(!bu)return;
          img.src=bu;
          img.onclick=function(){window.open(bu,'_blank','noopener,noreferrer');};
        });
        wrap.appendChild(img);
      }else{
        var chip=el('button','w-att-file',(a.file_name||'file')+' · '+fmtBytes(a.size_bytes));
        chip.type='button';
        chip.onclick=function(){
          fetchAttachmentBlobUrl(a).then(function(bu){
            if(!bu)return;
            var dl=document.createElement('a');
            dl.href=bu;dl.download=a.file_name||'attachment';
            document.body.appendChild(dl);dl.click();document.body.removeChild(dl);
          });
        };
        wrap.appendChild(chip);
      }
    })(atts[i]);
  }
  if(wrap.childNodes.length>0)col.appendChild(wrap);
}

function ensureShell(){
  if(state.dom.hdr)return;
  root.innerHTML='';
  var hdr=el('div','widget-hdr');
  var body=el('div','widget-body-slot');
  var foot=el('div','widget-powered','Powered by OarChat');
  root.appendChild(hdr);root.appendChild(body);root.appendChild(foot);
  state.dom.hdr=hdr;state.dom.body=body;
}
function updateHeaderDom(){
  ensureShell();
  var cfg=state.cfg||{brand_name:tr('defaultBrand'),greeting:'',response_hint:'',any_agent_online:false,require_prechat:true,agents:[]};
  var hdr=state.dom.hdr;
  hdr.innerHTML='';
  var hdrTop=el('div','widget-hdr-top');
  var brand=el('div','widget-hdr-brand');
  var mark=el('div','widget-hdr-mark');
  mark.innerHTML='<svg width="16" height="16" viewBox="0 0 64 64" fill="none"><path d="M 10.161,41.953 A 24.000 24.000 0 0 1 40.405,9.520 A 4.550 4.550 0 0 1 40.066,18.155 C 26.800,21.959 18.095,29.657 15.144,41.495 A 2.650 2.650 0 0 1 10.161,41.953 Z" fill="currentColor"/><path d="M 53.839,22.047 A 24.000 24.000 0 0 1 23.595,54.480 A 4.550 4.550 0 0 1 23.934,45.845 C 37.200,42.041 45.905,34.343 48.856,22.505 A 2.650 2.650 0 0 1 53.839,22.047 Z" fill="currentColor"/></svg>';
  var meta=el('div');
  meta.appendChild(el('div','widget-hdr-title',cfg.brand_name||tr('defaultBrand')));
  var sub=el('div','widget-hdr-sub');
  sub.appendChild(el('span','widget-online-dot'+(cfg.any_agent_online?'':' off')));
  sub.appendChild(el('span','',cfg.any_agent_online?(cfg.response_hint||tr('defaultHint')):tr('offlineHint')));
  meta.appendChild(sub);
  brand.appendChild(mark);brand.appendChild(meta);
  hdrTop.appendChild(brand);
  var closeBtn=el('button','widget-close-btn');
  closeBtn.type='button';
  closeBtn.innerHTML='<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>';
  closeBtn.onclick=function(){postToParent({type:'oarchat:close'},true);};
  hdrTop.appendChild(closeBtn);
  hdr.appendChild(hdrTop);

  var onlineAgents=(Array.isArray(cfg.agents)?cfg.agents:[]).filter(function(a){return a&&a.online;});
  if(onlineAgents.length>0){
    var agRow=el('div','widget-agents');
    var stack=el('div','widget-agent-stack');
    onlineAgents.slice(0,4).forEach(function(a){
      stack.appendChild(el('span','widget-agent-av',initialChar(a.display_name)));
    });
    agRow.appendChild(stack);
    var names=onlineAgents.slice(0,3).map(function(a){return a.display_name;}).join(state.lang==='zh'?'、':', ');
    agRow.appendChild(el('span','widget-agent-names',names+' '+tr('onlineAgents')));
    hdr.appendChild(agRow);
  }
}
function buildFormView(){
  var initKey=(state.session?state.session.session_id:'')+'|'+(state.ident&&state.ident.id?state.ident.id:'')+'|'+(state.editingProfile?'1':'0');
  if(state.formInitKey!==initKey){
    state.formInitKey=initKey;
    if(!state.formName)state.formName=(state.session&&state.session.visitor_name)||(state.ident&&state.ident.name)||'';
    if(!state.formEmail)state.formEmail=(state.session&&state.session.visitor_email)||(state.ident&&state.ident.email)||'';
  }
  state.dom.body.innerHTML='';
  var form=el('form','prechat-body');
  var intro=el('div','prechat-intro','');
  intro.style.display='none';
  form.appendChild(intro);
  var fName=el('div','prechat-field');
  var lName=el('label','prechat-label');lName.textContent=tr('nameLabel');
  var reqName=el('span','prechat-req','*');
  lName.appendChild(reqName);
  var iName=el('input','prechat-input');iName.placeholder=tr('namePh');iName.value=state.formName;
  iName.addEventListener('input',function(){state.formName=iName.value;});
  fName.appendChild(lName);fName.appendChild(iName);form.appendChild(fName);

  var fEmail=el('div','prechat-field');
  var lEmail=el('label','prechat-label');lEmail.textContent=tr('emailLabel');
  var reqEmail=el('span','prechat-req','*');
  lEmail.appendChild(reqEmail);
  var iEmail=el('input','prechat-input');iEmail.type='email';iEmail.placeholder=tr('emailPh');iEmail.value=state.formEmail;
  iEmail.addEventListener('input',function(){state.formEmail=iEmail.value;});
  fEmail.appendChild(lEmail);fEmail.appendChild(iEmail);form.appendChild(fEmail);

  if(!state.editingProfile){
    var fMsg=el('div','prechat-field');
    fMsg.appendChild(el('label','prechat-label',tr('issueLabel')));
    var iMsg=el('textarea','prechat-input');iMsg.placeholder=tr('issuePh');iMsg.value=state.formIssue;
    iMsg.addEventListener('input',function(){state.formIssue=iMsg.value;});
    fMsg.appendChild(iMsg);form.appendChild(fMsg);
  }

  var errBox=el('div','prechat-error','');
  errBox.style.display='none';
  form.appendChild(errBox);
  var btn=el('button','prechat-submit',tr('startBtn'));
  btn.type='submit';
  form.appendChild(btn);
  if(state.editingProfile&&state.session){
    var back=el('button','prechat-back-link',tr('backToChat'));
    back.type='button';
    back.onclick=function(){state.editingProfile=false;state.error='';syncUi();};
    form.appendChild(back);
  }
  form.onsubmit=function(ev){ev.preventDefault();createSession(state.formName,state.formEmail,state.editingProfile?'':state.formIssue);};
  state.dom.body.appendChild(form);
  state.dom.formErr=errBox;state.dom.formBtn=btn;
  state.dom.formIntro=intro;state.dom.formReqName=reqName;state.dom.formReqEmail=reqEmail;
  state.dom.msgs=null;state.dom.chatInp=null;state.dom.errBox=null;
  syncFormControls();
}
function syncFormControls(){
  var cfg=state.cfg;
  if(state.dom.formIntro){
    var greet=(cfg&&cfg.greeting)||'';
    state.dom.formIntro.textContent=greet;
    state.dom.formIntro.style.display=greet?'block':'none';
  }
  var req=!cfg||cfg.require_prechat!==false;
  if(state.dom.formReqName)state.dom.formReqName.style.display=req?'inline':'none';
  if(state.dom.formReqEmail)state.dom.formReqEmail.style.display=req?'inline':'none';
  if(state.dom.formErr){
    state.dom.formErr.textContent=state.error||'';
    state.dom.formErr.style.display=state.error?'block':'none';
  }
  if(state.dom.formBtn){
    state.dom.formBtn.textContent=state.busy?tr('connecting'):(state.editingProfile?tr('saveProfileBtn'):tr('startBtn'));
    state.dom.formBtn.disabled=state.busy;
  }
}
function buildChatView(){
  state.ime=false;
  state.dom.body.innerHTML='';
  var vbar=el('div','visitor-bar');
  var vbarId=el('span','visitor-bar-id','');
  vbar.appendChild(vbarId);
  var editBtn=el('button','visitor-edit-btn',tr('editInfo'));
  editBtn.type='button';
  editBtn.onclick=function(){
    state.editingProfile=true;
    state.formName=(state.session&&state.session.visitor_name)||'';
    state.formEmail=(state.session&&state.session.visitor_email)||'';
    state.error='';
    syncUi();
  };
  vbar.appendChild(editBtn);
  state.dom.body.appendChild(vbar);

  var list=el('div','widget-msgs');
  state.dom.body.appendChild(list);

  var errBox=el('div','prechat-error','');
  errBox.style.display='none';
  state.dom.body.appendChild(errBox);

  var comp=el('form','widget-composer');
  var fileInp=el('input');fileInp.type='file';fileInp.style.display='none';
  fileInp.onchange=function(){if(fileInp.files&&fileInp.files[0])uploadVisitorFile(fileInp.files[0]);fileInp.value='';};
  var attBtn=el('button','widget-attach');attBtn.type='button';attBtn.title=tr('attachTitle');
  attBtn.innerHTML='<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>';
  attBtn.onclick=function(){fileInp.click();};
  var inp=el('input','widget-input');inp.placeholder=tr('inputPh');inp.value=state.draft||'';
  inp.addEventListener('input',function(){state.draft=inp.value;});
  inp.addEventListener('compositionstart',function(){state.ime=true;});
  inp.addEventListener('compositionend',function(){state.ime=false;});
  inp.addEventListener('blur',function(){state.ime=false;});
  inp.addEventListener('keydown',function(ev){
    if(ev.key==='Enter'&&(state.ime||ev.isComposing||ev.keyCode===229)){
      ev.preventDefault();
    }
  });
  var send=el('button','widget-send');send.type='submit';
  send.innerHTML='<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 19V5"/><path d="m5 12 7-7 7 7"/></svg>';
  comp.appendChild(fileInp);comp.appendChild(attBtn);comp.appendChild(inp);comp.appendChild(send);
  comp.onsubmit=function(ev){ev.preventDefault();if(state.ime||state.sending)return;sendMsg(inp.value,[]);};
  state.dom.body.appendChild(comp);

  state.dom.vbarId=vbarId;state.dom.msgs=list;state.dom.errBox=errBox;
  state.dom.chatInp=inp;state.dom.sendBtn=send;state.dom.attBtn=attBtn;
  state.dom.formErr=null;state.dom.formBtn=null;
  state.dom.formIntro=null;state.dom.formReqName=null;state.dom.formReqEmail=null;
  state.renderedMsgSig='';
  updateMessagesDom(true);
  syncChatControls();
}
function syncChatControls(){
  if(state.dom.vbarId&&state.session){
    var vName=(state.session.visitor_name||'').trim()||tr('anonName');
    var vEmail=(state.session.visitor_email||'').trim();
    state.dom.vbarId.textContent=vEmail?(vName+' · '+vEmail):vName;
  }
  if(state.dom.errBox){
    state.dom.errBox.textContent=state.chatError||'';
    state.dom.errBox.style.display=state.chatError?'block':'none';
  }
  if(state.dom.sendBtn)state.dom.sendBtn.disabled=state.sending||state.uploading||state.disabled;
  if(state.dom.attBtn)state.dom.attBtn.disabled=state.sending||state.uploading||state.disabled;
}
function messagesSignature(){
  var sid=state.session?String(state.session.session_id):'';
  var last=state.messages.length?String(state.messages[state.messages.length-1].id):'';
  return sid+'|'+state.messages.length+'|'+last+'|'+state.lang+'|'+(state.cfg&&state.cfg.greeting?state.cfg.greeting:'');
}
function scheduleScrollBottomOnOpen(){
  if(!state.pendingScrollBottom||!state.open||!state.dom.msgs)return;
  var fn=window.requestAnimationFrame||function(cb){setTimeout(cb,0);};
  fn(function(){
    if(state.open&&state.dom.msgs&&state.dom.msgs.clientHeight>0){
      state.dom.msgs.scrollTop=state.dom.msgs.scrollHeight;
      state.pendingScrollBottom=false;
    }
  });
}
function updateMessagesDom(forceScroll){
  var list=state.dom.msgs;
  if(!list)return;
  var sig=messagesSignature();
  if(!forceScroll&&sig===state.renderedMsgSig)return;
  var hidden=!state.open||list.clientHeight===0;
  var nearBottom=!!forceScroll||hidden||(list.scrollHeight-list.scrollTop-list.clientHeight<64);
  var cfg=state.cfg||{brand_name:tr('defaultBrand'),greeting:''};
  list.innerHTML='';
  if(state.messages.length===0){
    var introRow=el('div','w-bubble-row');
    introRow.appendChild(el('span','w-bubble-av',initialChar(cfg.brand_name||'O')));
    var introCol=el('div','w-bubble-col');
    introCol.appendChild(el('div','w-bubble agent',cfg.greeting||tr('emptyGreet')));
    introRow.appendChild(introCol);
    list.appendChild(introRow);
  }
  for(var i=0;i<state.messages.length;i++){
    var m=state.messages[i];
    if(m.is_internal)continue;
    var isVis=m.sender_kind==='visitor';
    var row=el('div','w-bubble-row'+(isVis?' visitor':''));
    if(!isVis)row.appendChild(el('span','w-bubble-av',initialChar(m.author_name||cfg.brand_name||'A')));
    var col=el('div','w-bubble-col');
    if(m.body)col.appendChild(el('div','w-bubble '+(isVis?'visitor':'agent'),m.body));
    renderAttachments(col,m.attachments);
    var ts=fmtTime(m.created_at);
    var metaTxt=(isVis?'':(m.author_name||tr('defaultBrand')))+(ts?((isVis?'':' · ')+ts):'');
    if(metaTxt)col.appendChild(el('div','w-bubble-meta',metaTxt));
    row.appendChild(col);
    list.appendChild(row);
  }
  state.renderedMsgSig=sig;
  if(hidden){
    state.pendingScrollBottom=true;
  }else if(nearBottom){
    list.scrollTop=list.scrollHeight;
    state.pendingScrollBottom=false;
  }
}
function syncUi(){
  if(!root)return;
  root.className='oc-widget-scope'+(state.mobile?' mob':'');
  applyCustomStyle();
  updateHeaderDom();
  var targetMode=state.disabled?'disabled':((!state.session||state.editingProfile)?(state.editingProfile?'form-edit':'form'):'chat');
  if(state.dom.mode!==targetMode){
    state.dom.mode=targetMode;
    if(targetMode==='disabled'){
      state.dom.body.innerHTML='';
      state.dom.body.appendChild(el('div','widget-disabled-box',tr('errDisabled')));
      state.dom.msgs=null;state.dom.chatInp=null;state.renderedMsgSig='';
    }else if(targetMode==='form'||targetMode==='form-edit'){
      buildFormView();
    }else{
      buildChatView();
    }
  }else if(targetMode==='chat'){
    updateMessagesDom(false);
    syncChatControls();
  }else if(targetMode==='form'||targetMode==='form-edit'){
    syncFormControls();
  }
}

function maybeAutoStartSession(){
  if(!state.contextReady||!state.cfg||state.disabled||state.session||state.busy||state.autoStarted||state.editingProfile)return;
  var hasVerifiedIdent=!!(state.ident&&state.ident.id&&state.ident.hash);
  var hasNamedIdent=!!(state.ident&&state.ident.name&&(state.ident.email||!state.cfg.require_prechat));
  if(hasVerifiedIdent||hasNamedIdent){
    state.autoStarted=true;
    createSession(String((state.ident&&state.ident.name)||''),String((state.ident&&state.ident.email)||''),'');
  }else if(state.cfg.require_prechat===false&&state.open){
    state.autoStarted=true;
    createSession('','','');
  }
}

window.addEventListener('message',function(e){
  if(e.source!==window.parent||!e.origin||e.origin==='null'||!e.data)return;
  if(!parentOrigin){parentOrigin=e.origin;}
  else if(e.origin!==parentOrigin){return;}

  if(e.data.type==='oarchat:reset'){
    state.ident=null;
    resetLocalSession(false);
    syncUi();
    return;
  }
  if(e.data.type==='oarchat:visibility'){
    var prevVisOpen=state.open;
    state.open=!!e.data.open;
    if(state.open){
      state.unread=0;
      if(!prevVisOpen)scheduleScrollBottomOnOpen();
    }
    return;
  }
  if(e.data.type!=='oarchat:context')return;
  state.contextReady=true;
  var wasOpen=state.open;
  var langChanged=false;
  if(e.data.theme==='dark'||e.data.theme==='light'){
    state.theme=e.data.theme;
    document.documentElement.setAttribute('data-theme',e.data.theme);
  }
  if((e.data.lang==='zh'||e.data.lang==='en')&&e.data.lang!==state.lang){
    state.lang=e.data.lang;
    langChanged=true;
  }
  if(typeof e.data.open==='boolean'){
    state.open=e.data.open;
    if(state.open)state.unread=0;
  }
  if(typeof e.data.mobile==='boolean')state.mobile=e.data.mobile;
  if(root){
    var nextVars=(e.data.vars&&typeof e.data.vars==='object')?e.data.vars:{};
    var nextKeys=Object.keys(nextVars).filter(function(k){return k.indexOf('--oarchat-')===0;});
    for(var vi=0;vi<state.appliedHostVars.length;vi++){
      if(nextKeys.indexOf(state.appliedHostVars[vi])===-1){
        root.style.removeProperty(state.appliedHostVars[vi]);
      }
    }
    for(var vj=0;vj<nextKeys.length;vj++){
      root.style.setProperty(nextKeys[vj],nextVars[nextKeys[vj]]);
    }
    state.appliedHostVars=nextKeys;
  }
  if(e.data.page)state.page=e.data.page;

  var prevIdentId=(state.ident&&state.ident.id)?String(state.ident.id):'';
  var nextIdent=e.data.identify||null;
  var nextIdentId=(nextIdent&&nextIdent.id)?String(nextIdent.id):'';
  state.ident=nextIdent;

  // Switching authenticated account resets current session cleanly.
  if(state.session&&nextIdentId&&state.session.external_id&&state.session.external_id!==nextIdentId){
    resetLocalSession(true);
  }
  var triggeredUpgrade=false;
  if(e.data.savedSession&&!state.session){
    var savedExt=(e.data.savedSession.external_id)?String(e.data.savedSession.external_id):'';
    if(!nextIdentId||!savedExt||savedExt===nextIdentId){
      state.session=e.data.savedSession;
      if(!state.session.verified&&nextIdent&&nextIdent.id&&nextIdent.hash){
        var savedUKey=String(state.session.session_id)+'|'+String(nextIdent.id)+'|'+String(nextIdent.hash);
        if(state.upgradeKey!==savedUKey&&!state.busy){
          state.upgradeKey=savedUKey;
          triggeredUpgrade=true;
          createSession(String(nextIdent.name||(state.session&&state.session.visitor_name)||''),String(nextIdent.email||(state.session&&state.session.visitor_email)||''),'');
        }
      }else{
        loadHistory(true);
      }
    }else{
      postToParent({type:'oarchat:save_session',session:null},false);
    }
  }
  // Upgrading an already-mounted anonymous session when verified identify() arrives later
  // (deduplicated per `(session_id, id, hash)` so invalid hashes never loop-POST).
  if(!triggeredUpgrade&&state.session&&!state.session.verified&&nextIdent&&nextIdent.id&&nextIdent.hash&&!state.busy){
    var uKey=String(state.session.session_id)+'|'+String(nextIdent.id)+'|'+String(nextIdent.hash);
    if(state.upgradeKey!==uKey){
      state.upgradeKey=uKey;
      createSession(String(nextIdent.name||(state.session&&state.session.visitor_name)||''),String(nextIdent.email||(state.session&&state.session.visitor_email)||''),'');
    }
  }
  if(langChanged)state.dom.mode='';
  reportPageIfChanged();
  syncUi();
  if(!wasOpen&&state.open)scheduleScrollBottomOnOpen();
  if(prevIdentId!==nextIdentId)state.autoStarted=false;
  maybeAutoStartSession();
});

window.addEventListener('online',function(){
  if(state.session&&!state.ws&&!state.disabled){
    state.wsAttempt=0;
    loadHistory(false);
    connectWs();
  }
});
window.addEventListener('beforeunload',revokeBlobs);

fetch('/v1/support/widget/config?site_key='+encodeURIComponent(siteKey))
  .then(function(r){return r.ok?r.json():null;})
  .then(function(data){
    state.cfg=data;
    if(!data||data.enabled===false){
      state.disabled=true;
    }
    syncUi();
    postToParent({type:'oarchat:ready'},true);
    if(!state.disabled)maybeAutoStartSession();
  }).catch(function(){syncUi();});
})();"##;

const STRICT_FALLBACK_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self' wss:; img-src 'self' data: blob:; frame-ancestors 'self'; base-uri 'none'; form-action 'self'";

pub fn serve_widget_loader_js() -> Response {
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=300"),
            ),
            (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            (ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*")),
        ],
        WIDGET_LOADER_JS,
    )
        .into_response()
}

pub fn serve_widget_frame_js() -> Response {
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=300"),
            ),
            (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        WIDGET_FRAME_JS,
    )
        .into_response()
}

/// Builds the CSP `frame-ancestors` directive value from `allowed_domains`.
/// Re-normalizes every rule, supports non-default ports (`:*`), and emits BOTH
/// `https://*.docs.acme.io` AND bare `https://docs.acme.io` for wildcard rules.
pub fn build_widget_frame_ancestors(allowed_domains: &[String], is_deployed: bool) -> String {
    if allowed_domains.is_empty() {
        return if is_deployed {
            "'self'".to_string()
        } else {
            "*".to_string()
        };
    }
    let mut origins = Vec::new();
    for raw in allowed_domains {
        let Some(d) = normalize_allowed_domain(raw) else {
            continue;
        };
        if d == "*" {
            return "*".to_string();
        }
        for entry in [format!("https://{d}"), format!("https://{d}:*")] {
            if !origins.contains(&entry) {
                origins.push(entry);
            }
        }
        if !is_deployed {
            for entry in [format!("http://{d}"), format!("http://{d}:*")] {
                if !origins.contains(&entry) {
                    origins.push(entry);
                }
            }
        }
        if let Some(bare) = d.strip_prefix("*.")
            && !bare.is_empty()
        {
            for entry in [format!("https://{bare}"), format!("https://{bare}:*")] {
                if !origins.contains(&entry) {
                    origins.push(entry);
                }
            }
            if !is_deployed {
                for entry in [format!("http://{bare}"), format!("http://{bare}:*")] {
                    if !origins.contains(&entry) {
                        origins.push(entry);
                    }
                }
            }
        }
    }
    if origins.is_empty() {
        "'self'".to_string()
    } else {
        format!("'self' {}", origins.join(" "))
    }
}

pub async fn serve_widget_frame_html(state: &AppState, site_key: &str) -> Response {
    let is_deployed = state.is_deployed_env();
    let mut frame_ancestors = String::from("'self'");
    if let Ok(Some(cfg)) = load_public_site_config(state, site_key).await
        && cfg.enabled
    {
        frame_ancestors = build_widget_frame_ancestors(&cfg.allowed_domains, is_deployed);
    }

    let connect_src = if is_deployed {
        "'self' wss:"
    } else {
        "'self' ws: wss:"
    };
    let csp = format!(
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src {connect_src}; img-src 'self' data: blob:; frame-ancestors {frame_ancestors}; base-uri 'none'; form-action 'self'"
    );
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    let csp_val = HeaderValue::from_str(&csp)
        .unwrap_or_else(|_| HeaderValue::from_static(STRICT_FALLBACK_CSP));
    headers.insert(CONTENT_SECURITY_POLICY, csp_val);
    (StatusCode::OK, headers, WIDGET_FRAME_HTML).into_response()
}

/// Attaches dynamic CORS response headers ONLY for an already-authorized canonical Origin.
pub fn apply_widget_cors_headers(headers: &mut HeaderMap, authorized_origin: Option<&str>) {
    headers.insert(VARY, HeaderValue::from_static("Origin"));
    headers.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Content-Type, Authorization, X-Support-Visitor-Token, X-Filename, Range",
        ),
    );
    headers.insert(
        ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Content-Disposition, Content-Type, Content-Length"),
    );
    if let Some(orig) = authorized_origin
        && let Ok(val) = HeaderValue::from_str(orig.trim())
    {
        headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widget_loader_is_lightweight_shadow_dom_isolated_and_hardened() {
        assert!(
            WIDGET_LOADER_JS.len() < 12_500,
            "widget loader should stay lightweight (<12.5KB raw, ~4KB gzip), got {} bytes",
            WIDGET_LOADER_JS.len()
        );
        assert!(WIDGET_LOADER_JS.contains("attachShadow({mode:'open'})"));
        assert!(WIDGET_LOADER_JS.contains("window.OarChatSupport="));
        assert!(WIDGET_LOADER_JS.contains("host.style.setProperty"));
        assert!(WIDGET_LOADER_JS.contains("sandbox"));
        assert!(WIDGET_LOADER_JS.contains("allow-downloads"));
        assert!(WIDGET_LOADER_JS.contains("e.source!==frame.contentWindow"));
        assert!(WIDGET_LOADER_JS.contains("DOMContentLoaded"));
        assert!(WIDGET_LOADER_JS.contains("oarchat:reset"));
        assert!(WIDGET_LOADER_JS.contains("hookHistory"));
        assert!(WIDGET_LOADER_JS.contains("100dvh"));
    }

    #[test]
    fn widget_frame_has_zero_inline_scripts_locks_parent_origin_and_avoids_url_tokens() {
        assert!(WIDGET_FRAME_HTML.contains(r#"<script src="/support-widget/frame.js"></script>"#));
        assert_eq!(
            WIDGET_FRAME_HTML.matches("<script").count(),
            1,
            "iframe HTML must only reference external /support-widget/frame.js"
        );
        assert!(WIDGET_FRAME_JS.contains("e.source!==window.parent"));
        assert!(WIDGET_FRAME_JS.contains("oarchat-vis."));
        assert!(!WIDGET_FRAME_JS.contains("?token="));
        assert!(!WIDGET_FRAME_JS.contains("&token="));
        assert!(WIDGET_FRAME_JS.contains("fetchAttachmentBlobUrl"));
        assert!(WIDGET_FRAME_JS.contains("blobInflight"));
        assert!(WIDGET_FRAME_JS.contains("sessionEpoch"));
        assert!(WIDGET_FRAME_JS.contains("contextReady"));
        assert!(WIDGET_FRAME_JS.contains("removeProperty"));
        assert!(WIDGET_FRAME_JS.contains("pendingScrollBottom"));
        assert!(WIDGET_FRAME_JS.contains("upgradeKey"));
        assert!(WIDGET_FRAME_JS.contains("formIntro"));
        assert!(!WIDGET_LOADER_JS.contains("px/1 inherit"));
        assert!(!WIDGET_LOADER_JS.contains("px/18px inherit"));
        assert!(!WIDGET_FRAME_HTML.contains("px/1 inherit"));
        assert!(WIDGET_FRAME_JS.contains("ev.isComposing||ev.keyCode===229"));
        assert!(WIDGET_FRAME_JS.contains("data.enabled===false"));
        assert!(WIDGET_FRAME_JS.contains("isNaN(d.getTime())"));
        assert!(WIDGET_FRAME_JS.contains("window.addEventListener('online'"));
    }

    #[test]
    fn wildcard_csp_frame_ancestors_includes_bare_domain_and_ports() {
        let prod = build_widget_frame_ancestors(&["*.docs.acme.io".to_string()], true);
        assert!(prod.contains("https://*.docs.acme.io"));
        assert!(prod.contains("https://*.docs.acme.io:*"));
        assert!(prod.contains("https://docs.acme.io"));
        assert!(prod.contains("https://docs.acme.io:*"));
        assert!(!prod.contains("http://"));

        let dev = build_widget_frame_ancestors(&["*.docs.acme.io".to_string()], false);
        assert!(dev.contains("http://docs.acme.io"));
        assert!(dev.contains("http://*.docs.acme.io"));
    }

    #[test]
    fn widget_cors_headers_only_emit_when_authorized_origin_provided() {
        let mut ok_headers = HeaderMap::new();
        apply_widget_cors_headers(&mut ok_headers, Some("https://docs.example.com"));
        assert_eq!(
            ok_headers
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("https://docs.example.com")
        );

        let mut blocked_headers = HeaderMap::new();
        apply_widget_cors_headers(&mut blocked_headers, None);
        assert!(blocked_headers.get(ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
    }
}
