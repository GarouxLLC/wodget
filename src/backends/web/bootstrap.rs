macro_rules! startup {
    () => { r#"
function startActor(initialConfig,existingFrame=null){
 const config={...initialConfig,state:structuredClone(initialConfig.state)};
 for(const f of Object.values(config.state))f.value=formInitValue(f.value,f.type);
 const container=document.createElement('div');container.dataset.compartment=config.name;
 const owner=lifetime();const a={config,initialConfig,instances:new Map(),nextInstances:null,lifetime:owner,viewLifetime:lifetime(owner),root:container,live:true,dirtyView:false,dirtyResources:new Set(Object.keys(config.resources)),rendering:false,versions:new Map(),executions:owner.executions,message:'Ready.',resources:{},actions:{},mounted:false};
 initBehaviorScopes(a);
 for(const name of Object.keys(config.resources))a.resources[name]=queryCell(a);owner.cleanup.add(()=>{for(const r of Object.values(a.resources))queryRetire(r,true);a.errorElement?.remove();a.errorElement=null;clearRecovery(a);});
 for(const name of Object.keys(config.actions))a.actions[name]={pending:false,error:null,active:new Set(),queue:[],generation:0};
 actors.set(config.name,a);const api=apiFor(a);const compartment=new Compartment({api});a.instance=compartment.evaluate(config.code);
 if(Object.values(a.instance.probe()).some(v=>v!=='undefined'))fail('SES_AMBIENT_AUTHORITY');
 const frame=existingFrame||(uix?document.createElement('div'):container);a.frame=frame;
 if(uix){frame.dataset.ifcActor=config.name;frame.style.display='contents';frame.actorOwner=owner;frame.append(container);owner.cleanup.add(()=>{if(frame.actorOwner===owner)frame.remove();});}
 if(!existingFrame)root.append(frame);
 if(uix)render(a);else refresh(a);dirtyActors.add(a);return a;
}
try{
 for(const d of Object.values(program.data))for(const f of Object.values(d.fields))f.value=formInitValue(f.value,f.type);
 const features=program.features;
 const supportedFeatures=['UIX-01.core','UIX-02.events','UIX-02.key-time','UIX-02.pointer-boundary','UIX-02.refs','UIX-02.refs.host','UIX-02.text-key','UIX-02.trusted-document-host','UIX-05.defaults','UIX-05.generics','UIX-05.observe','UIX-05.outputs','UIX-05.slots','UIX-06.activation','UIX-06.countdown','UIX-06.scroll','UIX-07.values','UIX-07.reader','UIX-07.editor','UIX-14.v1'];
 if(!features||features.schema_version!==1||!['web-legacy','web-uix-1'].includes(features.profile)||!Array.isArray(features.required_features)||(features.profile==='web-legacy'?features.required_features.length!==0:features.required_features[0]!=='UIX-01.core'||!features.required_features.every((v,i,all)=>supportedFeatures.includes(v)&&(i===0||all[i-1]<v))))fail('UIX_PROFILE');
 for(const config of program.actors)startActor(config);
 activateHosts();syncDialogs();syncViewServices();
 report('SES active / '+actors.size+' actors / plain values');
"# };
}
pub(crate) const SOURCE: &str = concat!(
    startup!(),
    r#" document.documentElement.dataset.ready='true';schedule();
}catch(e){for(const a of actors.values()){a.live=false;a.lifetime.dispose();}root.replaceChildren();report('Startup rejected: '+(e.code||e.message));document.documentElement.dataset.ready='false';}

"#
);

pub(crate) const EMBEDDED: &str = concat!(
    startup!(),
    r#" root.dataset.ready='true';schedule();
}catch(e){pnDispose();throw e;}
"#
);
