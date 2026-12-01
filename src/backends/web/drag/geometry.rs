pub(super) const SOURCE: &str = r#"
function dragAllowed(s,target){if(!target||!target.live||target.surface!==s.surface||target.disabled)return false;const cacheKey=target.revision+':'+s.surface.acceptanceVersion,cache=s.acceptance.get(target);if(cache?.key===cacheKey)return cache.value;
 let allowed=true;if(s.surface.typed){const a=s.surface.a;a.rendering=true;try{dragStats.acceptance++;allowed=typed(a.instance.interactions[s.surface.name](s.value,target.value),'bool');}finally{a.rendering=false;}}
 s.acceptance.set(target,{key:cacheKey,value:allowed});return allowed;}
// Motion can reposition anchors without a resize, including flow changes outside
// the surface. Reuse the bounded registry, but refresh during document animation
// and once after it ends. Stationary documents retain their geometry cache.
function measureDrag(s){const motion=document.getAnimations().length>0;if(motion||s.geometryMotion)s.surface.geometryDirty=true;s.geometryMotion=motion;if(!s.surface.geometryDirty&&s.geometry)return;s.surface.geometryDirty=false;s.geometry=new Map();for(const d of [...s.surface.targets,...s.surface.sources]){dragStats.measurements++;const rect=(d.role==='source'?d.preview?.el||d.el:d.el).getBoundingClientRect();s.geometry.set(d,{left:rect.left,top:rect.top,right:rect.right,bottom:rect.bottom,width:rect.width,height:rect.height});}s.bounds=s.surface.el.getBoundingClientRect();}
function dragTargets(s){measureDrag(s);return s.surface.targets.filter(d=>{const b=s.geometry.get(d);return b?.width>0&&b.height>0&&dragAllowed(s,d);});}
function selectDragTarget(s,target,before=null){const revision=target?.revision??0,anchorRevision=before?.revision??0;if(s.target===target&&s.targetRevision===revision&&s.before===before&&s.anchorRevision===anchorRevision)return;
 contentRetain(s.surface.a,s,[s.value,target?.value??null]);s.target?.el.removeAttribute('data-drag-over');s.target=target;s.targetRevision=revision;s.before=before;s.anchorRevision=anchorRevision;s.acceptanceVersion=s.surface.acceptanceVersion;target?.el.setAttribute('data-drag-over','true');presentDragSelection(s);}
function hitDrag(s){if(s.selectionInvalidated)return;measureDrag(s);let el=document.elementFromPoint(s.x,s.y),target=null;
 for(;el&&s.surface.el.contains(el);el=el.parentElement){const d=dragElements.get(el);if(d?.role==='surface'&&d!==s.surface)break;if(d?.role==='target'&&dragAllowed(s,d)){target=d;break;}}
 let before=null;if(target&&s.surface.config.placement==='insert'){const candidates=s.surface.sources.filter(d=>d!==s.source&&d.container===target&&!d.disabled);for(const d of candidates){const b=s.geometry.get(d);if(b&&s.y<b.top+b.height/2){before=d;break;}}}
 selectDragTarget(s,target,before);s.selectionPending=false;}
"#;
