//! JavaScript compilation target for UIX-13, with explicit generated data.
pub(super) const SOURCE: &str = r#"
function formatInvalid(code='invalid_input'){throw new Error(code);}
function formatChoice(value,values){if(!values.includes(value))formatInvalid();return value;}
function formatObject(value,keys){
 if(!value||typeof value!=='object'||Array.isArray(value)||Object.keys(value).length!==keys.length)formatInvalid();
 const out={};for(const key of keys){const d=Object.getOwnPropertyDescriptor(value,key);if(!d||!Object.hasOwn(d,'value'))formatInvalid();out[key]=d.value;}return out;
}
function formatIntegerValue(value){
 if(typeof value!=='string'||value.trim()!==value||! /^-?(?:0|[1-9][0-9]*)$/.test(value)||value.replace('-','').length>38)formatInvalid();return BigInt(value);
}
function formatGroup(value,grouping){formatChoice(grouping,['plain','grouped']);return grouping==='grouped'?value.replace(/\B(?=(\d{3})+(?!\d))/g,','):value;}
function formatDecimalValue(value,options,percent){
 const o=formatObject(options,['min_fraction','max_fraction','rounding','grouping']);
 if(!Number.isInteger(o.min_fraction)||!Number.isInteger(o.max_fraction)||o.min_fraction<0||o.min_fraction>o.max_fraction||o.max_fraction>__IFC_LIMIT_formatting_fraction__)formatInvalid();
 formatChoice(o.rounding,['half_even','half_up','down','exact']);formatChoice(o.grouping,['plain','grouped']);
 if(typeof value!=='string'||value.trim()!==value||value.length>80||! /^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?$/.test(value))formatInvalid();
 const negative=value.startsWith('-'),parts=(negative?value.slice(1):value).split('.');
 let fraction=parts[1]||'',digits=parts[0]+fraction,scale=fraction.length;
 if(scale>38||digits.replace(/^0+/,'').length>38)formatInvalid();
 let n=BigInt(digits);if(percent){if(scale>=2)scale-=2;else{n*=10n**BigInt(2-scale);scale=0;}}
 if(scale>o.max_fraction){
   const power=10n**BigInt(scale-o.max_fraction),r=n%power;let q=n/power;
   if(o.rounding==='exact'&&r!==0n)formatInvalid();
   if(o.rounding==='half_up'&&2n*r>=power||o.rounding==='half_even'&&(2n*r>power||2n*r===power&&q%2n===1n))q++;
   n=q;scale=o.max_fraction;
 }
 const text=n.toString().padStart(scale+1,'0');
 let whole=scale?text.slice(0,-scale):text;fraction=scale?text.slice(-scale):'';
 while(fraction.length>o.min_fraction&&fraction.endsWith('0'))fraction=fraction.slice(0,-1);
 fraction=fraction.padEnd(o.min_fraction,'0');
 return (negative&&n!==0n?'-':'')+formatGroup(whole,o.grouping)+(fraction?'.'+fraction:'')+(percent?'%':'');
}
function formatByteValue(value,units){
 formatChoice(units,['binary','decimal']);const n=formatIntegerValue(value);if(n<0n||n>18446744073709551615n)formatInvalid();
 const step=units==='binary'?1024n:1000n,names=units==='binary'?['B','KiB','MiB','GiB','TiB']:['B','kB','MB','GB','TB'];
 if(n<step)return n+' B';let power=step,unit=1;
 while(unit<4&&n>=power*step){power*=step;unit++;}
 const round=p=>{const q=n*10n/p,r=n*10n%p;return q+(r*2n>p||r*2n===p&&q%2n===1n?1n:0n);};
 let tenths=round(power);if(unit<4&&tenths>=step*10n){power*=step;unit++;tenths=round(power);}
 return (tenths/10n)+'.'+(tenths%10n)+' '+names[unit];
}
function formatBeforeYear(year){const n=year-1;return 365*n+Math.floor(n/4)-Math.floor(n/100)+Math.floor(n/400);}
function formatMonthDays(year,month){return month===2?(year%4===0&&(year%100!==0||year%400===0)?29:28):[4,6,9,11].includes(month)?30:31;}
function formatDateParts(value){
 if(typeof value!=='string'||value.length!==10||!/^\d{4}-\d{2}-\d{2}$/.test(value))formatInvalid();
 const year=Number(value.slice(0,4)),month=Number(value.slice(5,7)),day=Number(value.slice(8));
 if(year<1||month<1||month>12||day<1||day>formatMonthDays(year,month))formatInvalid();
 let ordinal=formatBeforeYear(year)+day-1;for(let m=1;m<month;m++)ordinal+=formatMonthDays(year,m);
 return {year,month,day,ordinal};
}
function formatOffset(zone){
 if(zone==='utc')return 0;if(typeof zone!=='string'||zone.length!==6||! /^[+-]\d{2}:\d{2}$/.test(zone))return null;
 const h=Number(zone.slice(1,3)),m=Number(zone.slice(4));if(h>23||m>59)return null;return (h*3600+m*60)*(zone[0]==='-'?-1:1);
}
function formatStamp(value,data){
 if(typeof value!=='string'||value.length>35)formatInvalid();
 const match=/^(\d{4}-\d{2}-\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?(Z|[+-]\d{2}:\d{2})$/.exec(value);if(!match||match[0].length!==value.length)formatInvalid();
 const day=formatDateParts(match[1]),h=Number(match[2]),m=Number(match[3]),s=Number(match[4]),offset=formatOffset(match[6]==='Z'?'utc':match[6]);
 if(h>23||m>59||s>59||offset===null)formatInvalid();
 const seconds=(day.ordinal-719162)*86400+h*3600+m*60+s-offset,fraction=Number((match[5]||'').padEnd(9,'0'));
 if(seconds< -62135596800||seconds>=253402300800||seconds<data.tables.start||seconds>=data.tables.end)formatInvalid();return {seconds,fraction};
}
function formatLocal(value,zone,data){
 const stamp=formatStamp(value,data);let offset=formatOffset(zone);
 if(offset===null){
   if(typeof zone!=='string'||!Object.hasOwn(data.tables.zones,zone))formatInvalid();
   const table=data.tables.zones[zone],rows=table.transitions;let low=0,high=rows.length;
   while(low<high){const mid=Math.floor((low+high)/2);if(rows[mid].at<=stamp.seconds)low=mid+1;else high=mid;}
   offset=low?rows[low-1].offset:table.initial_offset;
 }
 const seconds=stamp.seconds+offset;if(seconds< -62135596800||seconds>=253402300800)formatInvalid();
 const ordinal=Math.floor(seconds/86400)+719162;let low=1,high=10000;
 while(low+1<high){const mid=Math.floor((low+high)/2);if(formatBeforeYear(mid)<=ordinal)low=mid;else high=mid;}
 let day=ordinal-formatBeforeYear(low),month=1;while(day>=formatMonthDays(low,month)){day-=formatMonthDays(low,month);month++;}
 const time=((seconds%86400)+86400)%86400;
 return {year:low,month,day:day+1,ordinal,hour:Math.floor(time/3600),minute:Math.floor(time/60)%60,second:time%60};
}
function formatDateText(value,style,data){
 formatChoice(style,['short','medium','long','iso']);const year=String(value.year).padStart(4,'0');
 if(style==='iso')return year+'-'+String(value.month).padStart(2,'0')+'-'+String(value.day).padStart(2,'0');
 if(style==='short')return value.month+'/'+value.day+'/'+year;
 const month=data.months[value.month-1];return (style==='medium'?month.slice(0,3):month)+' '+value.day+', '+year;
}
function formatTimeText(value,style){
 formatChoice(style,['short','seconds','h24']);const minute=String(value.minute).padStart(2,'0');
 if(style==='h24')return String(value.hour).padStart(2,'0')+':'+minute;
 return (value.hour%12||12)+':'+minute+(style==='seconds'?':'+String(value.second).padStart(2,'0'):'')+(value.hour<12?' AM':' PM');
}
function formatElapsed(value,now,style,data){
 formatChoice(style,['long','short']);const a=formatStamp(value,data),b=formatStamp(now,data);
 const delta=(BigInt(a.seconds)-BigInt(b.seconds))*1000000000n+BigInt(a.fraction-b.fraction),seconds=(delta<0n?-delta:delta)/1000000000n;
 if(seconds<45n)return 'just now';let unit,divisor;
 if(seconds<2700n){unit=0;divisor=60n;}else if(seconds<79200n){unit=1;divisor=3600n;}else if(seconds<2246400n){unit=2;divisor=86400n;}else if(seconds<27648000n){unit=3;divisor=2592000n;}else{unit=4;divisor=31536000n;}
 const n=(seconds+divisor/2n)/divisor,name=style==='long'?['minute','hour','day','month','year'][unit]+(n===1n?'':'s'):['min','hr',n===1n?'day':'days','mo','yr'][unit];
 return delta<0n?n+' '+name+' ago':'in '+n+' '+name;
}
function formatNumberValue(value,options){
 const o=formatObject(options,['min_fraction','max_fraction','rounding','grouping']);
 if(!Number.isInteger(o.min_fraction)||!Number.isInteger(o.max_fraction)||o.min_fraction<0||o.min_fraction>o.max_fraction||o.max_fraction>__IFC_LIMIT_formatting_fraction__)formatInvalid();
 formatChoice(o.rounding,['half_even','half_up','down','exact']);formatChoice(o.grouping,['plain','grouped']);
 if(typeof value!=='number'||!Number.isFinite(value))formatInvalid();
 const dv=new DataView(new ArrayBuffer(8));dv.setFloat64(0,value,false);
 const hi=dv.getUint32(0,false),lo=dv.getUint32(4,false);
 const negative=(hi>>>31)!==0,expBits=(hi>>>20)&0x7ff,frac=(BigInt(hi&0xfffff)<<32n)|BigInt(lo);
 let m=0n,e=0;
 if(expBits===0){if(frac!==0n){m=frac;e=-1074;}}
 else{m=(1n<<52n)|frac;e=expBits-1075;}
 let n=0n;
 if(m!==0n){
   while((m&1n)===0n){m>>=1n;e++;}
   const p=e+o.max_fraction,num=m*(5n**BigInt(o.max_fraction));
   if(p>=0){n=num<<BigInt(p);}
   else{
     const den=1n<<BigInt(-p),q=num/den,r=num%den;
     if(o.rounding==='exact'&&r!==0n)formatInvalid();
     const inc=o.rounding==='half_up'?2n*r>=den:o.rounding==='half_even'?(2n*r>den||(2n*r===den&&q%2n===1n)):false;
     n=inc?q+1n:q;
   }
 }
 const scale=o.max_fraction,text=n.toString().padStart(scale+1,'0');
 let whole=scale?text.slice(0,-scale):text,fraction=scale?text.slice(-scale):'';
 while(fraction.length>o.min_fraction&&fraction.endsWith('0'))fraction=fraction.slice(0,-1);
 fraction=fraction.padEnd(o.min_fraction,'0');
 return (negative&&n!==0n?'-':'')+formatGroup(whole,o.grouping)+(fraction?'.'+fraction:'');
}
function formatUtcSeconds(seconds){
 if(seconds<-62135596800||seconds>=253402300800)return null;
 const ordinal=Math.floor(seconds/86400)+719162;let low=1,high=10000;
 while(low+1<high){const mid=Math.floor((low+high)/2);if(formatBeforeYear(mid)<=ordinal)low=mid;else high=mid;}
 let day=ordinal-formatBeforeYear(low),month=1;while(day>=formatMonthDays(low,month)){day-=formatMonthDays(low,month);month++;}
 const time=((seconds%86400)+86400)%86400;
 return String(low).padStart(4,'0')+'-'+String(month).padStart(2,'0')+'-'+String(day+1).padStart(2,'0')+'T'+String(Math.floor(time/3600)).padStart(2,'0')+':'+String(Math.floor(time/60)%60).padStart(2,'0')+':'+String(time%60).padStart(2,'0')+'.000Z';
}
function formatDateZone(value,zone,data){
 if(typeof value!=='string'||value.length>35)return null;
 const match=/^(\d{4}-\d{2}-\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?(Z|[+-]\d{2}:\d{2})$/.exec(value);
 if(!match||match[0].length!==value.length)return null;
 const y=Number(match[1].slice(0,4)),mo=Number(match[1].slice(5,7)),da=Number(match[1].slice(8));
 const h=Number(match[2]),m=Number(match[3]),s=Number(match[4]),srcOff=formatOffset(match[6]==='Z'?'utc':match[6]);
 if(y<1||mo<1||mo>12||da<1||da>formatMonthDays(y,mo)||h>23||m>59||s>59||srcOff===null)return null;
 let ord=formatBeforeYear(y)+da-1;for(let k=1;k<mo;k++)ord+=formatMonthDays(y,k);
 const utcSec=(ord-719162)*86400+h*3600+m*60+s-srcOff;
 if(utcSec<-62135596800||utcSec>=253402300800)return null;
 let offset=formatOffset(zone);
 if(offset===null){
   if(utcSec<data.tables.start||utcSec>=data.tables.end||typeof zone!=='string'||!Object.hasOwn(data.tables.zones,zone))return null;
   const table=data.tables.zones[zone],rows=table.transitions;let low=0,high=rows.length;
   while(low<high){const mid=(low+high)>>>1;if(rows[mid].at<=utcSec)low=mid+1;else high=mid;}
   offset=low?rows[low-1].offset:table.initial_offset;
 }
 const localSec=utcSec+offset;if(localSec<-62135596800||localSec>=253402300800)return null;
 const localOrd=Math.floor(localSec/86400)+719162;let low=1,high=10000;
 while(low+1<high){const mid=(low+high)>>>1;if(formatBeforeYear(mid)<=localOrd)low=mid;else high=mid;}
 let day=localOrd-formatBeforeYear(low),month=1;while(day>=formatMonthDays(low,month)){day-=formatMonthDays(low,month);month++;}
 return String(low).padStart(4,'0')+'-'+String(month).padStart(2,'0')+'-'+String(day+1).padStart(2,'0');
}
function formatInstantZone(value,zone,data){
 if(typeof value!=='string'||value.length!==10||!/^\d{4}-\d{2}-\d{2}$/.test(value))return null;
 const y=Number(value.slice(0,4)),mo=Number(value.slice(5,7)),da=Number(value.slice(8));
 if(y<1||mo<1||mo>12||da<1||da>formatMonthDays(y,mo))return null;
 let ord=formatBeforeYear(y)+da-1;for(let k=1;k<mo;k++)ord+=formatMonthDays(y,k);
 const localSec=(ord-719162)*86400;
 const fixed=formatOffset(zone);
 if(fixed!==null)return formatUtcSeconds(localSec-fixed);
 if(typeof zone!=='string'||!Object.hasOwn(data.tables.zones,zone))return null;
 const table=data.tables.zones[zone],rows=table.transitions;
 let low=0,high=rows.length;
 while(low<high){const mid=(low+high)>>>1;if(rows[mid].at<=localSec-86400)low=mid+1;else high=mid;}
 for(let i=low;i<=rows.length;i++){
   const segStart=i===0?data.tables.start:rows[i-1].at;
   if(segStart>localSec+86400)break;
   const segEnd=i<rows.length?rows[i].at:data.tables.end;
   const offset=i===0?table.initial_offset:rows[i-1].offset;
   const u=localSec-offset;
   if(u>=segStart&&u<segEnd)return formatUtcSeconds(u);
 }
 return null;
}
function formatValue(name,args,data){
 const arities={format_integer:2,format_decimal:2,format_number:2,format_currency:3,format_percent:2,format_bytes:2,format_date:2,format_time:3,format_instant:4,format_elapsed:3,format_relative_day:3,plural:3,date_zone:2,instant_zone:2};
 if(!Object.hasOwn(arities,name)||!Array.isArray(args)||args.length!==arities[name])formatInvalid();
 let result;const [a,b,c,d]=args;
 if(name==='format_integer'){const n=formatIntegerValue(a);result=(n<0n?'-':'')+formatGroup((n<0n?-n:n).toString(),b);}
 else if(name==='format_decimal'||name==='format_percent')result=formatDecimalValue(a,b,name==='format_percent');
 else if(name==='format_number')result=formatNumberValue(a,b);
 else if(name==='format_currency'){
   if(typeof b!=='string'||!Object.hasOwn(data.tables.currencies,b))formatInvalid();
   const options=formatObject(c,['fraction','rounding']);if(!options.fraction||typeof options.fraction!=='object')formatInvalid();
   const rule=formatObject(options.fraction,options.fraction.kind==='currency_default'?['kind']:['kind','value']);
   formatChoice(rule.kind,['currency_default','digits']);const digits=rule.kind==='currency_default'?data.tables.currencies[b]:rule.value;
   const number=formatDecimalValue(a,{min_fraction:digits,max_fraction:digits,rounding:options.rounding,grouping:'grouped'},false);
   result=(number.startsWith('-')?'-':'')+(b==='USD'?'$':b+' ')+(number.startsWith('-')?number.slice(1):number);
 }
 else if(name==='format_bytes')result=formatByteValue(a,b);
 else if(name==='format_date')result=formatDateText(formatDateParts(a),b,data);
 else if(name==='format_time')result=formatTimeText(formatLocal(a,b,data),c);
 else if(name==='format_instant'){const local=formatLocal(a,b,data);result=formatDateText(local,c,data)+', '+formatTimeText(local,d);}
 else if(name==='format_elapsed')result=formatElapsed(a,b,c,data);
 else if(name==='format_relative_day'){
   const value=formatLocal(a,c,data),now=formatLocal(b,c,data),k=value.ordinal-now.ordinal;
   result=k===0?'today':k===-1?'yesterday':k===1?'tomorrow':Math.abs(k)<=6?data.weekdays[value.ordinal%7]:formatDateText(value,'medium',data);
 }
 else if(name==='plural'){
   const n=formatIntegerValue(a);if(typeof b!=='string'||typeof c!=='string'||!b.isWellFormed()||!c.isWellFormed())formatInvalid();
   if(new TextEncoder().encode(b).length>__IFC_LIMIT_text_bytes__||new TextEncoder().encode(c).length>__IFC_LIMIT_text_bytes__)formatInvalid('too_large');result=n===1n?b:c;
 }
 else if(name==='date_zone'){result=formatDateZone(a,b,data);if(result===null)return null;}
 else if(name==='instant_zone'){result=formatInstantZone(a,b,data);if(result===null)return null;}
 if(typeof result!=='string'||new TextEncoder().encode(result).length>__IFC_LIMIT_text_bytes__)formatInvalid('too_large');return result;
}
"#;
