use wodget::check::Policy;
pub fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
pub const SOURCE: &str = r#"app "Declared optional types" { layout workspace;
fn unwrap(v:option<number>)->number=value_or(v,9);
fn fallback(v:list<text>)->number=length(v);
component Value { prop value:option<number>; event choose:option<number>; view {
 <button class="value" on:click={choose(value)}>{value_or(value,9)}</button>
} }
component Wrapper { prop value:option<number>; event choose:option<number>; slot children; view {
 <Value value={value} on:choose={choose(event)}></Value><slot></slot>
} }
actor main { state current:option<number>=1;state selected:number=0;
 derive value:option<number>=1;
 derive empty:option<number>=null;
 derive values:list<option<number>>=[1];
 action choose(v:option<number>){set selected=value_or(v,9);}
 action clear(){set current=null;}
 view {
 <p class="derived">{has_value(value)}:{value_or(value,9)}:{has_value(empty)}</p>
 <p class="functions">{unwrap(1)}:{unwrap(null)}:{fallback([])}</p>
 {#each values as item key value_or(item,9)}<p class="item">{value_or(item,9)}</p>{/each}
 <Wrapper value={1} on:choose={choose(event)}><p class="slot">{value_or(current,9)}</p></Wrapper>
 <Value value={null} on:choose={choose(event)}></Value>
 <Value value={current} on:choose={choose(event)}></Value>
 <button class="clear" on:click={clear()}>Clear</button><p class="selected">{selected}</p>
 }
} }"#;
